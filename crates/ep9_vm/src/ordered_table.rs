//! Ordered hash tables (owner M3-P1 B-COLLECTIONS): the storage of Map, Set, WeakMap and
//! WeakSet (§24.1-§24.4), the ORDERED_TABLE cell (kind 77, OBJECT_LAYOUT 3). Its kind and its
//! trace function live here (V8-A9).
//!
//! | Offset | Field |
//! |---|---|
//! | +8 | capacity: the entry count the cell has room for (int32) |
//! | +16 | live count (int32) |
//! | +24 | deleted count (int32): entries used but deleted; `live + deleted` is the next entry |
//! | +32 | bucket count, a power of 2 (int32) |
//! | +40 | entry width: 3 for a Map (key, value, chain), 2 for a Set (key, chain) (int32) |
//! | +48 | flags (int32): bit 0 [`FLAG_WEAK_KEYS`] and bit 3 [`FLAG_VALUES`] (set when the table is made, never changed); bit 1 [`FLAG_OBSOLETE`] and bit 2 [`FLAG_CLEARED`] (set once, when a rehash or `clear` replaces the table) |
//! | +56 | the bucket heads (bucket count link words, [`link`]). In an obsolete table, head 0 holds the table that replaced it |
//! | then | the entries (capacity x width Values; the chain word is a link word) |
//!
//! Size = 56 + 8 x (bucket count + capacity x width), read from the cell.
//!
//! ```text
//! a close table (V8 OrderedHashTable): entries in insertion order, hash chains by index
//!   get(k)      normalize k (-0 -> +0, one Value per number), hash, read the head of bucket
//!               hash & (buckets - 1). The head has a filter of 32 bits, 1 for each key of the
//!               chain: most keys that are not there end at this one load. Else walk the chain
//!   set(k, v)   the same walk; new: append at entry live + deleted, link it first in its
//!               chain; full: rehash into a new table first
//!   delete(k)   key := HOLE, value := undefined; the chain link stays (lookups pass it)
//!   rehash      a new table with the live entries in order (each chain word keeps the hash of
//!               its key, so no key is read); the old one gets FLAG_OBSOLETE, its entries are
//!               replaced with non-cell markers (0 for surviving, HOLE for deleted) and head 0
//!               = the new table (a forward), so a live cursor follows it without retaining old
//!               keys or values
//!   clear       a new empty table; the old one gets FLAG_OBSOLETE | FLAG_CLEARED and its entries
//!               are cleared to undefined
//!   cursor      (table, index): skips HOLE entries; at an obsolete table it moves to the
//!               forward, at index = the live entries before it (0 after a clear)
//! ```
//!
//! Keys and hashes (H12): a number is stored in its one canonical Value (`Value::number`, -0
//! as +0, one NaN), so SameValueZero is a bits compare for numbers; a string compares and
//! hashes by content (the keyed string hash); a symbol uses its identity hash (+16); an object
//! uses its identity hash (H12-Q1, [`identity_hash`]): a 30-bit value from
//! `symbol::next_identity_hash`, stored on first use as an own property under the
//! isolate's VM-internal private name (`symbol::identity_hash_key`, one for all realms;
//! attributes {}; `[[OwnPropertyKeys]]` and for-in never list a private key),
//! with word0 flag bit 9 (`FLAG_HASH_PRESENT`) set, so a lookup of an object that was never a
//! key reads no property. No hash input is an address (H12-Q2).
//!
//! Weak keys (WeakMap, WeakSet): the trace function visits each key slot of a weak table as a
//! weak slot, so the GC clears a dead key to undefined at the end of the collection. A WeakSet
//! entry is its key only (`Tracer::visit_weak`). A WeakMap entry is an ephemeron
//! (`Tracer::visit_ephemeron`, M4-P2): its value is traced only once its key is marked, from
//! any path, and the heap repeats that to a fixpoint; a value whose key dies is cleared in the
//! same GC. So a value that refers to its own key, or a cycle of entries whose keys only the
//! values reach, does not keep itself alive. The value of an entry whose key is already gone
//! (undefined) is weak; the entry itself goes at the next rehash.
//!
//! No Rust `Vec`/`Box` holds Values across a GC point here (plan §1 rule 8): the table is a
//! heap cell.

use core::sync::atomic::{AtomicU32, Ordering};

use ep9_heap::{CellKind, CellPtr, CellSize, Heap, Tracer};
use ep9_value::Value;

use crate::abi::ObjectClass;
use crate::arguments::InitStores;
use crate::frame::{HOLE, UNDEFINED, int32_bits, int32_of};
use crate::key::Probe;
use crate::kinds::{self as kind, is_object, is_string, is_symbol};
use crate::object::{self, cell, init, rd, rd_i32, trace_from_8, wr};
use crate::props;
use crate::runtime::{Runtime, val};
use crate::string;
use crate::symbol;

/// Field offsets of an ORDERED_TABLE cell.
pub(crate) mod otf {
    pub const CAPACITY: usize = 8;
    pub const LIVE: usize = 16;
    pub const DELETED: usize = 24;
    pub const BUCKETS: usize = 32;
    pub const WIDTH: usize = 40;
    pub const FLAGS: usize = 48;
    /// The first bucket head; the entries follow the bucket heads.
    pub const DATA: usize = 56;
}

/// Flag bit 0: the keys are weak (WeakMap, WeakSet). Set when the table is made.
pub(crate) const FLAG_WEAK_KEYS: i32 = 1;
/// Flag bit 1: a rehash or `clear` replaced this table; bucket head 0 holds the new table.
pub(crate) const FLAG_OBSOLETE: i32 = 2;
/// Flag bit 2 (with [`FLAG_OBSOLETE`]): `clear` replaced it, so a cursor restarts at 0.
pub(crate) const FLAG_CLEARED: i32 = 4;

/// Flag bit 3: an entry has a value word ([`MAP_WIDTH`]). Set when the table is made. So one
/// compare of the flags says that a table is live and has the entries of its class
/// ([`Class::flags`]).
pub(crate) const FLAG_VALUES: i32 = 8;

/// The entry width of a Map table (key, value, chain).
pub(crate) const MAP_WIDTH: usize = 3;
/// The entry width of a Set table (key, chain).
pub(crate) const SET_WIDTH: usize = 2;

/// The capacity of a new table.
const MIN_CAPACITY: usize = 4;

/// The bucket count of a table of `capacity` entries (both a power of 2).
const fn buckets_for(capacity: usize) -> usize {
    capacity / 2
}

/// The most entries one table holds (V8's limit for a Map or Set: 2^24). Past it, an insert
/// fails (a RangeError in the caller).
pub(crate) const MAX_CAPACITY: usize = 1 << 24;

/// A collection class: its ObjectClass id and what its tables look like.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Class {
    id: u16,
    /// [`MAP_WIDTH`] or [`SET_WIDTH`].
    pub width: usize,
    pub weak: bool,
}

impl Class {
    pub const MAP: Class = Class::new(ObjectClass::Map, MAP_WIDTH, false);
    pub const SET: Class = Class::new(ObjectClass::Set, SET_WIDTH, false);
    pub const WEAK_MAP: Class = Class::new(ObjectClass::WeakMap, MAP_WIDTH, true);
    pub const WEAK_SET: Class = Class::new(ObjectClass::WeakSet, SET_WIDTH, true);

    const fn new(class: ObjectClass, width: usize, weak: bool) -> Class {
        Class {
            id: class.id(),
            width,
            weak,
        }
    }

    /// The flags of a live table of this class.
    const fn flags(self) -> i32 {
        table_flags(self.width, self.weak)
    }

    /// The bytes of an entry.
    const fn stride(self) -> usize {
        8 * self.width
    }
}

/// The flags of a new table.
const fn table_flags(width: usize, weak: bool) -> i32 {
    let values = if width == MAP_WIDTH { FLAG_VALUES } else { 0 };
    let keys = if weak { FLAG_WEAK_KEYS } else { 0 };
    values | keys
}

