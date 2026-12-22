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
//! | +48 | flags (int32): bit 0 [`FLAG_WEAK_KEYS`] (set when the table is made, never changed); bit 1 [`FLAG_OBSOLETE`] and bit 2 [`FLAG_CLEARED`] (set once, when a rehash or `clear` replaces the table) |
//! | +56 | the bucket heads (bucket count Values: an int32 entry index, or -1 for none). In an obsolete table, head 0 holds the table that replaced it |
//! | then | the entries (capacity x width Values) |
//!
//! Size = 56 + 8 x (bucket count + capacity x width), read from the cell.
//!
//! ```text
//! a close table (V8 OrderedHashTable): entries in insertion order, hash chains by index
//!   set(k, v)   normalize k (-0 -> +0, one Value per number), hash, find in the chain of
//!               bucket hash & (buckets - 1); new: append at entry live + deleted, link it
//!               first in its chain; full: rehash into a new table first
//!   delete(k)   key := HOLE, value := undefined; the chain link stays (lookups pass it)
//!   rehash      a new table with the live entries in order; the old one gets FLAG_OBSOLETE
//!               and head 0 = the new table (a forward), so a live cursor follows it
//!   clear       a new empty table; the old one gets FLAG_OBSOLETE | FLAG_CLEARED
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

use crate::frame::{HOLE, UNDEFINED, int32_bits};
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

/// The entry width of a Map table (key, value, chain).
pub(crate) const MAP_WIDTH: usize = 3;
/// The entry width of a Set table (key, chain).
pub(crate) const SET_WIDTH: usize = 2;

/// The bucket count of a new table (its capacity is twice the bucket count).
const MIN_BUCKETS: usize = 2;
/// The most entries one table holds (V8's limit for a Map or Set: 2^24). Past it, an insert
/// fails (a RangeError in the caller).
pub(crate) const MAX_CAPACITY: usize = 1 << 24;

/// The size of an ORDERED_TABLE cell (read from the cell).
fn table_size(c: CellPtr) -> usize {
    let buckets = rd_i32(c, otf::BUCKETS) as usize;
    let capacity = rd_i32(c, otf::CAPACITY) as usize;
    let width = rd_i32(c, otf::WIDTH) as usize;
    otf::DATA + 8 * (buckets + capacity * width)
}