/// A link word: a bucket head, or the chain word of an entry.
///
/// ```text
///  bits 63-57   56 ............. 25                      24 ........ 0
///  0100000      a bucket head: the filter of its chain   the next entry's index + 1,
///               a chain word: the hash of its entry      0 for no entry
/// ```
///
/// The filter has bit `hash >> 25 & 31` of each key in the chain. A deleted key leaves its bit: it
/// only costs a walk. These 5 bits of the hash are above the ones that choose the bucket (2^23
/// buckets at most) and below bit 30 (the hash of a string, a symbol or an object has 30 bits).
/// Bit 62 makes the word a finite double, so it is a Value and no cell for every reader of a slot
/// (the test `each_link_word_is_a_finite_double`).
pub(crate) mod link {
    const INDEX_BITS: u32 = 25;
    const MARK: u64 = 1 << 62;
    /// No entry, and a filter with no key.
    pub const NONE: u64 = MARK;
    const _: () = assert!(super::MAX_CAPACITY < 1 << INDEX_BITS);
    const _: () = assert!(super::MAX_CAPACITY / 2 <= 1 << 25);
    /// The index + 1 of the entry that `w` links to, 0 for none.
    #[inline(always)]
    pub fn next(w: u64) -> usize {
        w as usize & ((1 << INDEX_BITS) - 1)
    }

    /// The hash in the chain word `w`; the filter of a bucket head.
    #[inline(always)]
    pub fn hash(w: u64) -> u32 {
        (w >> INDEX_BITS) as u32
    }

    /// False if no key with the hash `h` is in the chain of the bucket head `head`.
    #[inline(always)]
    pub fn may_hold(head: u64, h: u32) -> bool {
        hash(head) >> (h >> 25 & 31) & 1 != 0
    }

    /// The bucket head `head` after the entry `n - 1`, with the hash `h`, comes first in its chain.
    #[inline(always)]
    pub fn head(head: u64, h: u32, n: usize) -> u64 {
        head & !((1 << INDEX_BITS) - 1) | 1 << (INDEX_BITS + (h >> 25 & 31)) | n as u64
    }

    /// The chain word of an entry with the hash `h` that comes before the first one of `head`.
    #[inline(always)]
    pub fn chain(head: u64, h: u32) -> u64 {
        MARK | u64::from(h) << INDEX_BITS | next(head) as u64
    }
}

/// The size of an ORDERED_TABLE cell (read from the cell).
fn table_size(c: CellPtr) -> usize {
    let buckets = rd_i32(c, otf::BUCKETS) as usize;
    let capacity = rd_i32(c, otf::CAPACITY) as usize;
    let width = rd_i32(c, otf::WIDTH) as usize;
    otf::DATA + 8 * (buckets + capacity * width)
}

/// The trace function. An obsolete table (replaced by a rehash or `clear`) visits only bucket
/// head 0 (its forward pointer to the replacement table); [`forward`] has already replaced its
/// entry keys and values with non-cell markers so an old table retains no keys or values. A live
/// strong table (Map, Set) visits every Value slot. A live weak table (WeakMap, WeakSet) visits
/// the counts, the flags and the bucket heads strongly (numbers); each WeakSet key slot with
/// `visit_weak` (cleared to undefined at GC end if its cell dies); each WeakMap entry whose key
/// is there as an ephemeron (`visit_ephemeron`: the key is weak, and the value is traced only
/// once the GC has marked the key by some other path, so a value that reaches its own key does
/// not keep it alive); the value of an entry whose key is already gone (undefined: the key died
/// in an earlier GC; HOLE: deleted) with `visit_weak` (nothing may read it again, and a dangling
/// slot is never left behind); the chain slots hold numbers only.
fn trace_table(c: CellPtr, t: &mut Tracer<'_>) {
    let flags = rd_i32(c, otf::FLAGS);
    if flags & FLAG_OBSOLETE != 0 {
        // SAFETY: `c` is a live ORDERED_TABLE cell (buckets >= MIN_CAPACITY / 2 = 2); `DATA`
        // is bucket head 0, holding the forward pointer to the replacement table.
        t.visit_slots(unsafe { c.slots(otf::DATA, 1) });
        return;
    }
    let size = table_size(c);
    if flags & FLAG_WEAK_KEYS == 0 {
        trace_from_8(c, t, size);
        return;
    }
    let buckets = rd_i32(c, otf::BUCKETS) as usize;
    let capacity = rd_i32(c, otf::CAPACITY) as usize;
    let width = rd_i32(c, otf::WIDTH) as usize;
    let head_words = (otf::DATA - 8) / 8 + buckets;
    // SAFETY: the heap calls trace functions with live cells of the registered kind; the words
    // in [8, DATA + 8 x buckets) and every entry word below `table_size` are Value slots.
    let slots = unsafe { c.slots(8, (size - 8) / 8) };
    t.visit_slots(&slots[..head_words]);
    for i in 0..capacity {
        let e = &slots[head_words + i * width..head_words + (i + 1) * width];
        if width != MAP_WIDTH {
            t.visit_weak(&e[0]);
            continue;
        }
        let key = e[0].bits();
        if key == UNDEFINED || key == HOLE {
            t.visit_weak(&e[1]);
        } else {
            t.visit_ephemeron(&e[0], &e[1]);
        }
    }
}

/// Registers the ORDERED_TABLE cell kind (`object::register_kinds` calls it).
pub(crate) fn register_kinds(heap: &Heap) {
    heap.register_kind(
        kind::ORDERED_TABLE,
        CellKind {
            name: "ordered-table",
            size: CellSize::Dynamic(table_size),
            trace: trace_table,
        },
    )
    .expect("register a VM cell kind");
}

/// A new empty table with room for `capacity` entries of `width` Values in `buckets` buckets
/// (a power of 2), weak keys if `weak`: counts 0, no entry in any bucket, every entry slot
/// undefined (as each word of a new cell). GC point.
pub(crate) fn new_table(
    rt: &Runtime,
    capacity: usize,
    buckets: usize,
    width: usize,
    weak: bool,
) -> u64 {
    assert!(buckets.is_power_of_two(), "bucket count {buckets}");
    assert!(
        width == MAP_WIDTH || width == SET_WIDTH,
        "entry width {width}"
    );
    let size = otf::DATA + 8 * (buckets + capacity * width);
    let c = rt.alloc(kind::ORDERED_TABLE, size);
    // The size function reads these three fields: set them before the next GC point.
    init(c, otf::CAPACITY, int32_bits(capacity as i32));
    init(c, otf::BUCKETS, int32_bits(buckets as i32));
    init(c, otf::WIDTH, int32_bits(width as i32));
    init(c, otf::LIVE, int32_bits(0));
    init(c, otf::DELETED, int32_bits(0));
    init(c, otf::FLAGS, int32_bits(table_flags(width, weak)));
    // SAFETY: `c` is a live table with `buckets` head slots from `DATA`.
    for head in unsafe { c.slots(otf::DATA, buckets) } {
        // E1: a link word is no cell.
        head.init(val(link::NONE));
    }
    c.to_value().to_bits()
}

/// A new empty table for a Map (`width` [`MAP_WIDTH`]) or a Set ([`SET_WIDTH`]). GC point.
pub(crate) fn new_empty(rt: &Runtime, width: usize, weak: bool) -> u64 {
    new_table(rt, MIN_CAPACITY, buckets_for(MIN_CAPACITY), width, weak)
}

/// True if the table `t` has weak keys (flag bit 0).
pub(crate) fn is_weak(t: u64) -> bool {
    debug_assert!(kind::cell_kind(t) == kind::ORDERED_TABLE.get());
    rd_i32(cell(t), otf::FLAGS) & FLAG_WEAK_KEYS != 0
}

/// True if an entry of the table `t` has a value word (flag bit 3): a Map or a WeakMap.
pub(crate) fn has_values(t: u64) -> bool {
    rd_i32(cell(t), otf::FLAGS) & FLAG_VALUES != 0
}

/// The byte size of the table `t` (layout tests).
#[cfg(test)]
pub(crate) fn size_of_table(t: u64) -> usize {
    table_size(cell(t))
}

// ---- fields --------------------------------------------------------------------------------

fn field(c: CellPtr, off: usize) -> usize {
    rd_i32(c, off) as usize
}

fn set_field(c: CellPtr, off: usize, n: usize) {
    // E1: an int32 is not a cell, so no barrier.
    init(c, off, int32_bits(n as i32));
}

/// The live entry count of the table `t` (cleared weak keys still count until a rehash).
pub(crate) fn live_count(t: u64) -> usize {
    field(cell(t), otf::LIVE)
}

/// The entries in use: live and deleted; the next new entry goes here.
fn used(c: CellPtr) -> usize {
    field(c, otf::LIVE) + field(c, otf::DELETED)
}

/// The byte offset of entry `i` of the table `c`.
#[inline]
fn entry(c: CellPtr, i: usize) -> usize {
    let buckets = field(c, otf::BUCKETS);
    let width = field(c, otf::WIDTH);
    otf::DATA + 8 * (buckets + i * width)
}

/// The key of entry `i` (HOLE: deleted; undefined in a weak table: its key died).
#[cfg(test)]
pub(crate) fn key_at(t: u64, i: usize) -> u64 {
    let c = cell(t);
    rd(c, entry(c, i))
}

/// The value of entry `i` (a Map entry; for a Set entry, its key).
#[cfg(test)]
pub(crate) fn value_at(t: u64, i: usize) -> u64 {
    let c = cell(t);
    let e = entry(c, i);
    if field(c, otf::WIDTH) == MAP_WIDTH {
        rd(c, e + 8)
    } else {
        rd(c, e)
    }
}

// ---- keys and hashes -----------------------------------------------------------------------

/// The stored form of the key `k`: a number in its one canonical Value (`Value::number`: an
/// int32 when it is one, -0 as +0, one NaN), anything else as it is. Two keys are
/// SameValueZero exactly when their normal forms are [`same_key`].
#[inline(always)]
pub(crate) fn normalize(k: u64) -> u64 {
    if is_int32(k) || k & ep9_value::encoding::NUMBER_TAG == 0 {
        k
    } else {
        normal_double(k)
    }
}

/// [`normalize`] of the double `k`.
#[inline(never)]
fn normal_double(k: u64) -> u64 {
    match val(k).as_double() {
        Some(d) => Value::number(if d == 0.0 { 0.0 } else { d }).to_bits(),
        None => k,
    }
}

/// SameValueZero of two normalized keys: the same bits, two strings with the same code units,
/// or two BigInts with the same value.
#[inline]
fn same_key(a: u64, b: u64) -> bool {
    a == b
        || (is_string(a)
            && is_string(b)
            && !(string::is_atom(a) && string::is_atom(b))
            && string::equals(a, b))
        || (kind::is_bigint(a) && kind::is_bigint(b) && crate::bigint::equals(a, b))
}

/// The 32-bit hash of a key that is not a cell (a number, a boolean, null or undefined): the
/// low 32 bits of keyed SipHash-1-3 of its 8 bytes, with the per-process key. A fixed mix
/// (the old splitmix64 finalizer) has an inverse, so JS could make number keys that share one
/// bucket. The key keeps the buckets unknown to JS (R20 §7). Equal keys (normalized) have
/// equal bits, so they get equal hashes.
pub(crate) fn mix(x: u64) -> u32 {
    if is_int32(x) {
        mix_int(x)
    } else {
        string::sip13_word(x) as u32
    }
}

/// [`mix`] of the int32 `x`.
#[inline(always)]
fn mix_int(x: u64) -> u32 {
    // As a u32, a negative number is above every small one.
    let i = int32_of(x) as u32 as usize;
    if i < SMALL_INTS {
        small_int_hash(i, x)
    } else {
        string::sip13_word(x) as u32
    }
}

#[inline(always)]
fn is_int32(v: u64) -> bool {
    v & ep9_value::encoding::NUMBER_TAG == ep9_value::encoding::NUMBER_TAG
}

/// The int32 keys `0..SMALL_INTS` keep their hash (INT-HASH): line numbers, ids and counters are
/// the common number keys of a Map or a Set, and the SipHash rounds were about a fifth of the time
/// of a lookup with such a key (a profile of the JetStream row Basic).
const SMALL_INTS: usize = 4096;

static HASHES: [AtomicU32; SMALL_INTS] = [const { AtomicU32::new(0) }; SMALL_INTS];

/// [`mix`] of the int32 `x` if it is in the table of the small ones.
#[inline(always)]
fn known_int_hash(x: u64) -> Option<u32> {
    let i = int32_of(x) as u32 as usize;
    if i >= SMALL_INTS {
        return None;
    }
    let h = HASHES[i].load(Ordering::Relaxed);
    (h != 0).then_some(h)
}

/// [`mix`] of the int32 key `i` below [`SMALL_INTS`] with the Value bits `x`: read from a table
/// of the process (the hash key is one per process too), filled at the first use of each `i`. The
/// answer is the SipHash value in every case: 0 marks an empty place, and a key whose hash is 0
/// is computed each time. A race stores the same word twice.
#[inline(always)]
fn small_int_hash(i: usize, x: u64) -> u32 {
    let h = HASHES[i].load(Ordering::Relaxed);
    if h != 0 {
        return h;
    }
    let h = string::sip13_word(x) as u32;
    HASHES[i].store(h, Ordering::Relaxed);
    h
}

/// The private name under which an object keeps its identity hash (H12-Q1): one per isolate
/// (`symbol::identity_hash_key`, made by `symbol::install`), so an object has the same hash
/// in every realm. Not a GC point.
fn hash_key(rt: &Runtime) -> u64 {
    let k = symbol::identity_hash_key(rt);
    debug_assert!(is_symbol(k), "symbol::install made the identity-hash key");
    k
}

/// True if the object `o` has an identity hash (word0 flag bit 9). Not a GC point.
fn has_hash(o: u64) -> bool {
    // SAFETY: `o` is a live object cell (crate invariant).
    unsafe { cell(o).header() }.flags() & kind::FLAG_HASH_PRESENT != 0
}

/// The identity hash of the object `o` (H12-Q1): the stored one, or, with `create`, a new
/// 30-bit value from the isolate's PRNG (`symbol::next_identity_hash`), stored as an own
/// property under the private name [`hash_key`] with attributes {} (a raw store that ignores
/// `[[Extensible]]`, so a frozen object can be a key), with word0 flag bit 9 set. `None` when
/// `o` has none and `create` is false. GC point only when it creates one.
pub(crate) fn identity_hash(rt: &Runtime, o: u64, create: bool) -> Option<u32> {
    debug_assert!(is_object(o));
    if has_hash(o)
        && let Some(h) = kept_hash(rt, o)
    {
        return Some(h);
    }
    if !create {
        return None;
    }
    // GC points: `o` lives in a Rust local (CSS).
    let key = hash_key(rt);
    let h = symbol::next_identity_hash(rt);
    props::own_add(rt, o, key, int32_bits(h as i32), 0);
    // SAFETY: `o` is a live object cell (crate invariant).
    let header = unsafe { cell(o).header() };
    header.set_flags(header.flags() | kind::FLAG_HASH_PRESENT);
    Some(h)
}

/// [`kept_hash`] if the field is known. Not a GC point.
#[inline(always)]
fn known_hash(rt: &Runtime, o: u64) -> Option<u32> {
    match rt.shape_cache.traps().ready().hash_field(o) {
        Some(h) if is_int32(h) => Some(h as u32),
        _ => None,
    }
}

/// The identity hash that the object `o` keeps under [`hash_key`]. The field is one fact of the
/// ShapeId of `o`: `abi::ready` keeps it, so the common read is one load from that field. Not a
/// GC point.
#[inline(always)]
fn kept_hash(rt: &Runtime, o: u64) -> Option<u32> {
    known_hash(rt, o).or_else(|| find_hash(rt, o))
}

/// [`kept_hash`] by a lookup of the property; it also notes the field for the ShapeId of `o`.
#[cold]
#[inline(never)]
fn find_hash(rt: &Runtime, o: u64) -> Option<u32> {
    let key = hash_key(rt);
    let (h, _) = props::own_get_with(rt, o, key, Probe::Bits)?;
    rt.shape_cache.traps().ready().note_hash(rt, o, key);
    val(h).as_int32().map(|h| h as u32)
}

/// The hash of the normalized key `k`; an object without an identity hash gets one only if
/// `create` (else `None`: it is not a key of any table). GC point only for a new identity
/// hash.
#[inline]
pub(crate) fn hash_of(rt: &Runtime, k: u64, create: bool) -> Option<u32> {
    if !kind::is_cell_bits(k) {
        Some(mix(k))
    } else if is_string(k) {
        Some(string::hash(k))
    } else if is_symbol(k) {
        Some(symbol::hash(k))
    } else if is_object(k) {
        identity_hash(rt, k, create)
    } else if kind::is_bigint(k) {
        // By value (H12-Q2: no address input), so equal BigInts share a bucket.
        Some(crate::bigint::hash(k))
    } else {
        Some(mix(k))
    }
}

// ---- lookups -------------------------------------------------------------------------------

/// The table of the walks below: its cell and the bytes of an entry. The width of an entry is a
/// fact of the class ([`Class`]), so the walks of a known class read no width.
#[derive(Clone, Copy)]
struct Entries {
    c: CellPtr,
    stride: usize,
}

impl Entries {
    /// Of any table, by its own width.
    #[inline(always)]
    fn of(c: CellPtr) -> Entries {
        Entries {
            c,
            stride: 8 * field(c, otf::WIDTH),
        }
    }