/// The trace function. A strong table (Map, Set) visits every Value slot. A weak table
/// (WeakMap, WeakSet) visits the counts, the flags and the bucket heads strongly (int32s, or
/// the forward of an obsolete table); each WeakSet key slot with `visit_weak` (cleared to
/// undefined at GC end if its cell dies); each WeakMap entry whose key is there as an
/// ephemeron (`visit_ephemeron`: the key is weak, and the value is traced only once the GC
/// has marked the key by some other path, so a value that reaches its own key does not keep
/// it alive); the value of an entry whose key is already gone (undefined: the key died in an
/// earlier GC; HOLE: deleted) with `visit_weak` (nothing may read it again, and a dangling
/// slot is never left behind); the chain slots hold int32s only.
fn trace_table(c: CellPtr, t: &mut Tracer<'_>) {
    let size = table_size(c);
    if rd_i32(c, otf::FLAGS) & FLAG_WEAK_KEYS == 0 {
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
/// (a power of 2), weak keys if `weak`: counts 0, every bucket head -1, every entry slot
/// undefined. GC point.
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
    init(
        c,
        otf::FLAGS,
        int32_bits(if weak { FLAG_WEAK_KEYS } else { 0 }),
    );
    for i in 0..buckets {
        init(c, otf::DATA + 8 * i, int32_bits(-1));
    }
    for i in 0..capacity * width {
        init(c, otf::DATA + 8 * (buckets + i), UNDEFINED);
    }
    c.to_value().to_bits()
}

/// A new empty table for a Map (`width` [`MAP_WIDTH`]) or a Set ([`SET_WIDTH`]). GC point.
pub(crate) fn new_empty(rt: &Runtime, width: usize, weak: bool) -> u64 {
    new_table(rt, 2 * MIN_BUCKETS, MIN_BUCKETS, width, weak)
}

/// True if the table `t` has weak keys (flag bit 0).
pub(crate) fn is_weak(t: u64) -> bool {
    debug_assert!(kind::cell_kind(t) == kind::ORDERED_TABLE.get());
    rd_i32(cell(t), otf::FLAGS) & FLAG_WEAK_KEYS != 0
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

/// The byte offset of the chain link of the entry at `e`.
#[inline]
fn chain(c: CellPtr, e: usize) -> usize {
    e + 8 * (field(c, otf::WIDTH) - 1)
}

/// The key of entry `i` (HOLE: deleted; undefined in a weak table: its key died).
pub(crate) fn key_at(t: u64, i: usize) -> u64 {
    let c = cell(t);
    rd(c, entry(c, i))
}

/// The value of entry `i` (a Map entry; for a Set entry, its key).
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
pub(crate) fn normalize(k: u64) -> u64 {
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
    match val(x).as_int32() {
        Some(i) if (0..SMALL_INTS as i32).contains(&i) => small_int_hash(i as usize, x),
        _ => string::sip13_word(x) as u32,
    }
}

/// The int32 keys `0..SMALL_INTS` keep their hash (INT-HASH): line numbers, ids and counters are
/// the common number keys of a Map or a Set, and the SipHash rounds were about a fifth of the time
/// of a lookup with such a key (a profile of the JetStream row Basic).
const SMALL_INTS: usize = 4096;

/// [`mix`] of the int32 key `i` below [`SMALL_INTS`] with the Value bits `x`: read from a table
/// of the process (the hash key is one per process too), filled at the first use of each `i`. The
/// answer is the SipHash value in every case: 0 marks an empty place, and a key whose hash is 0
/// is computed each time. A race stores the same word twice.
#[inline(always)]
fn small_int_hash(i: usize, x: u64) -> u32 {
    static HASHES: [AtomicU32; SMALL_INTS] = [const { AtomicU32::new(0) }; SMALL_INTS];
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

/// The identity hash that the object `o` keeps under [`hash_key`]. The field is one fact of the
/// ShapeId of `o`: `abi::ready` keeps it, so the common read is one load from that field. Not a
/// GC point.
#[inline(always)]
fn kept_hash(rt: &Runtime, o: u64) -> Option<u32> {
    let known = rt.shape_cache.traps().ready().hash_field(o);
    match known {
        Some(h) if val(h).is_int32() => Some(h as u32),
        _ => find_hash(rt, o),
    }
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
fn hash_of(rt: &Runtime, k: u64, create: bool) -> Option<u32> {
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

/// The hash of a key already in a table (its identity hash exists). Not a GC point.
fn stored_hash(rt: &Runtime, k: u64) -> u32 {
    hash_of(rt, k, false).expect("a stored key has a hash")
}

// ---- lookups -------------------------------------------------------------------------------

/// The entry of the normalized key `k` with hash `h` in the table cell `c`, if any. Not a GC
/// point.
///
/// | Key | Compare |
/// |---|---|
/// | a number, another immediate, an object, a symbol | the bits ([`same_key`] of these is `==`: a stored string or BigInt is another cell) |
/// | a string | the bits, else the text unless both are atoms ([`same_key`], with `k` classified once) |
/// | a BigInt | [`same_key`] (the value) |
#[inline]
fn find(c: CellPtr, k: u64, h: u32) -> Option<usize> {
    if is_string(k) {
        let atom = string::is_atom(k);
        find_by(c, h, |stored| {
            stored == k
                || (is_string(stored)
                    && !(atom && string::is_atom(stored))
                    && string::equals(stored, k))
        })
    } else if kind::is_bigint(k) {
        find_by(c, h, |stored| same_key(stored, k))
    } else {
        find_by(c, h, |stored| stored == k)
    }
}

/// The chain walk of [`find`]: the first entry of the bucket of `h` whose key `eq` takes. The
/// geometry of the table is read once.
#[inline(always)]
fn find_by(c: CellPtr, h: u32, eq: impl Fn(u64) -> bool) -> Option<usize> {
    let buckets = field(c, otf::BUCKETS);
    let stride = 8 * field(c, otf::WIDTH);
    let first = otf::DATA + 8 * buckets;
    let mut i = rd_i32(c, otf::DATA + 8 * (h as usize & (buckets - 1)));
    while i >= 0 {
        let e = first + i as usize * stride;
        debug_assert!(e == entry(c, i as usize) && e + stride - 8 == chain(c, e));
        if eq(rd(c, e)) {
            return Some(i as usize);
        }
        i = rd_i32(c, e + stride - 8);
    }
    None
}

/// The entry of the key `k` in the table `t`, if any. Not a GC point (a lookup makes no
/// identity hash). A weak table holds only objects and symbols: any other key is not there
/// (and undefined must not find an entry whose key the GC cleared).
pub(crate) fn lookup(rt: &Runtime, t: u64, k: u64) -> Option<usize> {
    debug_assert!(kind::cell_kind(t) == kind::ORDERED_TABLE.get());
    lookup_in(rt, cell(t), k)
}

/// [`lookup`] in the table cell `c`.
#[inline(always)]
fn lookup_in(rt: &Runtime, c: CellPtr, k: u64) -> Option<usize> {
    if rd_i32(c, otf::FLAGS) & FLAG_WEAK_KEYS != 0 && !is_object(k) && !is_symbol(k) {
        return None;
    }
    let k = normalize(k);
    let h = hash_of(rt, k, false)?;
    find(c, k, h)
}

// ---- the whole step of one method (COLL-LEAN) ----------------------------------------------
//
// `get`, `has`, `size`, `set`, `add` and `delete` read the collection object once: the class
// (RequireInternalSlot), the slots cell, the table and its flags. A receiver or a table that
// fails one of these tests gets no answer here: the caller (`abi/collections.rs`) then takes the
// steps with one check each, which throw the TypeError or panic (SAFE-COLL-FORGE).

/// The table of the collection object `o` of the ObjectClass id `class`; `None` if `o` is not
/// one, or its slot holds no live table. The tests of `object::slot_class`, `object::slot_get`
/// and [`table_of`], in one pass. Not a GC point.
#[inline(always)]
fn live_table(o: u64, class: u16) -> Option<CellPtr> {
    if object::slot_class(o) != Some(class) {
        return None;
    }
    let slots = rd(cell(o), object::slot_obj::SLOTS);
    if kind::cell_kind(slots) != kind::ELEMENTS.get()
        || rd_i32(cell(slots), object::elems::CAPACITY) as usize <= TABLE_SLOT
    {
        return None;
    }
    let t = rd(cell(slots), object::elems::DATA + 8 * TABLE_SLOT);
    if kind::cell_kind(t) != kind::ORDERED_TABLE.get()
        || rd_i32(cell(t), otf::FLAGS) & FLAG_OBSOLETE != 0
    {
        return None;
    }
    Some(cell(t))
}

/// What [`entry_of`] gives for a collection that it cannot read.
pub(crate) const NO_TABLE: (u64, isize) = (0, -1);

/// The entry of the key `k` in the collection object `o` of the ObjectClass id `class`: (the
/// table, the entry), with -1 for no entry; [`NO_TABLE`] if [`live_table`] has none. Not a GC
/// point.
pub(crate) fn entry_of(rt: &Runtime, o: u64, class: u16, k: u64) -> (u64, isize) {
    let Some(c) = live_table(o, class) else {
        return NO_TABLE;
    };
    let i = lookup_in(rt, c, k).map_or(-1, |i| i as isize);
    (c.to_value().to_bits(), i)
}

/// The live entry count of the collection object `o` of the ObjectClass id `class`; `None` if
/// [`live_table`] has none. Not a GC point.
#[inline]
pub(crate) fn size_of(o: u64, class: u16) -> Option<usize> {
    live_table(o, class).map(|c| field(c, otf::LIVE))
}

/// [`set`] on the collection object `o` of the ObjectClass id `class`; `None` (nothing done) if
/// [`live_table`] has none. GC point.
pub(crate) fn put(
    rt: &Runtime,
    o: u64,
    class: u16,
    k: u64,
    v: u64,
) -> Option<Result<(), TableFull>> {
    let c = live_table(o, class)?;
    Some(set_in(rt, o, c, k, v))
}

/// [`delete`] on the collection object `o` of the ObjectClass id `class`; `None` (nothing done)
/// if [`live_table`] has none. Not a GC point.
pub(crate) fn remove(rt: &Runtime, o: u64, class: u16, k: u64) -> Option<bool> {
    let c = live_table(o, class)?;
    Some(delete_in(rt, c, k))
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
    let t = new_table(rt, capacity, capacity / 2, width, is_weak(old));
    forward(rt, old, t, 0);
    object::slot_set(rt, o, TABLE_SLOT, t);
}

/// The capacity of a table that `n` inserts of distinct keys into an empty one leave (`n` at most
/// [`MAX_CAPACITY`]).
fn grown_capacity(n: usize) -> usize {
    n.next_power_of_two().max(2 * MIN_BUCKETS)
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
    set_in(rt, o, cell(table_of(o)), k, v)
}

/// [`set`] with the table cell `c` of `o`.
#[inline(always)]
fn set_in(rt: &Runtime, o: u64, mut c: CellPtr, k: u64, v: u64) -> Result<(), TableFull> {
    let k = normalize(k);
    // GC point: `o`, `c`, `k` and `v` live in Rust locals (CSS). No JS runs, so `c` stays the
    // table of `o`.
    let hash = hash_of(rt, k, true).expect("a new key gets a hash");
    if let Some(i) = find(c, k, hash) {
        if field(c, otf::WIDTH) == MAP_WIDTH {
            wr(&rt.heap, c, entry(c, i) + 8, v);
        }
        return Ok(());
    }
    if used(c) == field(c, otf::CAPACITY) {
        // GC point: `o`, `k` and `v` live in Rust locals.
        c = cell(rehash(rt, o)?);
    }
    append(rt, c, k, v, hash);
    Ok(())
}

/// Appends the entry (k, v) with hash `hash` at the next free index of `c` (not full) and
/// links it first in its chain. Not a GC point.
fn append(rt: &Runtime, c: CellPtr, k: u64, v: u64, hash: u32) {
    // The geometry and the counts of the table are read once.
    let (live, width) = (field(c, otf::LIVE), field(c, otf::WIDTH));
    let i = live + field(c, otf::DELETED);
    debug_assert!(i == used(c) && i < field(c, otf::CAPACITY));
    let buckets = field(c, otf::BUCKETS);
    let e = otf::DATA + 8 * (buckets + i * width);
    let b = otf::DATA + 8 * (hash as usize & (buckets - 1));
    debug_assert!(e == entry(c, i));
    wr(&rt.heap, c, e, k);
    if width == MAP_WIDTH {
        wr(&rt.heap, c, e + 8, v);
    }
    init(c, e + 8 * (width - 1), rd(c, b));
    set_field(c, b, i);
    set_field(c, otf::LIVE, live + 1);
}

/// Deletes the key `k` from the table of the collection object `o`: true if it was there. The entry keeps its place and its chain link;
/// its key becomes HOLE and its value undefined. Not a GC point.
pub(crate) fn delete(rt: &Runtime, o: u64, k: u64) -> bool {
    delete_in(rt, cell(table_of(o)), k)
}

/// [`delete`] from the table cell `c`.
#[inline(always)]
fn delete_in(rt: &Runtime, c: CellPtr, k: u64) -> bool {
    let Some(i) = lookup_in(rt, c, k) else {
        return false;
    };
    let e = entry(c, i);
    // E1: HOLE and undefined are not cells.
    init(c, e, HOLE);
    if field(c, otf::WIDTH) == MAP_WIDTH {
        init(c, e + 8, UNDEFINED);
    }
    set_field(c, otf::LIVE, field(c, otf::LIVE) - 1);
    set_field(c, otf::DELETED, field(c, otf::DELETED) + 1);
    true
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
    let live = (0..used(oc))
        .filter(|&i| survives(rd(oc, entry(oc, i)), weak))
        .count();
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
    while capacity > 2 * MIN_BUCKETS && capacity / 4 >= needed {
        capacity /= 2;
    }
    Ok(move_to(
        rt,
        o,
        capacity.clamp(2 * MIN_BUCKETS, MAX_CAPACITY),
    ))
}

/// Replaces the table of the collection object `o` by a new one of `capacity` entries (a power of
/// 2 that holds each live one), with the live entries in order; the old table forwards to the new
/// one, which is the result. GC point.
fn move_to(rt: &Runtime, o: u64, capacity: usize) -> u64 {
    let old = table_of(o);
    let oc = cell(old);
    let (weak, width) = (is_weak(old), field(oc, otf::WIDTH));
    // GC point: `o` and `old` live in Rust locals. A weak key that dies in it is cleared, and
    // the copy below skips it.
    let t = new_table(rt, capacity, capacity / 2, width, weak);
    let c = cell(t);
    for i in 0..used(oc) {
        let e = entry(oc, i);
        let k = rd(oc, e);
        if !survives(k, weak) {
            continue;
        }
        let v = if width == MAP_WIDTH {
            rd(oc, e + 8)
        } else {
            UNDEFINED
        };
        // A stored key has its hash: no GC point since `t` was made.
        append(rt, c, k, v, stored_hash(rt, k));
    }
    forward(rt, old, t, 0);
    object::slot_set(rt, o, TABLE_SLOT, t);
    t
}

/// True if the key `k` of a table entry is live: not deleted (HOLE), and in a weak table
/// not cleared by the GC (undefined; a weak key is never undefined otherwise).
fn survives(k: u64, weak: bool) -> bool {
    k != HOLE && !(weak && k == UNDEFINED)
}

/// Marks `old` obsolete (with `extra` flags) and makes bucket head 0 point to `new`.
fn forward(rt: &Runtime, old: u64, new: u64, extra: i32) {
    let c = cell(old);
    let flags = rd_i32(c, otf::FLAGS) | FLAG_OBSOLETE | extra;
    init(c, otf::FLAGS, int32_bits(flags));
    wr(&rt.heap, c, otf::DATA, new);
}

/// The keys (or the `values` of a Map) of the live entries of the table `t` from entry `from` on,
/// in order; `None` if another table replaced `t` (a cursor moves to that one first). For a reader
/// that inserts nothing and deletes nothing while it reads. Not a GC point.
pub(crate) fn live_words(
    t: u64,
    from: usize,
    values: bool,
) -> Option<impl Iterator<Item = u64> + Clone> {
    let c = cell(t);
    if rd_i32(c, otf::FLAGS) & FLAG_OBSOLETE != 0 {
        return None;
    }
    let (n, first, stride) = (used(c), entry(c, 0), 8 * field(c, otf::WIDTH));
    let word = if values && stride == 8 * MAP_WIDTH {
        8
    } else {
        0
    };
    Some((from.min(n)..n).filter_map(move |i| {
        let e = first + i * stride;
        (rd(c, e) != HOLE).then(|| rd(c, e + word))
    }))
}

// ---- cursors -------------------------------------------------------------------------------

/// Moves the cursor (`t`, `i`) to the next live entry and returns it, past it; `None` at the
/// end (the cursor then stays at the end, so an entry added later is still seen). At an
/// obsolete table the cursor first moves to the table that replaced it: to entry 0 after a
/// `clear`, else to the index of the first live entry at or after `i` (the count of live
/// entries before `i`: a rehash keeps their order). An `i` past the used entries counts as
/// their end: a Map or Set Iterator keeps `i` in a slot that safe code can write
/// (SAFE-COLL-FORGE). Not a GC point.
pub(crate) fn cursor_next(t: &mut u64, i: &mut usize) -> Option<usize> {
    loop {
        let c = cell(*t);
        let flags = rd_i32(c, otf::FLAGS);
        if flags & FLAG_OBSOLETE != 0 {
            *i = if flags & FLAG_CLEARED != 0 {
                0
            } else {
                let weak = flags & FLAG_WEAK_KEYS != 0;
                (0..(*i).min(used(c)))
                    .filter(|&j| survives(rd(c, entry(c, j)), weak))
                    .count()
            };
            *t = rd(c, otf::DATA);
            continue;
        }
        let n = used(c);
        while *i < n {
            let j = *i;
            *i += 1;
            if rd(c, entry(c, j)) != HOLE {
                return Some(j);
            }
        }
        return None;
    }
}