    /// The offset of the entry `i`.
    #[inline(always)]
    fn at(self, i: usize) -> usize {
        let e = otf::DATA + 8 * field(self.c, otf::BUCKETS) + i * self.stride;
        debug_assert!(e == entry(self.c, i));
        e
    }

    /// Stores the value `v` of the entry at `e` of a Map; nothing for a Set.
    #[inline(always)]
    fn set_value(self, rt: &Runtime, e: usize, v: u64) {
        if self.stride == 8 * MAP_WIDTH {
            wr(&rt.heap, self.c, e + 8, v);
        }
    }

    /// The key and the value of the entry at `e`; a Set gives its key twice.
    #[inline(always)]
    fn pair(self, e: usize) -> (u64, u64) {
        let k = rd(self.c, e);
        let v = if self.stride == 8 * MAP_WIDTH {
            rd(self.c, e + 8)
        } else {
            k
        };
        (k, v)
    }

    /// The walk of the chain of the hash `h`: the offset of the first entry whose offset `is`
    /// takes, or [`NONE`]. The head alone answers for most hashes that are not there ([`link`]).
    #[inline(always)]
    fn find(self, h: u32, is: impl Fn(usize) -> bool) -> usize {
        let buckets = field(self.c, otf::BUCKETS);
        let head = rd(self.c, otf::DATA + 8 * (h as usize & (buckets - 1)));
        if !link::may_hold(head, h) {
            return NONE;
        }
        // An entry `n` counts from 1.
        let zero = otf::DATA + 8 * buckets - self.stride;
        let mut n = link::next(head);
        while n != 0 {
            let e = zero + n * self.stride;
            debug_assert!(e == entry(self.c, n - 1));
            if is(e) {
                return e;
            }
            n = link::next(self.link(e));
        }
        NONE
    }

    /// The chain word of the entry at `e`.
    #[inline(always)]
    fn link(self, e: usize) -> u64 {
        rd(self.c, e + self.stride - 8)
    }

    /// The entry of the key `k`, whose equal is the same word: a number, another immediate, an
    /// object or a symbol.
    #[inline(always)]
    fn find_word(self, k: u64, h: u32) -> usize {
        self.find(h, |e| rd(self.c, e) == k)
    }

    /// The entry of the key `k` that another word can be equal to: the same hash first, then
    /// `same` on the stored key.
    #[inline(always)]
    fn find_text(self, k: u64, h: u32, same: impl Fn(u64) -> bool) -> usize {
        self.find(h, |e| {
            link::hash(self.link(e)) == h && {
                let stored = rd(self.c, e);
                stored == k || same(stored)
            }
        })
    }

    /// The entry of the normalized key `k` with the hash `h`, or [`NONE`]. Not a GC point.
    ///
    /// | Key | Compare |
    /// |---|---|
    /// | a number, another immediate, an object, a symbol | the bits ([`same_key`] of these is `==`: a stored string or BigInt is another cell) |
    /// | a string | the hash, then the bits, else the text unless both are atoms |
    /// | a BigInt | the hash, then [`same_key`] (the value) |
    #[inline(always)]
    fn find_key(self, k: u64, h: u32) -> usize {
        if is_string(k) {
            self.find_string(k, h)
        } else if kind::is_bigint(k) {
            self.find_text(k, h, |stored| same_key(stored, k))
        } else {
            self.find_word(k, h)
        }
    }

    /// [`Entries::find_key`] of a string.
    #[inline(never)]
    fn find_string(self, k: u64, h: u32) -> usize {
        self.find_text(k, h, same_text(k))
    }

    /// The entry of the key `k`, or [`NONE`]. Not a GC point (a lookup makes no identity hash). A
    /// weak table holds only objects and symbols: any other key is not there (and undefined must
    /// not find an entry whose key the GC cleared).
    ///
    /// The usual number, object and symbol have a hash that is one load away: such a lookup calls
    /// nothing, so a caller that ends with it saves no register. Any other key takes
    /// [`Entries::lookup_far`].
    #[inline(always)]
    fn lookup(self, rt: &Runtime, k: u64) -> usize {
        match near(rt, k) {
            Near::Hash(h) => self.find_word(k, h),
            Near::NoHash => NONE,
            Near::Text => self.lookup_string(k),
            Near::Far => self.lookup_far(rt, k),
        }
    }

    /// [`Entries::lookup`] of a string.
    #[inline(never)]
    fn lookup_string(self, k: u64) -> usize {
        self.find_text(k, string::hash(k), same_text(k))
    }

    /// [`Entries::lookup`] of any key that is no string.
    #[inline(never)]
    fn lookup_far(self, rt: &Runtime, k: u64) -> usize {
        if is_int32(k) {
            return self.find_word(k, mix_int(k));
        }
        // (undefined in a weak table is a cleared key)
        if !is_object(k) && rd_i32(self.c, otf::FLAGS) & FLAG_WEAK_KEYS != 0 {
            return NONE;
        }
        let k = normalize(k);
        match hash_of(rt, k, false) {
            Some(h) => self.find_key(k, h),
            None => NONE,
        }
    }
}

/// What a few loads tell of the hash of a key.
enum Near {
    /// The key is its own normal form with this hash, and only the same word is equal to it.
    Hash(u32),
    /// An object with no identity hash: a key of no table.
    NoHash,
    /// A string.
    Text,
    /// Any other key.
    Far,
}

/// The hash of the key `k` if it is one load away: a small int32 that was hashed before, an object
/// whose hash field is known, a symbol. Not a GC point.
#[inline(always)]
fn near(rt: &Runtime, k: u64) -> Near {
    let h = if is_int32(k) {
        known_int_hash(k)
    } else if kind::is_cell_bits(k) {
        // The kinds of `is_string` and `is_object`, in one switch.
        match kind::cell_kind(k) {
            16..=63 if !has_hash(k) => return Near::NoHash,
            16..=63 => known_hash(rt, k),
            SYMBOL => Some(symbol::hash(k)),
            1..=7 => return Near::Text,
            _ => None,
        }
    } else {
        None
    };
    h.map_or(Near::Far, Near::Hash)
}

/// True for a stored key, not the same cell as the string `k`, that is a string with the same text.
/// The caller compared the hashes. (A deleted entry holds HOLE, and a number can have the hash of a
/// string.)
#[inline(always)]
fn same_text(k: u64) -> impl Fn(u64) -> bool {
    let atom = string::is_atom(k);
    move |stored| {
        is_string(stored) && !(atom && string::is_atom(stored)) && string::equals(stored, k)
    }
}

const SYMBOL: u8 = kind::SYMBOL.get();

/// The offset of no entry.
pub(crate) const NONE: usize = 0;

/// The offset of the entry of the key `k` in the table `t`, or [`NONE`]. Not a GC point.
pub(crate) fn entry_in(rt: &Runtime, t: u64, k: u64) -> usize {
    debug_assert!(kind::cell_kind(t) == kind::ORDERED_TABLE.get());
    Entries::of(cell(t)).lookup(rt, k)
}

/// The number of the entry of the key `k` in the table `t`, if any. Not a GC point.
#[cfg(test)]
pub(crate) fn lookup(rt: &Runtime, t: u64, k: u64) -> Option<usize> {
    let (e, table) = (entry_in(rt, t, k), Entries::of(cell(t)));
    (e != NONE).then(|| (e - table.at(0)) / table.stride)
}

/// The value of the entry at the offset `e` of the table `t` of a Map or a WeakMap.
pub(crate) fn value_in(t: u64, e: usize) -> u64 {
    debug_assert!(e != NONE);
    let (_, v) = Entries::of(cell(t)).pair(e);
    v
}

// ---- the whole step of one method (COLL-LEAN) ----------------------------------------------
//
// `get`, `has`, `size`, `set`, `add` and `delete` read the collection object once: the class
// (RequireInternalSlot), the slots cell, the table and its flags. A receiver or a table that
// fails one of these tests gets no answer here: the caller (`abi/collections.rs`) then takes the
// steps with one check each, which throw the TypeError or panic (SAFE-COLL-FORGE).

/// The table of the collection object `o` of the class `of`; `None` if `o` is not one, or its
/// slot holds no live table with the entries of that class. The tests of `object::slot_class`,
/// `object::slot_get` and [`table_of`], in one pass. Not a GC point.
#[inline(always)]
fn live_table(o: u64, of: Class) -> Option<Entries> {
    if object::slot_class(o) != Some(of.id) {
        return None;
    }
    let slots = rd(cell(o), object::slot_obj::SLOTS);
    if kind::cell_kind(slots) != kind::ELEMENTS.get()
        || rd_i32(cell(slots), object::elems::CAPACITY) as usize <= TABLE_SLOT
    {
        return None;
    }
    let t = rd(cell(slots), object::elems::DATA + 8 * TABLE_SLOT);
    if kind::cell_kind(t) != kind::ORDERED_TABLE.get() || rd_i32(cell(t), otf::FLAGS) != of.flags()
    {
        return None;
    }
    debug_assert!(field(cell(t), otf::WIDTH) == of.width);
    Some(Entries {
        c: cell(t),
        stride: of.stride(),
    })
}

/// `get` of the key `k` in the collection object `o` of the class `of`: its value (undefined for
/// a key that is not there); `None` if [`live_table`] has none. Not a GC point.
#[inline(always)]
pub(crate) fn get_of(rt: &Runtime, o: u64, of: Class, k: u64) -> Option<u64> {
    debug_assert!(of.width == MAP_WIDTH);
    let t = live_table(o, of)?;
    let e = t.lookup(rt, k);
    Some(if e != NONE { rd(t.c, e + 8) } else { UNDEFINED })
}

/// `has` of the key `k`, as [`get_of`]. Not a GC point.
#[inline(always)]
pub(crate) fn has_of(rt: &Runtime, o: u64, of: Class, k: u64) -> Option<bool> {
    Some(live_table(o, of)?.lookup(rt, k) != NONE)
}

/// What [`entry_of`] gives for a collection that it cannot read.
pub(crate) const NO_TABLE: (u64, usize) = (0, NONE);

/// The entry of the key `k` in the collection object `o` of the class `of`: (the table, the
/// offset), with [`NONE`] for no entry; [`NO_TABLE`] if [`live_table`] has none. Not a GC point.
pub(crate) fn entry_of(rt: &Runtime, o: u64, of: Class, k: u64) -> (u64, usize) {
    let Some(t) = live_table(o, of) else {
        return NO_TABLE;
    };
    (t.c.to_value().to_bits(), t.lookup(rt, k))
}

/// The live entry count of the collection object `o` of the class `of`; `None` if
/// [`live_table`] has none. Not a GC point.
#[inline]
pub(crate) fn size_of(o: u64, of: Class) -> Option<usize> {
    live_table(o, of).map(|t| field(t.c, otf::LIVE))
}

/// [`set`] on the collection object `o` of the class `of`; `None` (nothing done) if
/// [`live_table`] has none. GC point.
pub(crate) fn put(
    rt: &Runtime,
    o: u64,
    of: Class,
    k: u64,
    v: u64,
) -> Option<Result<(), TableFull>> {
    let t = live_table(o, of)?;
    Some(set_in(rt, o, t, k, v))
}

/// [`put`] when it needs no GC point: false (nothing done) if [`live_table`] has none, if the key
/// is an object with no identity hash, if a new entry has no room, and for a weak collection if
/// the key is no object.
#[inline(always)]
pub(crate) fn put_in_place(rt: &Runtime, o: u64, of: Class, k: u64, v: u64) -> bool {
    let Some(t) = live_table(o, of) else {
        return false;
    };
    if of.weak && !is_object(k) {
        return false;
    }
    let h = match near(rt, k) {
        Near::Hash(h) => h,
        Near::NoHash => return false,
        Near::Text => return put_text(rt, t, k, v),
        Near::Far => return put_far(rt, t, k, v),
    };
    let e = t.find_word(k, h);
    if e == NONE {
        return append_if_room(rt, t, k, v, h);
    }
    t.set_value(rt, e, v);
    true
}

/// [`put_in_place`] of a string.
#[inline(never)]
fn put_text(rt: &Runtime, t: Entries, k: u64, v: u64) -> bool {
    let h = string::hash(k);
    let e = t.find_text(k, h, same_text(k));
    if e == NONE {
        return append_if_room(rt, t, k, v, h);
    }
    t.set_value(rt, e, v);
    true
}

/// [`put_in_place`] of any other key whose hash is not [`near`].
#[inline(never)]
fn put_far(rt: &Runtime, t: Entries, k: u64, v: u64) -> bool {
    let k = normalize(k);
    let Some(h) = hash_of(rt, k, false) else {
        return false;
    };
    let e = t.find_key(k, h);
    if e == NONE {
        return append_if_room(rt, t, k, v, h);
    }
    t.set_value(rt, e, v);
    true
}

/// [`append`] if `t` is not full; else false. Not a GC point.
#[inline(never)]
fn append_if_room(rt: &Runtime, t: Entries, k: u64, v: u64, h: u32) -> bool {
    let room = used(t.c) < field(t.c, otf::CAPACITY);
    if room {
        append(rt, t, k, v, h);
    }
    room
}

/// True if the collection object `o` of the class `of` has no entry, not even a deleted one, so
/// `clear` changes nothing; `None` if [`live_table`] has none. Not a GC point.
pub(crate) fn is_unused(o: u64, of: Class) -> Option<bool> {
    live_table(o, of).map(|t| used(t.c) == 0)
}

/// [`delete`] on the collection object `o` of the class `of`; `None` (nothing done) if
/// [`live_table`] has none. Not a GC point.
#[inline]
pub(crate) fn remove(rt: &Runtime, o: u64, of: Class, k: u64) -> Option<bool> {
    let t = live_table(o, of)?;
    Some(delete_in(rt, t, k))
}

/// Gives the empty table of the collection object `o` room for `n` entries, so that `n` inserts
/// make no rehash: the capacity that growth by doubling would end at ([`grown_capacity`]).
/// Nothing if the table is in use, or `n` is past [`MAX_CAPACITY`] (then the insert that does not
/// fit throws). A caller that does not know how many of its keys are distinct gives a small `n`
/// and calls [`fit`] after the inserts. GC point.
pub(crate) fn reserve(rt: &Runtime, o: u64, n: usize) {
    let old = table_of(o);
    let oc = cell(old);
    if used(oc) != 0 || n <= field(oc, otf::CAPACITY) || n > MAX_CAPACITY {
        return;
    }
    let (capacity, width) = (grown_capacity(n), field(oc, otf::WIDTH));
    // GC point: `o` and `old` live in Rust locals (CSS).
    let t = new_table(rt, capacity, buckets_for(capacity), width, is_weak(old));
    forward(rt, old, t, 0);
    object::slot_set(rt, o, TABLE_SLOT, t);
}

/// The capacity of a table that `n` inserts of distinct keys into an empty one leave (`n` at most
/// [`MAX_CAPACITY`]).
fn grown_capacity(n: usize) -> usize {
    n.next_power_of_two().max(MIN_CAPACITY)
}

/// Takes back the room that [`reserve`] gave the table of the collection object `o` and that no
/// entry uses: the table then has the capacity that its entries would have grown it to. Nothing
/// if it has that already. GC point.
pub(crate) fn fit(rt: &Runtime, o: u64) {
    let c = cell(table_of(o));
    let capacity = grown_capacity(used(c));
    if capacity < field(c, otf::CAPACITY) {
        move_to(rt, o, capacity);
    }
}

// ---- writes --------------------------------------------------------------------------------

/// The table is full and holds [`MAX_CAPACITY`] entries already.
#[derive(Debug)]
pub(crate) struct TableFull;

/// The internal slot of a Map, Set, WeakMap or WeakSet object that holds its table.
pub(crate) const TABLE_SLOT: usize = 0;

/// The table of the collection object `o` (internal slot [`TABLE_SLOT`]). Panics in every
/// build if the slot holds no live table: safe code can write the slot (`Cx::set_slot`), and
/// every table read and write trusts the cell's own fields (SAFE-COLL-FORGE).
pub(crate) fn table_of(o: u64) -> u64 {
    let t = checked(object::slot_get(o, TABLE_SLOT));
    assert!(
        rd_i32(cell(t), otf::FLAGS) & FLAG_OBSOLETE == 0,
        "the table slot of a collection holds an obsolete table"
    );
    t
}

/// `t` if it is an ORDERED_TABLE cell (live or obsolete). Panics in every build otherwise:
/// the slot that held `t` is one that safe code can write (SAFE-COLL-FORGE).
pub(crate) fn checked(t: u64) -> u64 {
    assert!(
        kind::cell_kind(t) == kind::ORDERED_TABLE.get(),
        "a collection slot holds no ORDERED_TABLE cell"
    );
    t
}

/// Sets the value of the key `k` (normalized here) to `v` (ignored for a Set), or appends a
/// new entry, in the table of the collection object `o`: Map.prototype.set (§24.1.3.9),
/// Set.prototype.add (§24.2.4.1) and the weak ones. A full table is rehashed first. GC point
/// (a new identity hash, a rehash).
pub(crate) fn set(rt: &Runtime, o: u64, k: u64, v: u64) -> Result<(), TableFull> {
    set_in(rt, o, Entries::of(cell(table_of(o))), k, v)
}

/// [`set`] with the table `t` of `o`.
#[inline(always)]
fn set_in(rt: &Runtime, o: u64, mut t: Entries, k: u64, v: u64) -> Result<(), TableFull> {
    let k = normalize(k);
    // GC point: `o`, `t`, `k` and `v` live in Rust locals (CSS). No JS runs, so `t` stays the
    // table of `o`.
    let hash = hash_of(rt, k, true).expect("a new key gets a hash");
    let e = t.find_key(k, hash);
    if e != NONE {
        t.set_value(rt, e, v);
        return Ok(());
    }
    if used(t.c) == field(t.c, otf::CAPACITY) {
        // GC point: `o`, `k` and `v` live in Rust locals.
        t.c = cell(rehash(rt, o)?);
    }
    append(rt, t, k, v, hash);
    Ok(())
}

/// Appends the entry (k, v) with hash `hash` at the next free index of `t` (not full) and
/// links it first in its chain. Not a GC point.
#[inline(always)]
fn append(rt: &Runtime, t: Entries, k: u64, v: u64, hash: u32) {
    let c = t.c;
    // The geometry and the counts of the table are read once.
    let live = field(c, otf::LIVE);
    let i = live + field(c, otf::DELETED);
    debug_assert!(i == used(c) && i < field(c, otf::CAPACITY));
    let buckets = field(c, otf::BUCKETS);
    let e = otf::DATA + 8 * buckets + i * t.stride;
    let b = otf::DATA + 8 * (hash as usize & (buckets - 1));
    debug_assert!(e == entry(c, i));
    wr(&rt.heap, c, e, k);
    if t.stride == 8 * MAP_WIDTH {
        wr(&rt.heap, c, e + 8, v);
    }
    // E1: a link word is no cell.
    let head = rd(c, b);
    init(c, e + t.stride - 8, link::chain(head, hash));
    init(c, b, link::head(head, hash, i + 1));
    set_field(c, otf::LIVE, live + 1);
}

/// Deletes the key `k` from the table of the collection object `o`: true if it was there. The entry keeps its place and its chain link;
/// its key becomes HOLE and its value undefined. Not a GC point.
pub(crate) fn delete(rt: &Runtime, o: u64, k: u64) -> bool {
    delete_in(rt, Entries::of(cell(table_of(o))), k)
}

/// [`delete`] from the table `t`.
#[inline(always)]
fn delete_in(rt: &Runtime, t: Entries, k: u64) -> bool {
    let e = t.lookup(rt, k);
    if e == NONE {
        return false;
    }
    delete_entry(t, e);
    true
}

/// Deletes the live entry at `e` of the table `t`. Not a GC point.
#[inline(always)]
fn delete_entry(t: Entries, e: usize) {
    let c = t.c;
    // E1: HOLE and undefined are not cells.
    init(c, e, HOLE);
    if t.stride == 8 * MAP_WIDTH {
        init(c, e + 8, UNDEFINED);
    }
    set_field(c, otf::LIVE, field(c, otf::LIVE) - 1);
    set_field(c, otf::DELETED, field(c, otf::DELETED) + 1);
}

/// Empties the collection object `o`: it gets a new empty table, and the old one forwards to it
/// with [`FLAG_CLEARED`], so a live cursor goes on at entry 0 of the new one. GC point.
pub(crate) fn clear(rt: &Runtime, o: u64) {
    let old = table_of(o);
    if used(cell(old)) == 0 {
        return;
    }
    let width = field(cell(old), otf::WIDTH);
    // GC point: `old` lives in a Rust local.
    let t = new_empty(rt, width, is_weak(old));
    forward(rt, old, t, FLAG_CLEARED);
    object::slot_set(rt, o, TABLE_SLOT, t);
}

/// Empties an internal cursor-less Set (`o`) in place without allocating: scrubs every used
/// entry's key and chain slots to `UNDEFINED`, resets bucket heads to [`link::NONE`], and zeroes
/// `LIVE` and `DELETED`. Not a GC point; all writes are non-cells (E1).
pub(crate) fn clear_in_place(o: u64) {
    let Some(t) = live_table(o, Class::SET) else {
        return;
    };
    let c = t.c;
    let n = used(c);
    if n == 0 {
        return;
    }
    let buckets = field(c, otf::BUCKETS);
    let first = otf::DATA + 8 * buckets;
    for i in 0..n {
        let e = first + i * t.stride;
        // E1: UNDEFINED is not a cell, so no write barrier is needed.
        init(c, e, UNDEFINED);
        init(c, e + 8, UNDEFINED);
    }
    for b in 0..buckets {
        // E1: a link word is not a cell.
        init(c, otf::DATA + 8 * b, link::NONE);
    }
    set_field(c, otf::LIVE, 0);
    set_field(c, otf::DELETED, 0);
}

/// Replaces the table of the collection object `o` (full) by a new one with the live
/// entries in order; deleted entries and dead weak keys are dropped. The new capacity is the
/// old one if half of it or more was deleted, else twice it; then it halves while a quarter
/// of it still holds every live entry and one more, so at least half of it is free after the
/// rehash (amortized O(1) inserts). The old table forwards to the new one. Returns the new
/// table. GC point.
fn rehash(rt: &Runtime, o: u64) -> Result<u64, TableFull> {
    let old = table_of(o);
    let oc = cell(old);
    let weak = is_weak(old);
    // The count of a strong table is exact; a weak one still counts the keys that the GC cleared.
    let live = if weak {
        let t = Entries::of(oc);
        let first = t.at(0);
        (0..used(oc))
            .filter(|&i| survives(rd(oc, first + i * t.stride), weak))
            .count()
    } else {
        field(oc, otf::LIVE)
    };
    let needed = live + 1;
    if needed > MAX_CAPACITY {
        return Err(TableFull);
    }
    let cap = field(oc, otf::CAPACITY);
    let mut capacity = if field(oc, otf::DELETED) >= cap / 2 {
        cap
    } else {
        2 * cap
    };
    while capacity > MIN_CAPACITY && capacity / 4 >= needed {
        capacity /= 2;
    }
    Ok(move_to(rt, o, capacity.clamp(MIN_CAPACITY, MAX_CAPACITY)))
}

/// Replaces the table of the collection object `o` by a new one of `capacity` entries (a power of
/// 2 that holds each live one), with the live entries in order; the old table forwards to the new
/// one, which is the result. GC point.
fn move_to(rt: &Runtime, o: u64, capacity: usize) -> u64 {
    let old = table_of(o);
    let oc = cell(old);
    let (weak, width) = (is_weak(old), field(oc, otf::WIDTH));
    let buckets = buckets_for(capacity);
    // GC point: `o` and `old` live in Rust locals. A weak key that dies in it is cleared, and
    // the copy below skips it.
    let t = new_table(rt, capacity, buckets, width, weak);
    copy_entries(oc, cell(t), capacity, buckets, width, weak);
    forward(rt, old, t, 0);
    object::slot_set(rt, o, TABLE_SLOT, t);
    t
}

/// Copies the live entries of the table `oc` in order into the table `c` of the same `width`, which
/// was made with no GC point since: so its stores take no barrier (E2). The chain word of an entry
/// has the hash of its key: no key is read. Not a GC point.
fn copy_entries(
    oc: CellPtr,
    c: CellPtr,
    capacity: usize,
    buckets: usize,
    width: usize,
    weak: bool,
) {
    let put = InitStores::new();
    let stride = 8 * width;
    let (from, to) = (Entries::of(oc).at(0), otf::DATA + 8 * buckets);
    let mut n = 0;
    for i in 0..used(oc) {
        let e = from + i * stride;
        let k = rd(oc, e);
        if !survives(k, weak) {
            continue;
        }
        assert!(n < capacity, "the live entries fit in the new table");
        let hash = link::hash(rd(oc, e + stride - 8));
        let d = to + n * stride;
        put.init(c, d, k);
        if width == MAP_WIDTH {
            put.init(c, d + 8, rd(oc, e + 8));
        }
        let b = otf::DATA + 8 * (hash as usize & (buckets - 1));
        let head = rd(c, b);
        n += 1;
        put.init(c, d + stride - 8, link::chain(head, hash));
        put.init(c, b, link::head(head, hash, n));
    }
    set_field(c, otf::LIVE, n);
}

/// [`copy_entries`] of a table `oc` with no deleted entry into the table `c` with as many buckets: each bucket
/// head and each word of an entry is the same in both, because each chain has the entries of its bucket in the
/// order of their indices. Not a GC point.
fn copy_whole(oc: CellPtr, c: CellPtr, buckets: usize, width: usize) {
    let live = field(oc, otf::LIVE);
    let words = buckets + live * width;
    assert!(live <= field(c, otf::CAPACITY) && live <= field(oc, otf::CAPACITY));
    let put = InitStores::new();
    let at = |i: usize| otf::DATA + 8 * i;
    let mut i = 0;
    // Two words in one step: each is a load and a store of its own (H11).
    while i + 1 < words {
        let (a, b) = (rd(oc, at(i)), rd(oc, at(i + 1)));
        put.init(c, at(i), a);
        put.init(c, at(i + 1), b);
        i += 2;
    }
    if i < words {
        put.init(c, at(i), rd(oc, at(i)));
    }
    set_field(c, otf::LIVE, live);
}

/// Gives the collection object `to`, whose table is not in use, the entries of `from`, in order: the
/// table that one insert after the other would make. Both are of the class `of`, a strong one. The
/// number of the entries; `None` (nothing done) if one of the two is not, or `to` has an entry. GC
/// point.
pub(crate) fn copy_into(rt: &Runtime, to: u64, from: u64, of: Class) -> Option<usize> {
    copy_with_room(rt, to, from, of, 0)
}

/// [`copy_into`], with room for `more` entries after those of `from`. GC point.
#[inline(always)]
fn copy_with_room(rt: &Runtime, to: u64, from: u64, of: Class, more: usize) -> Option<usize> {
    let (t, f) = (live_table(to, of)?, live_table(from, of)?);
    if of.weak || used(t.c) != 0 {
        return None;
    }
    let live = field(f.c, otf::LIVE);
    if live == 0 {
        return Some(0);
    }
    let capacity = grown_capacity(live + more).max(field(t.c, otf::CAPACITY));
    let buckets = buckets_for(capacity);
    let old = t.c.to_value().to_bits();
    // GC point: the two objects and their tables live in Rust locals (CSS). No JS runs, so the
    // tables stay the ones of the objects.
    let new = new_table(rt, capacity, buckets, of.width, false);
    if field(f.c, otf::DELETED) == 0 && field(f.c, otf::BUCKETS) == buckets {
        copy_whole(f.c, cell(new), buckets, of.width);
    } else {
        copy_entries(f.c, cell(new), capacity, buckets, of.width, false);
    }
    forward(rt, old, new, 0);
    object::slot_set(rt, to, TABLE_SLOT, new);
    Some(live)
}

// ---- two Sets (abi/set_ops.rs) --------------------------------------------------------------

/// The Set methods that make a new Set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Combine {
    Union,
    Intersection,
    Difference,
    SymmetricDifference,
}

/// The words of the marks of [`Entries::mark_missing`]: a bit for each entry of a table.
const MARKS: usize = 16;

/// The elements of a Set up to which the Set methods count nothing first: the table for them is small in any case.
const FEW: usize = 8;

impl Entries {
    /// The live keys in order, each with its hash (that of its chain word: no key is read).
    #[inline(always)]
    fn keys(self) -> impl Iterator<Item = (u64, u32)> {
        let first = self.at(0);
        (0..used(self.c)).filter_map(move |i| {
            let e = first + i * self.stride;
            let k = rd(self.c, e);
            (k != HOLE).then(|| (k, link::hash(self.link(e))))
        })
    }

    #[inline(always)]
    fn holds(self, (k, h): (u64, u32)) -> bool {
        self.find_key(k, h) != NONE
    }

    /// Marks the entries whose keys `other` does not have: their count. `marks` is clear.
    #[inline(always)]
    fn mark_missing(self, other: Entries, marks: &mut [u64; MARKS]) -> usize {
        let (first, end) = (self.at(0), used(self.c));
        let mut n = 0;
        for (w, marks) in marks[..end.div_ceil(64)].iter_mut().enumerate() {
            // (a register for the word: a store and a load of it for each entry would be a chain)
            let mut word = 0;
            for i in 64 * w..end.min(64 * w + 64) {
                let e = first + i * self.stride;
                let k = rd(self.c, e);
                let missing = k != HOLE && !other.holds((k, link::hash(self.link(e))));
                word |= u64::from(missing) << (i % 64);
            }
            *marks = word;
            n += word.count_ones() as usize;
        }
        n
    }

    /// The keys of the entries that [`Entries::mark_missing`] marked, in order, each with its hash.
    #[inline(always)]
    fn marked(self, marks: &[u64; MARKS]) -> impl Iterator<Item = (u64, u32)> {
        let first = self.at(0);
        // (the words that can have a mark of this table)
        let words = &marks[..used(self.c).div_ceil(64)];
        let bits = words.iter().enumerate().flat_map(|(w, &word)| {
            let mut left = word;
            core::iter::from_fn(move || {
                let i = (left != 0).then(|| 64 * w + left.trailing_zeros() as usize)?;
                left &= left - 1;
                Some(i)
            })
        });
        bits.map(move |i| {
            let e = first + i * self.stride;
            (rd(self.c, e), link::hash(self.link(e)))
        })
    }
}

/// Adds the key `k` with the hash `h`, which is not in the Set `to`, to its table `t`. GC point: a full table is made
/// again; its keys and the tables of the other Sets, which stay as they are (no JS), live in cells that a Rust local
/// of [`combine`] holds.
#[inline(always)]
fn add_key(rt: &Runtime, to: u64, t: &mut Entries, (k, h): (u64, u32)) {
    if used(t.c) == field(t.c, otf::CAPACITY) {
        t.c = cell(rehash(rt, to).expect("below the most entries of a table"));
    }
    append(rt, *t, k, UNDEFINED, h);
}

/// [`combine`] of tables with at most 64 * [`MARKS`] entries: the keys that are new are counted first, so their table
/// has its size at once. A function of its own, because few elements do not pay for its frame. GC point.
#[inline(never)]
fn combine_counted(
    rt: &Runtime,
    how: Combine,
    to: u64,
    a: u64,
    (ta, na): (Entries, usize),
    (tb, nb): (Entries, usize),
) {
    let mut marks = [0; MARKS];
    let marked = if how == Combine::Difference { ta } else { tb };
    let other = if how == Combine::Difference { tb } else { ta };
    let n = marked.mark_missing(other, &mut marks);
    match how {
        Combine::Union => drop(copy_with_room(rt, to, a, Class::SET, n)),
        Combine::Difference => reserve(rt, to, n),
        // (the other keys of `b` are the ones that `a` loses)
        _ => reserve(rt, to, na - (nb - n) + n),
    }
    let mut t = Entries::of(cell(table_of(to)));
    if how == Combine::SymmetricDifference {
        for key in ta.keys() {
            if !tb.holds(key) {
                add_key(rt, to, &mut t, key);
            }
        }
    }
    marked
        .marked(&marks)
        .for_each(|key| add_key(rt, to, &mut t, key));
}

/// Gives the new, empty Set `to` the elements that the Set method `how` finds for the Sets `a` (its receiver)
/// and `b`, in the order of its steps when no JS runs in them. False, with nothing done, if one of the three
/// has no live Set table. GC point: the three live in Rust locals (CSS).
pub(crate) fn combine(rt: &Runtime, how: Combine, to: u64, a: u64, b: u64) -> bool {
    let set = Class::SET;
    let (Some(ta), Some(tb)) = (live_table(a, set), live_table(b, set)) else {
        return false;
    };
    let (na, nb) = (field(ta.c, otf::LIVE), field(tb.c, otf::LIVE));
    if live_table(to, set).is_none_or(|t| used(t.c) != 0) || na + nb >= MAX_CAPACITY {
        return false;
    }
    let marks = used(ta.c).max(used(tb.c)) <= 64 * MARKS
        && match how {
            Combine::Union => na + nb > FEW,
            Combine::Difference => na > FEW && nb > na / 4,
            Combine::SymmetricDifference => na + nb > 2 * FEW && nb > na / 4,
            Combine::Intersection => false,
        };
    if marks {
        combine_counted(rt, how, to, a, (ta, na), (tb, nb));
        return true;
    }
    let add = |t: &mut Entries, key| add_key(rt, to, t, key);
    let table = || Entries::of(cell(table_of(to)));
    match how {
        Combine::Union => {
            copy_into(rt, to, a, set);
            let mut t = table();
            for key in tb.keys() {
                if !t.holds(key) {
                    add(&mut t, key);
                }
            }
        }
        Combine::Intersection => {
            let (few, other) = if na <= nb { (ta, tb) } else { (tb, ta) };
            reserve(rt, to, na.min(nb));
            let mut t = table();
            for key in few.keys() {
                if other.holds(key) {
                    add(&mut t, key);
                }
            }
            fit(rt, to);
        }
        // (a small `b`: a copy of the whole table without its few keys costs less than a lookup for each key)
        Combine::Difference | Combine::SymmetricDifference if nb <= na / 4 => {
            copy_into(rt, to, a, set);
            let mut t = table();
            let mut more = false;
            for key in tb.keys() {
                let e = t.find_key(key.0, key.1);
                if e != NONE {
                    delete_entry(t, e);
                } else {
                    more = true;
                }
            }
            if more && how == Combine::SymmetricDifference {
                for key in tb.keys() {
                    // (a key of `a` is not in `to` any more)
                    if !ta.holds(key) {
                        add(&mut t, key);
                    }
                }
            }
        }
        Combine::Difference | Combine::SymmetricDifference => {
            reserve(rt, to, na);
            let mut t = table();
            for key in ta.keys() {
                if !tb.holds(key) {
                    add(&mut t, key);
                }
            }
            if how == Combine::SymmetricDifference {
                for key in tb.keys() {
                    if !ta.holds(key) {
                        add(&mut t, key);
                    }
                }
            }
            fit(rt, to);
        }
    }
    true
}

/// True if the Set `b` has (`yes`), or has not, each element of the Set `a`; `None` if one of the two has no
/// live Set table. Not a GC point.
pub(crate) fn all_in(a: u64, b: u64, yes: bool) -> Option<bool> {
    let (ta, tb) = (live_table(a, Class::SET)?, live_table(b, Class::SET)?);
    Some(ta.keys().all(|key| tb.holds(key) == yes))
}

/// True if the key `k` of a table entry is live: not deleted (HOLE), and in a weak table
/// not cleared by the GC (undefined; a weak key is never undefined otherwise).
fn survives(k: u64, weak: bool) -> bool {
    k != HOLE && !(weak && k == UNDEFINED)
}

/// Marks `old` obsolete (with `extra` flags), replaces its entry keys and values with non-cell
/// markers so the obsolete table retains no keys or values (`int32(0)` for surviving keys and
/// `HOLE` for deleted/dead ones so [`settle`] still counts surviving entries before a cursor
/// index, or `UNDEFINED` after a `clear`), and makes bucket head 0 point to `new`.
fn forward(rt: &Runtime, old: u64, new: u64, extra: i32) {
    let c = cell(old);
    let flags = rd_i32(c, otf::FLAGS);
    debug_assert!(flags & FLAG_OBSOLETE == 0);
    let cleared = extra & FLAG_CLEARED != 0;
    let weak = flags & FLAG_WEAK_KEYS != 0;
    let width = field(c, otf::WIDTH);
    let stride = 8 * width;
    let first = otf::DATA + 8 * field(c, otf::BUCKETS);
    for i in 0..used(c) {
        let e = first + i * stride;
        // E1: UNDEFINED, int32(0) and HOLE are not cells, so no write barrier is needed.
        let key = if cleared {
            UNDEFINED
        } else if survives(rd(c, e), weak) {
            int32_bits(0)
        } else {
            HOLE
        };
        init(c, e, key);
        if width == MAP_WIDTH {
            init(c, e + 8, UNDEFINED);
        }
    }
    init(c, otf::FLAGS, int32_bits(flags | FLAG_OBSOLETE | extra));
    wr(&rt.heap, c, otf::DATA, new);
}

/// How many live entries the table `t` of a cursor ([`settle`]) has from entry `from` on. Not a GC point.
pub(crate) fn live_from(t: u64, from: usize) -> usize {
    let c = cell(t);
    let n = used(c);
    if from == 0 || field(c, otf::DELETED) == 0 {
        return field(c, otf::LIVE) - from.min(field(c, otf::LIVE));
    }
    (from.min(n)..n)
        .filter(|&i| rd(c, entry(c, i)) != HOLE)
        .count()
}

/// The keys (or the `values` of a Map) of the live entries of the table `t` of a cursor ([`settle`]) from
/// entry `from` on, in order. For a reader that inserts nothing and deletes nothing while it reads. Not a
/// GC point.
pub(crate) fn live_words(t: u64, from: usize, values: bool) -> impl Iterator<Item = u64> + Clone {
    let c = cell(t);
    debug_assert!(rd_i32(c, otf::FLAGS) & FLAG_OBSOLETE == 0);
    let (n, first, stride) = (used(c), entry(c, 0), 8 * field(c, otf::WIDTH));
    let word = if values && stride == 8 * MAP_WIDTH {
        8
    } else {
        0
    };
    (from.min(n)..n).filter_map(move |i| {
        let e = first + i * stride;
        (rd(c, e) != HOLE).then(|| rd(c, e + word))
    })
}

/// [`live_words`] of a table with no deleted entry: a plain run. `None` for another table. Not a GC point.
#[inline(always)]
pub(crate) fn whole_words(
    t: u64,
    from: usize,
    values: bool,
) -> Option<impl Iterator<Item = u64> + Clone> {
    let c = cell(t);
    debug_assert!(rd_i32(c, otf::FLAGS) & FLAG_OBSOLETE == 0);
    if rd_i32(c, otf::DELETED) != 0 {
        return None;
    }
    let (n, first, stride) = (used(c), entry(c, 0), 8 * field(c, otf::WIDTH));
    let from = from.min(n);
    let word = first
        + from * stride
        + if values && stride == 8 * MAP_WIDTH {
            8
        } else {
            0
        };
    Some((0..n - from).map(move |i| rd(c, word + i * stride)))
}

// ---- cursors -------------------------------------------------------------------------------

/// The key and the value of the next entry of the cursor (`t`, `i`) ([`cursor_next`]); a Set gives
/// its key twice. The common step (the table is live and its next entry is not deleted) reads the
/// table once. Not a GC point.
#[inline(always)]
pub(crate) fn next_entry(t: &mut u64, i: &mut usize) -> Option<(u64, u64)> {
    let c = cell(*t);
    if rd_i32(c, otf::FLAGS) & FLAG_OBSOLETE == 0 && *i < used(c) {
        let table = Entries::of(c);
        let (k, v) = table.pair(table.at(*i));
        if k != HOLE {
            *i += 1;
            return Some((k, v));
        }
    }
    next_entry_far(t, i)
}

/// [`next_entry`] past a deleted entry, from an obsolete table and at the end.
#[inline(never)]
fn next_entry_far(t: &mut u64, i: &mut usize) -> Option<(u64, u64)> {
    let e = cursor_next(t, i)?;
    let table = Entries::of(cell(*t));
    Some(table.pair(table.at(e)))
}

/// Moves the cursor (`t`, `i`) from an obsolete table to the live one that replaced it: to entry 0 after a
/// `clear`, else to the index of the first live entry at or after `i` (the count of live entries before `i`: a
/// rehash keeps their order). An `i` past the used entries counts as their end: a Map or Set Iterator keeps
/// `i` in a slot that safe code can write (SAFE-COLL-FORGE). Not a GC point.
#[inline(always)]
pub(crate) fn settle(t: &mut u64, i: &mut usize) {
    loop {
        let c = cell(*t);
        let flags = rd_i32(c, otf::FLAGS);
        if flags & FLAG_OBSOLETE == 0 {
            return;
        }
        *i = if flags & FLAG_CLEARED != 0 {
            0
        } else {
            let weak = flags & FLAG_WEAK_KEYS != 0;
            (0..(*i).min(used(c)))
                .filter(|&j| survives(rd(c, entry(c, j)), weak))
                .count()
        };
        *t = rd(c, otf::DATA);
    }
}

/// Moves the cursor (`t`, `i`) to the next live entry and returns it, past it; `None` at the
/// end (the cursor then stays at the end, so an entry added later is still seen). At an
/// obsolete table the cursor first moves to the table that replaced it ([`settle`]). Not a GC point.
pub(crate) fn cursor_next(t: &mut u64, i: &mut usize) -> Option<usize> {
    settle(t, i);
    let c = cell(*t);
    let n = used(c);
    while *i < n {
        let j = *i;
        *i += 1;
        if rd(c, entry(c, j)) != HOLE {
            return Some(j);
        }
    }
    None
}
