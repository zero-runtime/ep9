//! Strings (H19): flat sequential strings, ropes (CONS), slices (SLICED) and forwarders
//! (THIN), the hash field, the string hash and the read API.
//!
//! | Kind | Id | Layout (byte offsets) | Size |
//! |---|---|---|---|
//! | SEQ_LATIN1 | 1 | +8 length (u32), +12 hash field (u32), +16 bytes | 16 + len |
//! | SEQ_UTF16 | 2 | +8 length (u32), +12 hash field (u32), +16 UTF-16 code units | 16 + 2 len |
//! | CONS | 3 | +8 length (u32), +12 hash field (u32), +16 first, +24 second (strings) | 32 |
//! | SLICED | 4 | +8 length (u32), +12 hash field (u32), +16 parent (a SEQ string), +24 offset (int32) | 32 |
//! | THIN | 5 | +8 length (u32), +12 hash field (u32), +16 actual (a SEQ atom), +24 int32 0 | 32 |
//!
//! - The words after word0 of SEQ cells are raw data, not Values. SEQ kinds trace nothing,
//!   and the size comes from the kind and the length (H9 "heap always parsable"). CONS,
//!   SLICED and THIN trace their two words at +16 and +24 (the +8 word is raw).
//! - word0 flag bit 0 ([`crate::kinds::FLAG_ATOM`]) marks an atom: the one interned cell of
//!   its text in this isolate (`atoms.rs`). Flag bit 1 ([`FLAG_TWO_BYTE`]) marks a CONS cell
//!   with a UTF-16 leaf (its flat form is SEQ_UTF16).
//! - Kinds 6-7 (external) are reserved and share this header, so the length is always the
//!   u32 at +8.
//!
//! Ropes (M4-P1 STR1; H19, V9-D13). `a + b` makes a CONS cell when the result has at least
//! [`MIN_CONS_LENGTH`] code units, and a substring of at least [`MIN_SLICE_LENGTH`] (13)
//! units is a SLICED cell over a SEQ parent ([`substring`]; its runtime caller is the part-2
//! ABI method `Cx::substring`, M5-P3 STR3). [`flatten`] of a CONS writes the flat
//! form once and turns the cell into (first = flat, second = ""), V8 style: a flattened CONS
//! reads as its first. A SLICED cell is flat for reading (its units are a range of the
//! parent's), so [`flatten`] returns it as is.
//!
//! Thin strings (M4-P2 STR2; H19-Q4). Atomizing a CONS or a SLICED cell turns it, in place,
//! into a THIN cell that forwards to the SEQ atom of its text ([`make_thin`], called by
//! `atoms.rs`): the next atomize of the same cell is one load, and the old leaves or the
//! parent can die. Only CONS and SLICED cells (32 B, the THIN size) change: a SEQ cell keeps
//! its kind, because its +16 holds the code units that a live [`JsStr`] may still read, and a
//! short SEQ cell has no room for the forward word. A THIN cell is flat for reading (it reads
//! as its atom), and [`flatten`] returns the atom.
//!
//! Hash field (u32 at +12; 0 = not computed yet), V8 Name style:
//!
//! ```text
//! bit 0      computed
//! bit 1      an array index below 2^24 ("0" .. "16777215"): bits 2-25 hold the index
//! bits 2-31  otherwise: 30 bits of the seeded hash of the code units
//! ```
//!
//! The hash is SipHash-1-3 over the UTF-16 code-unit values (little-endian), so the Latin-1
//! and UTF-16 forms of one text hash alike, and a rope hashes like its flat form. The key is
//! chosen once per process, at random, or from `EP9_HASH_SEED`. A hash never goes into
//! bytecode, units, snapshots or property order (W4-HASH, H12).
//!
//! Read API: [`flatten`] (a GC point: it may allocate the flat form), then [`view`], whose
//! borrow of the `Cx` ends at the next `&mut Cx` call. The helpers that take no `Cx`
//! ([`equals`], [`equals_text`], [`compare`], [`hash`], [`hash_field`], [`array_index`],
//! [`to_rust_string`], [`with_text`]) read ropes without a GC allocation (a walk over the
//! rope). [`str_view`] is the legacy flat-only read; no VM code outside tests calls it since
//! M4-P1 (W4-STRVIEW, V9-A2). VM code may still hold a `JsStr` across an allocation because
//! the heap never moves cells and the conservative scan keeps interior pointers (H19,
//! `crates/ep9_heap/src/trace.rs` find_cell); an in-place flatten replaces the CONS fields
//! but never frees the old leaves while a view of them is on the stack.

use std::sync::OnceLock;

use ep9_heap::{CellKind, CellPtr, CellSize, Heap};
use ep9_value::Value;

use crate::atoms::Atom;
use crate::frame::{UNDEFINED, int32_bits, int32_of};
use crate::interp::Cx;
use crate::isolate::Isolate;
use crate::kinds::{self as kind, FLAG_ATOM, cell_kind, is_cell_bits, is_string};
use crate::object::{cell, init, rd, wr};
use crate::runtime::Runtime;

pub(crate) mod strf {
    pub const LENGTH: usize = 8;
    pub const HASH: usize = 12;
    pub const DATA: usize = 16;
    /// CONS: the first part (a string).
    pub const FIRST: usize = 16;
    /// CONS: the second part (a string; "" once the cell is flattened).
    pub const SECOND: usize = 24;
    /// SLICED: the parent (a SEQ string).
    pub const PARENT: usize = 16;
    /// SLICED: the offset in the parent (int32).
    pub const OFFSET: usize = 24;
    /// THIN: the SEQ atom it forwards to.
    pub const ACTUAL: usize = 16;
    /// THIN: the word after `ACTUAL` (int32 0; the cell keeps the 32 B of the CONS or SLICED
    /// cell it was).
    pub const THIN_PAD: usize = 24;
    /// The size of a CONS, SLICED or THIN cell.
    pub const ROPE_SIZE: usize = 32;
}

/// word0 flag bit 1 of a CONS cell: some leaf is UTF-16, so the flat form is SEQ_UTF16.
pub(crate) const FLAG_TWO_BYTE: u16 = 0x0002;

/// `a + b` of at least this many code units is a CONS cell (H19; V8 `ConsString::kMinLength`).
pub(crate) const MIN_CONS_LENGTH: usize = 13;

/// A substring of at least this many code units is a SLICED cell (H19; V8
/// `SlicedString::kMinLength`). A tuning value, as [`MIN_CONS_LENGTH`] is: the H19 kind rule
/// binds the runtime `concat` and `substring` (facts about T0, not rules for other tiers).
pub(crate) const MIN_SLICE_LENGTH: usize = 13;

/// Largest string length in code units (V8: 2^29 - 24). Longer results throw RangeError
/// ("Invalid string length"); see [`concat()`].
pub(crate) const MAX_STRING_LENGTH: usize = (1 << 29) - 24;

// ---- hash field ------------------------------------------------------------------------------

/// The hash field holds a value.
const HASH_COMPUTED: u32 = 1;
/// The string is an array index below [`MAX_CACHED_INDEX`]; bits 2-25 hold it.
const HASH_IS_INDEX: u32 = 2;
const HASH_SHIFT: u32 = 2;
/// Array indices below this are cached in the hash field (24 bits).
pub(crate) const MAX_CACHED_INDEX: u32 = 1 << 24;
/// Mask of a table hash (30 bits).
pub(crate) const HASH_MASK: u32 = (1 << 30) - 1;

fn trace_none(_: CellPtr, _: &mut ep9_heap::Tracer<'_>) {}

/// CONS, SLICED and THIN: the two Value words at +16 and +24 (the +8 word is raw length and
/// hash).
fn trace_rope(c: CellPtr, t: &mut ep9_heap::Tracer<'_>) {
    // SAFETY: the heap calls trace functions with live cells of the registered kind; +16 and
    // +24 of a CONS or SLICED cell are Value slots (layout table).
    t.visit_slots(unsafe { c.slots(strf::FIRST, 2) });
}

/// The length of a live string cell.
#[inline(always)]
fn len_of(c: CellPtr) -> usize {
    // SAFETY: `c` is a live string cell (callers check the kind or hold a string Value); every
    // string kind has a u32 length at +8, inside its 16-byte minimum size.
    unsafe { c.field::<u32>(strf::LENGTH).read() as usize }
}

#[inline(always)]
fn hash_field_raw(c: CellPtr) -> u32 {
    // SAFETY: as in `len_of`; the hash field is the u32 at +12.
    unsafe { c.field::<u32>(strf::HASH).read() }
}

#[inline(always)]
fn set_hash_field_raw(c: CellPtr, field: u32) {
    // SAFETY: as in `len_of`. Strings are immutable except this cache word, which no view
    // covers (views start at +16), and an isolate runs on one thread.
    unsafe { c.field::<u32>(strf::HASH).write(field) }
}

fn latin1_size(c: CellPtr) -> usize {
    strf::DATA + len_of(c)
}

fn utf16_size(c: CellPtr) -> usize {
    strf::DATA + 2 * len_of(c)
}

/// Registers the string kinds.
pub(crate) fn register_kinds(heap: &Heap) {
    let kinds = [
        (
            kind::SEQ_LATIN1,
            "string-latin1",
            latin1_size as fn(CellPtr) -> usize,
        ),
        (kind::SEQ_UTF16, "string-utf16", utf16_size),
    ];
    for (id, name, size) in kinds {
        heap.register_kind(
            id,
            CellKind {
                name,
                size: CellSize::Dynamic(size),
                trace: trace_none,
            },
        )
        .expect("register a VM cell kind");
    }
    for (id, name) in [
        (kind::CONS, "string-cons"),
        (kind::SLICED, "string-sliced"),
        (kind::THIN, "string-thin"),
    ] {
        heap.register_kind(
            id,
            CellKind {
                name,
                size: CellSize::Fixed(strf::ROPE_SIZE),
                trace: trace_rope,
            },
        )
        .expect("register a VM cell kind");
    }
}

// ---- views ---------------------------------------------------------------------------------

/// The code units of a flat string (H19 `JsStr`): Latin-1 bytes or UTF-16 code units. The
/// two forms of one text are equal (`==`), and `<` is code-unit order (§7.2.13):
///
/// ```
/// use ep9_vm::JsStr;
/// assert_eq!(JsStr::Latin1(b"ab"), JsStr::Utf16(&[0x61, 0x62]));
/// assert!(JsStr::Latin1(b"ab") < JsStr::Utf16(&[0x61, 0x62, 0]));
/// assert!(JsStr::Latin1(b"\xff\xff") < JsStr::Utf16(&[0x100]));
/// ```
#[derive(Clone, Copy, Debug)]
pub enum JsStr<'a> {
    Latin1(&'a [u8]),
    Utf16(&'a [u16]),
}

impl<'a> JsStr<'a> {
    /// The length in UTF-16 code units.
    pub fn len(&self) -> usize {
        match self {
            JsStr::Latin1(b) => b.len(),
            JsStr::Utf16(u) => u.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Code unit `i` (`i < len()`).
    pub fn at(&self, i: usize) -> u16 {
        match self {
            JsStr::Latin1(b) => u16::from(b[i]),
            JsStr::Utf16(u) => u[i],
        }
    }

    /// The first `n` code units and the others (`n <= len()`).
    #[inline(always)]
    fn split_at(self, n: usize) -> (JsStr<'a>, JsStr<'a>) {
        match self {
            JsStr::Latin1(b) => {
                let (x, y) = b.split_at(n);
                (JsStr::Latin1(x), JsStr::Latin1(y))
            }
            JsStr::Utf16(u) => {
                let (x, y) = u.split_at(n);
                (JsStr::Utf16(x), JsStr::Utf16(y))
            }
        }
    }

    pub fn to_utf16(self) -> Vec<u16> {
        match self {
            JsStr::Latin1(b) => b.iter().map(|&c| u16::from(c)).collect(),
            JsStr::Utf16(u) => u.to_vec(),
        }
    }

    /// Rust text; a lone surrogate becomes U+FFFD.
    pub fn to_string_lossy(self) -> String {
        match self {
            JsStr::Latin1(b) => match core::str::from_utf8(b) {
                // (UTF-8 text of Latin-1 units is the same text only if it is ASCII)
                Ok(t) if t.is_ascii() => t.to_owned(),
                _ => b.iter().map(|&c| char::from(c)).collect(),
            },
            JsStr::Utf16(u) => String::from_utf16_lossy(u),
        }
    }

    /// CanonicalNumericIndexString restricted to array indices: "0", "1", ... "4294967294".
    pub fn array_index(&self) -> Option<u32> {
        let n = self.len();
        if n == 0 || n > 10 {
            return None;
        }
        let first = self.at(0);
        if first == u16::from(b'0') {
            return (n == 1).then_some(0);
        }
        let mut v: u64 = 0;
        for i in 0..n {
            let c = self.at(i);
            if !(u16::from(b'0')..=u16::from(b'9')).contains(&c) {
                return None;
            }
            v = v * 10 + u64::from(c - u16::from(b'0'));
        }
        (v < u64::from(u32::MAX)).then_some(v as u32)
    }

    /// The hash field of this text (computed bit set). See the module docs.
    fn hash_field(&self) -> u32 {
        if let Some(i) = self.array_index()
            && i < MAX_CACHED_INDEX
        {
            return HASH_COMPUTED | HASH_IS_INDEX | (i << HASH_SHIFT);
        }
        let h = match self {
            JsStr::Latin1(b) => sip13_units(b),
            JsStr::Utf16(u) => sip13_units(u),
        };
        HASH_COMPUTED | ((h as u32 & HASH_MASK) << HASH_SHIFT)
    }
}

/// Equal code units (either encoding).
impl PartialEq<JsStr<'_>> for JsStr<'_> {
    fn eq(&self, other: &JsStr<'_>) -> bool {
        match (self, other) {
            (JsStr::Latin1(a), JsStr::Latin1(b)) => eq_latin1(a, b),
            (JsStr::Utf16(a), JsStr::Utf16(b)) => a == b,
            _ => self.len() == other.len() && (0..self.len()).all(|i| self.at(i) == other.at(i)),
        }
    }
}

impl Eq for JsStr<'_> {}

/// Code-unit order (IsLessThan on strings, §7.2.13).
impl Ord for JsStr<'_> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        match (self, other) {
            (JsStr::Latin1(a), JsStr::Latin1(b)) => cmp_latin1(a, b),
            (JsStr::Utf16(a), JsStr::Utf16(b)) => a.cmp(b),
            // A Latin-1 byte is the code unit of the same value.
            (JsStr::Latin1(a), JsStr::Utf16(b)) => {
                a.iter().map(|&x| u16::from(x)).cmp(b.iter().copied())
            }
            (JsStr::Utf16(a), JsStr::Latin1(b)) => {
                a.iter().copied().cmp(b.iter().map(|&x| u16::from(x)))
            }
        }
    }
}

impl PartialOrd for JsStr<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// The code units of a live flat string cell (SEQ, SLICED or a flattened CONS), for any
/// lifetime the caller picks. The caller keeps the cell live while it uses the view (cells
/// never move; strings never change). Legacy API: VM code uses [`flatten`] and [`view`], or a
/// rope-safe helper (W4-STRVIEW, V9-A2); panics on a CONS that is not flattened.
#[cfg_attr(not(test), allow(dead_code))] // callers: tests only
pub(crate) fn str_view<'a>(b: u64) -> JsStr<'a> {
    units(b)
}

/// The code units of a SEQ cell.
#[inline(always)]
fn seq_units<'a>(c: CellPtr, utf16: bool) -> JsStr<'a> {
    let len = len_of(c);
    // SAFETY: a live SEQ string cell holds `len` code units of its kind's encoding from +16
    // (layout table), and its size covers them (`latin1_size`, `utf16_size`). +16 is
    // 8-aligned, so the u16 slice is aligned.
    unsafe {
        if utf16 {
            JsStr::Utf16(core::slice::from_raw_parts(c.field::<u16>(strf::DATA), len))
        } else {
            JsStr::Latin1(core::slice::from_raw_parts(c.field::<u8>(strf::DATA), len))
        }
    }
}

/// The code units of a flat string `b` (SEQ, SLICED, THIN or a flattened CONS); `None` for a
/// CONS that is not flattened. Not a GC point.
#[inline]
fn flat_units<'a>(b: u64) -> Option<JsStr<'a>> {
    debug_assert!(is_string(b));
    let c = cell(b);
    // SAFETY: a string Value held by the VM is a live cell (crate invariant, object.rs).
    match unsafe { c.header().kind() } {
        1 => Some(seq_units(c, false)),
        2 => Some(seq_units(c, true)),
        _ => non_seq_units(b),
    }
}

/// Is `b` a flat string (SEQ, SLICED, THIN or a flattened CONS), whose code units can be read
/// without a flatten? The test of the `FlatStr` downcast (`abi/local.rs`). Not a GC point.
pub(crate) fn is_flat(b: u64) -> bool {
    is_string(b) && flat_units(b).is_some()
}

#[inline(never)]
fn non_seq_units<'a>(b: u64) -> Option<JsStr<'a>> {
    let c = cell(b);
    match cell_kind(b) {
        3 => {
            let second = rd(c, strf::SECOND);
            (len_of(cell(second)) == 0).then(|| units(rd(c, strf::FIRST)))
        }
        4 => {
            let (parent, off) = (rd(c, strf::PARENT), int32_of(rd(c, strf::OFFSET)) as usize);
            let len = len_of(c);
            Some(match units(parent) {
                JsStr::Latin1(x) => JsStr::Latin1(&x[off..off + len]),
                JsStr::Utf16(x) => JsStr::Utf16(&x[off..off + len]),
            })
        }
        5 => Some(units(thin_actual(b))),
        k => panic!("string kind {k} has no reader yet"),
    }
}

/// The SEQ_LATIN1 cell that holds the bytes of the flat string `b` (the result of [`flatten`]), and
/// these bytes: all of the cell, or those of a slice. `None` for a two-byte text. The bytes are there
/// as long as the cell lives, so the caller holds the cell, not `b`. Not a GC point.
pub(crate) fn one_byte_cell<'a>(b: u64) -> Option<(u64, &'a [u8])> {
    let seq = match cell_kind(b) {
        4 => rd(cell(b), strf::PARENT),
        _ => b,
    };
    match units(b) {
        JsStr::Latin1(bytes) if cell_kind(seq) == kind::SEQ_LATIN1.get() => Some((seq, bytes)),
        _ => None,
    }
}

/// The SEQ atom that the THIN cell `b` forwards to.
#[inline]
fn thin_actual(b: u64) -> u64 {
    debug_assert_eq!(cell_kind(b), kind::THIN.get());
    rd(cell(b), strf::ACTUAL)
}

/// The code units of a flat string cell (this file's own reads: hashing, compares, [`view`]).
/// Panics on a CONS that is not flattened: callers check [`flat_units`] first or flatten.
fn units<'a>(b: u64) -> JsStr<'a> {
    match flat_units(b) {
        Some(v) => v,
        None => panic!("a flat read of a rope that is not flattened (flatten it first)"),
    }
}

/// The length of the string `b` in code units.
pub(crate) fn str_len(b: u64) -> usize {
    len_of(cell(b))
}

/// Does the flat form of `b` need UTF-16 storage? Not a GC point.
#[inline(always)]
pub(crate) fn is_two_byte(b: u64) -> bool {
    match cell_kind(b) {
        1 => false,
        2 => true,
        // SAFETY: `b` is a live CONS cell.
        3 => (unsafe { cell(b).header().flags() } & FLAG_TWO_BYTE) != 0,
        _ => is_two_byte_other(b),
    }
}

/// [`is_two_byte`] of a SLICED or THIN string: that of the SEQ string it reads.
#[inline(never)]
fn is_two_byte_other(b: u64) -> bool {
    match cell_kind(b) {
        // (the word at +16 of both; it is a SEQ string)
        4 | 5 => cell_kind(rd(cell(b), strf::PARENT)) == kind::SEQ_UTF16.get(),
        k => panic!("string kind {k} has no reader yet"),
    }
}

/// The parts of a CONS cell that is not flattened.
fn cons_parts(b: u64) -> (u64, u64) {
    debug_assert_eq!(cell_kind(b), kind::CONS.get());
    let c = cell(b);
    (rd(c, strf::FIRST), rd(c, strf::SECOND))
}

/// The leaves of the string `b` in order (each a flat view), by a walk over the rope that
/// allocates nothing on the JS heap (the parts still to visit are on a Rust `Vec`, empty for
/// a flat string).
struct Leaves<'a> {
    next: Option<u64>,
    /// Right parts still to visit (cells, so no raw Value list lives here; not a GC point).
    stack: Vec<CellPtr>,
    _view: core::marker::PhantomData<JsStr<'a>>,
}

impl<'a> Leaves<'a> {
    fn new(b: u64) -> Leaves<'a> {
        Leaves {
            next: Some(b),
            stack: Vec::new(),
            _view: core::marker::PhantomData,
        }
    }
}

impl<'a> Iterator for Leaves<'a> {
    type Item = JsStr<'a>;

    fn next(&mut self) -> Option<JsStr<'a>> {
        let mut b = match self.next.take() {
            Some(b) => b,
            None => self.stack.pop()?.to_value().to_bits(),
        };
        loop {
            if let Some(v) = flat_units(b) {
                return Some(v);
            }
            // Visit `first`, then `second`, then the parts pending before.
            let (first, second) = cons_parts(b);
            if let Some(n) = self.next.replace(second) {
                self.stack.push(cell(n));
            }
            b = first;
        }
    }
}

/// The code units of the string `b` in order (any kind; not a GC point).
struct Units<'a> {
    leaves: Leaves<'a>,
    cur: JsStr<'a>,
    i: usize,
}

impl<'a> Units<'a> {
    fn new(b: u64) -> Units<'a> {
        Units {
            leaves: Leaves::new(b),
            cur: JsStr::Latin1(&[]),
            i: 0,
        }
    }
}

impl Iterator for Units<'_> {
    type Item = u16;

    #[inline]
    fn next(&mut self) -> Option<u16> {
        while self.i >= self.cur.len() {
            self.cur = self.leaves.next()?;
            self.i = 0;
        }
        let u = self.cur.at(self.i);
        self.i += 1;
        Some(u)
    }
}

/// Code unit `i` of the string `b` (any kind; `i < str_len(b)`), by a walk down the rope:
/// O(depth), no GC point. For readers that hold no `&mut Cx`, such as a check of the first
/// unit of a name that may be an atom of rope kind (`interp/slow/lookup.rs`
/// `is_private_name`; a fixer item of M4-P1).
pub(crate) fn unit_at(b: u64, i: usize) -> u16 {
    debug_assert!(i < str_len(b));
    let (mut b, mut i) = (b, i);
    loop {
        if let Some(v) = flat_units(b) {
            return v.at(i);
        }
        let (first, second) = cons_parts(b);
        let lf = str_len(first);
        if i < lf {
            b = first;
        } else {
            (b, i) = (second, i - lf);
        }
    }
}

/// A destination of [`write_flat`]: Latin-1 bytes or UTF-16 code units.
trait FlatUnit: Copy {
    fn copy_from(dst: &mut [Self], src: JsStr<'_>);
}

impl FlatUnit for u8 {
    fn copy_from(dst: &mut [u8], src: JsStr<'_>) {
        match src {
            JsStr::Latin1(x) => copy_bytes(dst, x),
            // A one-byte rope has only Latin-1 leaves (FLAG_TWO_BYTE); a SEQ_UTF16 leaf whose
            // units all fit (tests make one) narrows exactly.
            JsStr::Utf16(x) => {
                for (d, &u) in dst.iter_mut().zip(x) {
                    debug_assert!(u <= 0xFF);
                    *d = u as u8;
                }
            }
        }
    }
}

impl FlatUnit for u16 {
    fn copy_from(dst: &mut [u16], src: JsStr<'_>) {
        match src {
            JsStr::Latin1(x) => {
                for (d, &u) in dst.iter_mut().zip(x) {
                    *d = u16::from(u);
                }
            }
            JsStr::Utf16(x) => ep9_platform::copy::copy_units(dst, x),
        }
    }
}

/// Writes the code units of the string `b` (any kind) to `dst` (`dst.len() == str_len(b)`).
/// Not a GC point. A part that is flat is written at once; the walk goes on into the other
/// part, so the work stack grows only where both parts of a CONS are ropes.
fn write_flat<T: FlatUnit>(b: u64, dst: &mut [T]) {
    debug_assert_eq!(dst.len(), str_len(b));
    let mut work: Vec<(CellPtr, usize)> = Vec::new();
    let (mut s, mut at) = (b, 0usize);
    loop {
        // (one look at the kind of `s`: a text made by `s += c` has one CONS per step, whose
        // second part is a leaf)
        let Some((first, second)) = rope_parts(s) else {
            let v = units(s);
            T::copy_from(&mut dst[at..at + v.len()], v);
            let Some((c, i)) = work.pop() else {
                return;
            };
            (s, at) = (c.to_value().to_bits(), i);
            continue;
        };
        let mid = at + str_len(first);
        if let Some(y) = flat_units(second) {
            T::copy_from(&mut dst[mid..mid + y.len()], y);
            s = first;
        } else if let Some(x) = flat_units(first) {
            T::copy_from(&mut dst[at..mid], x);
            (s, at) = (second, mid);
        } else {
            work.push((cell(second), mid));
            s = first;
        }
    }
}

/// Writes the text of the Latin-1 string `b` (any kind) to `dst` (`dst.len() == str_len(b)`): a rope
/// goes there from its leaves, with no copy between. Not a GC point.
#[inline(always)]
pub(crate) fn write_latin1(b: u64, dst: &mut [u8]) {
    debug_assert!(!is_two_byte(b));
    match flat_units(b) {
        Some(JsStr::Latin1(x)) => copy_bytes(dst, x),
        _ => write_flat(b, dst),
    }
}

/// The two parts of `b` if it is a rope (a CONS that is not flattened).
#[inline(always)]
fn rope_parts(b: u64) -> Option<(u64, u64)> {
    if cell_kind(b) != kind::CONS.get() {
        return None;
    }
    let (first, second) = cons_parts(b);
    (str_len(second) != 0).then_some((first, second))
}

/// The text of the string `b` (any kind) as a view for `f`: the cell's own units when it is
/// flat, else a Rust copy (Latin-1 when every leaf is). Not a GC point.
pub(crate) fn with_text<R>(b: u64, f: impl FnOnce(JsStr<'_>) -> R) -> R {
    if let Some(v) = flat_units(b) {
        return f(v);
    }
    if is_two_byte(b) {
        let mut buf = vec![0u16; str_len(b)];
        write_flat(b, &mut buf);
        f(JsStr::Utf16(&buf))
    } else {
        let mut buf = vec![0u8; str_len(b)];
        write_flat(b, &mut buf);
        f(JsStr::Latin1(&buf))
    }
}

/// The flat form of the string `s` (H19, V9-D13): `s` itself when it is SEQ or SLICED; the
/// atom of a THIN cell; for a CONS the flat SEQ cell, which also becomes the CONS's first
/// part (second = ""), so the next flatten of the same CONS allocates nothing. GC point (the
/// flat cell; never for a SEQ, SLICED or THIN string). The caller
/// holds every Value it needs after the call in a root (a Rust local: conservative scan).
pub(crate) fn flatten(cx: &mut Cx, s: u64) -> u64 {
    flatten_rt(cx.rt(), s)
}

/// [`flatten`] for callers that hold the runtime (GC point).
pub(crate) fn flatten_rt(rt: &Runtime, s: u64) -> u64 {
    debug_assert!(is_string(s));
    match cell_kind(s) {
        1 | 2 | 4 => s,
        3 => flatten_cons(rt, s),
        5 => thin_actual(s),
        k => panic!("string kind {k} has no reader yet"),
    }
}

#[inline(never)]
fn flatten_cons(rt: &Runtime, s: u64) -> u64 {
    let c = cell(s);
    if str_len(rd(c, strf::SECOND)) == 0 {
        return rd(c, strf::FIRST);
    }
    let len = len_of(c);
    let two = is_two_byte(s);
    // GC point: `s` is in a Rust local (conservative scan), and it holds its parts.
    let f = alloc_string(rt, len, two);
    // SAFETY: the new cell has room for `len` units of its encoding at +16 (alloc_string);
    // no other reference to its data exists yet, and the parts are other cells.
    unsafe {
        if two {
            write_flat(
                s,
                core::slice::from_raw_parts_mut(f.field::<u16>(strf::DATA), len),
            );
        } else {
            write_flat(
                s,
                core::slice::from_raw_parts_mut(f.field::<u8>(strf::DATA), len),
            );
        }
    }
    // Same text, same hash field.
    set_hash_field_raw(f, hash_field_raw(c));
    let fb = f.to_value().to_bits();
    // Barriered stores: the CONS may be older than the last GC point.
    wr(&rt.heap, c, strf::FIRST, fb);
    wr(&rt.heap, c, strf::SECOND, rt.atom(Atom::Empty));
    fb
}

/// The code units of the flat string `s` (the result of [`flatten`], or any SEQ or SLICED
/// string). The view borrows `cx`, so it ends before the next `&mut Cx` call (a GC point);
/// [`Isolate::string_view`] shows the rule with a compile_fail test. Panics on a CONS that is
/// not flattened (debug and release: a read of its +16 would not be code units).
pub(crate) fn view<'c>(_cx: &'c Cx, s: u64) -> JsStr<'c> {
    units(s)
}

impl Isolate {
    /// The code units of `v` if it is a live string cell of this isolate's heap, without a
    /// copy (a rope is flattened first, H19: that allocation is the call's only GC point, and
    /// the flat form is kept); `None` for any other `v`. A raw `Value` is not a root, so the method checks `v`
    /// before it reads it (H20-Q4, Codex W4-1): a `Value` of a freed cell, of another heap
    /// or of an isolate that was dropped, or bits that do not start a cell, give `None`. If a
    /// freed cell's memory now holds a new live string, the view shows that string: the text
    /// is wrong, but the read is in bounds. The default build gives safe code no raw `Value`
    /// of a cell of this heap (no `Isolate::heap`, and `Value::from_cell_ptr` and
    /// `Value::from_bits_unchecked` are `unsafe`); the spike-native API does.
    ///
    /// The view does not root the string, so it borrows the isolate exclusively: no isolate
    /// call can run while it lives. That covers the `&mut self` calls that run JS or collect
    /// ([`Isolate::collect_garbage`]) and the `&self` ones (in the spike-native build,
    /// `Isolate::heap` gives `Heap::collect` and `Heap::alloc`). V8's `String::ValueView`
    /// has the same rule. Copy the text out first:
    ///
    /// ```
    /// use ep9_vm::{Isolate, IsolateConfig, Value};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let v = Value::UNDEFINED; // a raw string Value, for example from the spike-native API
    /// let text = iso.string_view(v).map(|s| s.to_string_lossy());
    /// iso.collect_garbage();
    /// assert_eq!(text, None);
    /// ```
    ///
    /// A cell of another heap is not read (the embedder can make an `ep9_heap::Heap` of its
    /// own):
    ///
    /// ```
    /// use ep9_heap::{CellKind, CellPtr, CellSize, Heap, HeapConfig, KindId, Tracer};
    /// use ep9_vm::{Isolate, IsolateConfig};
    /// fn size(_: CellPtr) -> usize {
    ///     32
    /// }
    /// fn trace(_: CellPtr, _: &mut Tracer<'_>) {}
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let other = Heap::new(HeapConfig::default()).unwrap();
    /// // Kind 1 is the VM's SEQ_LATIN1 string kind; this cell has no string layout.
    /// let k = KindId::new(1).unwrap();
    /// other
    ///     .register_kind(k, CellKind { name: "fake", size: CellSize::Dynamic(size), trace })
    ///     .unwrap();
    /// let v = other.alloc(k, 32).unwrap().to_value();
    /// assert!(iso.string_view(v).is_none());
    /// drop(other);
    /// assert!(iso.string_view(v).is_none());
    /// ```
    ///
    /// Keeping the view across a GC point does not compile: across a `&mut self` call
    /// (`E0499`),
    ///
    /// ```compile_fail,E0499
    /// use ep9_vm::{Isolate, IsolateConfig, Value};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let v = Value::UNDEFINED;
    /// let view = iso.string_view(v);
    /// iso.collect_garbage();
    /// assert!(view.is_none());
    /// ```
    ///
    /// and across a `&self` call, also with the views stored on the Rust heap where the
    /// conservative scan does not see them (`E0502`):
    ///
    /// ```compile_fail,E0502
    /// use ep9_vm::{Isolate, IsolateConfig, Value};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let v = Value::UNDEFINED;
    /// let mut views = Vec::new();
    /// views.extend(iso.string_view(v));
    /// let _ = iso.gc_stats();
    /// assert!(views.is_empty());
    /// ```
    pub fn string_view(&mut self, v: Value) -> Option<JsStr<'_>> {
        let b = v.to_bits();
        // `Heap::is_cell` finishes the lazy sweep, then accepts only the start of a live cell
        // in this heap's cage, so `is_string` reads the word0 of a live cell (H20-Q4).
        let live = is_cell_bits(b) && self.rt.heap.is_cell(b as usize);
        if !(live && is_string(b)) {
            return None;
        }
        // GC point for a rope only: `b` is in this frame (conservative scan).
        let f = flatten_rt(&self.rt, b);
        Some(view(&self.cx, f))
    }
}

/// The string of `s[i]` (`i < str_len(s)`): the single-character atom for a Latin-1 code unit
/// (one table per isolate, filled lazily), a new string otherwise. GC point (a rope is
/// flattened first, so a loop over `s[i]` reads it in O(1) per unit).
pub(crate) fn char_at(rt: &Runtime, s: u64, i: usize) -> u64 {
    // A one-byte unit of a SEQ string whose atom is there: no call.
    if let SeqRead::Unit(u) = seq_read(s, i as u32)
        && let Ok(c) = u8::try_from(u)
    {
        return single_char(rt, c);
    }
    let s = flatten_rt(rt, s);
    let u = units(s).at(i);
    match u8::try_from(u) {
        Ok(c) => single_char(rt, c),
        Err(_) => new_string_utf16(rt, &[u]),
    }
}

/// The atom of the one-character Latin-1 string `c`. GC point on the first use of `c`.
#[inline]
pub(crate) fn single_char(rt: &Runtime, c: u8) -> u64 {
    let a = rt.single_char(c);
    if a != UNDEFINED {
        return a;
    }
    new_single_char(rt, c)
}

#[cold]
#[inline(never)]
fn new_single_char(rt: &Runtime, c: u8) -> u64 {
    let a = crate::atoms::intern_latin1(rt, &[c]);
    rt.set_single_char(c, a);
    a
}

// ---- allocation ------------------------------------------------------------------------------

/// A new string cell of `len` code units (data not written yet). GC point. The caller checks
/// `len <= MAX_STRING_LENGTH` for lengths that JS code controls ([`concat()`] does).
fn alloc_string(rt: &Runtime, len: usize, utf16: bool) -> CellPtr {
    assert!(
        len <= MAX_STRING_LENGTH,
        "string of {len} code units is over the limit"
    );
    let (k, size) = if utf16 {
        (kind::SEQ_UTF16, strf::DATA + 2 * len)
    } else {
        (kind::SEQ_LATIN1, strf::DATA + len)
    };
    let c = rt.alloc(k, size);
    // SAFETY: the new cell has at least 16 bytes; +8 and +12 are its length and hash field.
    unsafe {
        c.field::<u32>(strf::LENGTH).write(len as u32);
        c.field::<u32>(strf::HASH).write(0);
    }
    c
}

pub(crate) fn new_string_latin1(rt: &Runtime, bytes: &[u8]) -> u64 {
    let c = alloc_string(rt, bytes.len(), false);
    // SAFETY: the new cell has room for `len` bytes at +16 (alloc_string).
    unsafe { copy_text(bytes, c.field::<u8>(strf::DATA)) };
    c.to_value().to_bits()
}

/// Copies `bytes` to `to`. A short text takes two copies of a fixed size that can overlap, and no call.
///
/// # Safety
/// `to` has room for the bytes, in a cell that is not the one of `bytes`.
#[inline(always)]
unsafe fn copy_text(bytes: &[u8], to: *mut u8) {
    let (n, from) = (bytes.len(), bytes.as_ptr());
    // SAFETY: each copy is inside the `n` bytes of both ranges.
    unsafe {
        let ends = |k: usize| {
            core::ptr::copy_nonoverlapping(from, to, k);
            core::ptr::copy_nonoverlapping(from.add(n - k), to.add(n - k), k);
        };
        match n {
            0 => {}
            1 => *to = *from,
            2..4 => ends(2),
            4..8 => ends(4),
            8..=16 => ends(8),
            _ => ep9_platform::copy::copy_bytes(core::slice::from_raw_parts_mut(to, n), bytes),
        }
    }
}

/// A string from UTF-16 code units. Latin-1 storage when every unit fits.
pub(crate) fn new_string_utf16(rt: &Runtime, units: &[u16]) -> u64 {
    if units.iter().all(|&u| u <= 0xFF) {
        // PREALLOC K11: each unit narrowed straight into the cell (no temporary Vec).
        return new_latin1_from_units(rt, units);
    }
    new_seq_utf16(rt, units)
}

/// A SEQ_UTF16 string of `units` (the caller checked that one unit is above 0xFF, or a
/// test wants the cross-encoding case).
pub(crate) fn new_seq_utf16(rt: &Runtime, units: &[u16]) -> u64 {
    let c = alloc_string(rt, units.len(), true);
    // SAFETY: the new cell has room for `len` u16 at +16 (8-aligned), and no other reference to it
    // exists yet.
    let text = unsafe { core::slice::from_raw_parts_mut(c.field::<u16>(strf::DATA), units.len()) };
    ep9_platform::copy::copy_units(text, units);
    c.to_value().to_bits()
}

pub(crate) fn new_string(rt: &Runtime, s: &str) -> u64 {
    if s.is_ascii() {
        return new_string_latin1(rt, s.as_bytes());
    }
    let units: Vec<u16> = s.encode_utf16().collect();
    new_string_utf16(rt, &units)
}

/// `a + b` for two strings. `None` if the result is longer than [`MAX_STRING_LENGTH`]; the
/// caller throws RangeError "Invalid string length". GC point. A result of at least
/// [`MIN_CONS_LENGTH`] code units is a CONS cell (O(1); H19), a shorter one a flat copy.
pub(crate) fn concat(rt: &Runtime, a: u64, b: u64) -> Option<u64> {
    let (la, lb) = (str_len(a), str_len(b));
    if lb == 0 {
        return Some(a);
    }
    if la == 0 {
        return Some(b);
    }
    // (two u32 lengths: no overflow)
    let len = la + lb;
    if len > MAX_STRING_LENGTH {
        return None;
    }
    if len >= MIN_CONS_LENGTH {
        return Some(new_cons(rt, a, b, len));
    }
    // Both parts are shorter than MIN_CONS_LENGTH, so they are SEQ strings (or, from a test, some
    // other flat kind).
    const { assert!(MIN_CONS_LENGTH <= 16) };
    if cell_kind(a) != 1 || cell_kind(b) != 1 {
        return Some(short_concat(rt, a, b, la, len));
    }
    // GC point: `a` and `b` are in this frame (their units are read after it).
    let c = rt.alloc(kind::SEQ_LATIN1, strf::DATA + len);
    // SAFETY: the new cell has +8 and +12 (its length and hash field) and room for `len` bytes
    // from +16; `a` and `b` are other cells, live SEQ_LATIN1 strings of `la` and `lb` bytes, and
    // la + lb = len < MIN_CONS_LENGTH <= 16.
    unsafe {
        c.field::<u32>(strf::LENGTH).write(len as u32);
        c.field::<u32>(strf::HASH).write(0);
        core::hint::assert_unchecked(la < 16 && lb < 16);
        let d = c.field::<u8>(strf::DATA);
        json_quote::copy_small(cell(a).field::<u8>(strf::DATA), d, la);
        json_quote::copy_small(cell(b).field::<u8>(strf::DATA), d.add(la), lb);
    }
    Some(c.to_value().to_bits())
}

/// [`concat()`] of a result below [`MIN_CONS_LENGTH`] with a part that is no SEQ_LATIN1 string: a
/// new flat string. GC point.
#[inline(never)]
fn short_concat(rt: &Runtime, a: u64, b: u64, la: usize, len: usize) -> u64 {
    let two = is_two_byte(a) || is_two_byte(b);
    let c = alloc_string(rt, len, two);
    // SAFETY: the new cell has room for `len` units of its encoding at +16 (alloc_string);
    // the sources are live strings (the caller holds them) and other cells.
    unsafe {
        if two {
            let d = core::slice::from_raw_parts_mut(c.field::<u16>(strf::DATA), len);
            write_flat(a, &mut d[..la]);
            write_flat(b, &mut d[la..]);
        } else {
            let d = core::slice::from_raw_parts_mut(c.field::<u8>(strf::DATA), len);
            write_flat(a, &mut d[..la]);
            write_flat(b, &mut d[la..]);
        }
    }
    c.to_value().to_bits()
}

/// A new CONS cell `first + second` of `len` code units (both parts non-empty). GC point.
#[inline(always)]
fn new_cons(rt: &Runtime, first: u64, second: u64, len: usize) -> u64 {
    debug_assert!(len == str_len(first) + str_len(second) && len <= MAX_STRING_LENGTH);
    let two = is_two_byte(first) || is_two_byte(second);
    // GC point: `first` and `second` are in this frame (conservative scan).
    let c = rt.alloc(kind::CONS, strf::ROPE_SIZE);
    // SAFETY: the new cell is 32 bytes; +8 and +12 are its length and hash field.
    unsafe {
        c.field::<u32>(strf::LENGTH).write(len as u32);
        c.field::<u32>(strf::HASH).write(0);
        if two {
            let h = c.header();
            h.set_flags(h.flags() | FLAG_TWO_BYTE);
        }
    }
    // E2: initializing stores, no GC point since the allocation.
    init(c, strf::FIRST, first);
    init(c, strf::SECOND, second);
    c.to_value().to_bits()
}

/// The substring `s[from..to]` (`from <= to <= str_len(s)`), for the String.prototype methods
/// through `Cx::substring` (M5-P3 STR3). GC point. A result of at least [`MIN_SLICE_LENGTH`]
/// code units is a SLICED cell over the flat parent (O(1) after the flatten; H19), a shorter
/// one a copy (except a 1-unit Latin-1 slice, which reuses the isolate's single-char atom table
/// via [`single_char`], RX-SLICE). Two cases allocate nothing: the full span gives `s` itself
/// (checked first, so an empty parent gives itself; a SEQ cell with no units can exist), and an
/// empty span of a non-empty `s` gives the empty atom. A slice of a SLICED string points at the
/// SEQ parent, never at another slice. A slice keeps its whole parent alive while it lives (as
/// in V8), and a GC frees both after its last use. Panics on a range that is not inside `s` (a
/// caller bug: the slice would read past its parent).
pub(crate) fn substring(rt: &Runtime, s: u64, from: usize, to: usize) -> u64 {
    let n = str_len(s);
    assert!(from <= to && to <= n, "substring {from}..{to} of {n} units");
    let len = to - from;
    if len == n {
        return s;
    }
    if len == 0 {
        return rt.atom(Atom::Empty);
    }
    // GC point for a rope: `s` is in this frame.
    let f = flatten_rt(rt, s);
    if len < MIN_SLICE_LENGTH {
        // Short slices copy, and 1-unit Latin-1 slices reuse the single-char atom table
        // (RX-SLICE) without allocating a new string cell (`short_substring` lives at the
        // end of this file so the ADR-cited lines below do not move).
        return short_substring(rt, f, from, to);
    }
    let (parent, off) = if cell_kind(f) == kind::SLICED.get() {
        let c = cell(f);
        (
            rd(c, strf::PARENT),
            int32_of(rd(c, strf::OFFSET)) as usize + from,
        )
    } else {
        (f, from)
    };
    // GC point: `parent` is in this frame.
    let c = rt.alloc(kind::SLICED, strf::ROPE_SIZE);
    // SAFETY: the new cell is 32 bytes; +8 and +12 are its length and hash field.
    unsafe {
        c.field::<u32>(strf::LENGTH).write(len as u32);
        c.field::<u32>(strf::HASH).write(0);
    }
    // E2: initializing stores. The offset is below 2^29, so it fits an int32.
    init(c, strf::PARENT, parent);
    init(c, strf::OFFSET, int32_bits(off as i32));
    c.to_value().to_bits()
}

/// The most units of a result that [`concat_all`] writes in one piece.
const MOST_JOINED: usize = 256;

/// The strings `parts` in one string, as [`concat()`] of them from the left; `None` past [`MAX_STRING_LENGTH`]. A short
/// result is flat. GC point: the parts live in the frame of the caller.
pub(crate) fn concat_all(rt: &Runtime, parts: &[u64]) -> Option<u64> {
    let len: usize = parts.iter().map(|&p| str_len(p)).sum();
    if len == 0 || len > MOST_JOINED {
        let mut all = rt.atom(Atom::Empty);
        for &p in parts {
            all = concat(rt, all, p)?;
        }
        return Some(all);
    }
    // (a rope with a two-byte part has the mark, though its units may all fit one byte: then the steps)
    if parts.iter().any(|&p| is_two_byte(p)) {
        let mut units = [0; MOST_JOINED];
        let mut rest = &mut units[..len];
        for &p in parts {
            let (to, more) = rest.split_at_mut(str_len(p));
            write_flat(p, to);
            rest = more;
        }
        return Some(new_string_utf16(rt, &units[..len]));
    }
    Some(new_latin1_with(rt, len, |mut rest| {
        for &p in parts {
            let (to, more) = core::mem::take(&mut rest).split_at_mut(str_len(p));
            write_flat(p, to);
            rest = more;
        }
    }))
}

/// True if `s` is a SEQ_LATIN1 string with the bytes `text`.
#[inline(always)]
pub(crate) fn is_latin1_text(s: u64, text: &[u8]) -> bool {
    cell_kind(s) == kind::SEQ_LATIN1.get()
        && matches!(seq_units(cell(s), false), JsStr::Latin1(b) if eq_latin1(b, text))
}

/// True if a unit of `u` is above U+00FF.
#[inline]
pub(crate) fn any_wide(u: &[u16]) -> bool {
    if u.len() > WIDE_BLOCK {
        return any_wide_of_long(u);
    }
    u.iter().fold(0, |all, &c| all | c) > 0xFF
}

/// The units that [`any_wide_of_long`] looks at in one vector loop.
const WIDE_BLOCK: usize = 512;

/// [`any_wide`] of a long text: it ends at the first block that has such a unit.
#[inline(never)]
fn any_wide_of_long(u: &[u16]) -> bool {
    u.chunks(WIDE_BLOCK)
        .any(|b| b.iter().fold(0, |all, &c| all | c) > 0xFF)
}

// ---- thin strings (H19-Q4; used by atoms.rs) -------------------------------------------------

/// The atom that `b` forwards to, if `b` is a THIN cell. Not a GC point.
#[inline]
pub(crate) fn thin_target(b: u64) -> Option<u64> {
    (cell_kind(b) == kind::THIN.get()).then(|| thin_actual(b))
}

/// The flat first part of a flattened CONS `b` (second = ""), else `None`. Not a GC point.
pub(crate) fn flat_first(b: u64) -> Option<u64> {
    if cell_kind(b) != kind::CONS.get() {
        return None;
    }
    let (first, second) = cons_parts(b);
    (str_len(second) == 0).then_some(first)
}

/// Is `b` a CONS (flattened or not) or a SLICED string, the kinds that [`make_thin`] takes?
#[inline]
pub(crate) fn is_rope_or_slice(b: u64) -> bool {
    matches!(cell_kind(b), 3 | 4)
}

/// Is `b` a SEQ string (Latin-1 or UTF-16), the only kind a THIN cell forwards to?
#[inline]
pub(crate) fn is_seq(b: u64) -> bool {
    matches!(cell_kind(b), 1 | 2)
}

/// Turns the CONS or SLICED string `s`, which is not an atom, into a THIN cell that forwards
/// to `a`, the SEQ atom of the same text (H19-Q4). Not a GC point (no allocation). The cell
/// keeps its 32 bytes and its length; its hash field becomes the atom's (the same text, so
/// the same value); +16 holds `a` and +24 int32 0, so the old parts or the parent can die.
/// A [`JsStr`] of `s` taken before the change reads the old parts or the parent, which the
/// view keeps alive (conservative scan of interior pointers), never the THIN cell itself.
pub(crate) fn make_thin(rt: &Runtime, s: u64, a: u64) {
    debug_assert!(
        is_rope_or_slice(s) && !is_atom(s),
        "make_thin of kind {}",
        cell_kind(s)
    );
    debug_assert!(
        is_seq(a) && is_atom(a),
        "a THIN cell forwards to a SEQ atom"
    );
    debug_assert_eq!(str_len(s), str_len(a));
    debug_assert_eq!(hash_field(s), hash_field(a), "make_thin of another text");
    let c = cell(s);
    set_hash_field_raw(c, hash_field(a));
    // SAFETY: `s` is a live string cell (caller contract); the kind byte and the flags are its
    // own header. CONS, SLICED and THIN are all 32 B (Fixed), so the heap stays parsable.
    let h = unsafe { c.header() };
    h.set_kind(kind::THIN.get());
    h.set_flags(h.flags() & !FLAG_TWO_BYTE);
    // Barriered stores: the cell may be older than the last GC point.
    wr(&rt.heap, c, strf::ACTUAL, a);
    wr(&rt.heap, c, strf::THIN_PAD, int32_bits(0));
}

// ---- atoms, hashes and keys (used by atoms.rs and key.rs) ------------------------------------

/// True if `b` is an atom: a string cell with the ATOM flag (a SEQ string, or a CONS or SLICED
/// string that `atoms::intern` met with no atom of its text; `atoms::atomize` makes SEQ atoms
/// only). A THIN cell is never an atom: it forwards to one.
#[inline]
pub(crate) fn is_atom(b: u64) -> bool {
    if !is_cell_bits(b) {
        return false;
    }
    // SAFETY: a cell Value held by the VM is live (crate invariant, object.rs).
    let h = unsafe { cell(b).header() };
    matches!(h.kind(), 1..=7) && h.flags() & FLAG_ATOM != 0
}

/// Marks the string `b` as an atom. Only `atoms.rs` calls it, after it put `b` in the table.
pub(crate) fn set_atom(b: u64) {
    debug_assert!(is_string(b) && hash_field_raw(cell(b)) & HASH_COMPUTED != 0);
    // SAFETY: `b` is a live string cell (caller contract).
    let h = unsafe { cell(b).header() };
    h.set_flags(h.flags() | FLAG_ATOM);
}

/// The hash field of the string `b`, computed and cached on first use. Not a GC point.
pub(crate) fn hash_field(b: u64) -> u32 {
    let c = cell(b);
    let f = hash_field_raw(c);
    if f & HASH_COMPUTED != 0 {
        return f;
    }
    let f = match flat_units(b) {
        Some(v) => v.hash_field(),
        None => rope_hash_field(b),
    };
    set_hash_field_raw(c, f);
    f
}

/// The hash field of a CONS that is not flattened, by a walk (no JS-heap allocation).
#[inline(never)]
fn rope_hash_field(b: u64) -> u32 {
    // An array index has at most 10 digits; a rope that short (none today: CONS cells have
    // at least MIN_CONS_LENGTH units) takes the flat path on a copy.
    if str_len(b) <= 10 {
        return with_text(b, |t| t.hash_field());
    }
    let h = sip13_iter(sip_keys(), str_len(b), Units::new(b));
    HASH_COMPUTED | ((h as u32 & HASH_MASK) << HASH_SHIFT)
}

/// Stores the hash field of a new string whose text was hashed before allocation.
pub(crate) fn set_hash_field(b: u64, field: u32) {
    debug_assert!(field & HASH_COMPUTED != 0);
    debug_assert_eq!(field, with_text(b, |t| t.hash_field()));
    set_hash_field_raw(cell(b), field);
}

/// The 30-bit table hash for a hash field: the stored hash, or for a cached index the hash of
/// the index value.
pub(crate) fn table_hash(field: u32) -> u32 {
    debug_assert!(field & HASH_COMPUTED != 0);
    if field & HASH_IS_INDEX != 0 {
        let i = field >> HASH_SHIFT;
        sip13_word(u64::from(i)) as u32 & HASH_MASK
    } else {
        field >> HASH_SHIFT
    }
}

/// The 30-bit hash of the string `b` (atom tables, shape indexes). Not a GC point.
pub(crate) fn hash(b: u64) -> u32 {
    table_hash(hash_field(b))
}

/// The hash field and the table hash of a text before it is a string cell.
pub(crate) fn hash_text(text: JsStr<'_>) -> (u32, u32) {
    let f = text.hash_field();
    (f, table_hash(f))
}

/// The array index that the string `b` names, if any. Uses the cached hash field when it is
/// computed (atoms always have it).
pub(crate) fn array_index(b: u64) -> Option<u32> {
    let c = cell(b);
    let f = hash_field_raw(c);
    if f & HASH_COMPUTED != 0 {
        if f & HASH_IS_INDEX != 0 {
            return Some(f >> HASH_SHIFT);
        }
        // Every index below 10^7 < 2^24 is cached, so a short string is not an index.
        if len_of(c) <= 7 {
            return None;
        }
    }
    // An index has at most 10 digits (2^32 - 2), so a longer string (every rope) is not one:
    // the answer needs no copy of a rope's text (the profile hooks call this; they allocate
    // nothing, `profile.rs`).
    if len_of(c) > 10 {
        return None;
    }
    match flat_units(b) {
        Some(v) => v.array_index(),
        None => with_text(b, |t| t.array_index()),
    }
}

/// A string that a loop compares with many others ([`equals`]).
pub(crate) struct Wanted<'a> {
    bits: u64,
    len: usize,
    /// Two atoms with other bits are other texts.
    atom: bool,
    /// The bytes, and the last one of them, of a flat one-byte text that is not empty.
    flat: Option<(&'a [u8], u8)>,
}

impl Wanted<'_> {
    /// The string `b` stays alive while the answer lives.
    #[inline]
    pub(crate) fn new(b: u64) -> Self {
        let flat = match flat_units(b) {
            Some(JsStr::Latin1(t)) => t.last().map(|&l| (t, l)),
            _ => None,
        };
        Wanted {
            bits: b,
            len: str_len(b),
            atom: is_atom(b),
            flat,
        }
    }

    /// Equal code units with the string `v`. Not a GC point.
    #[inline(always)]
    pub(crate) fn equals(&self, v: u64) -> bool {
        if v == self.bits {
            return true;
        }
        if str_len(v) != self.len || self.atom && is_atom(v) {
            return false;
        }
        if let (Some((t, last)), Some(JsStr::Latin1(x))) = (self.flat, flat_units(v)) {
            // (the last units differ most of the time: k1, k2, ...)
            return x.last() == Some(&last) && x == t;
        }
        equals(self.bits, v)
    }
}

/// Equal code units (any string kinds; not a GC point).
pub(crate) fn equals(a: u64, b: u64) -> bool {
    if a == b {
        return true;
    }
    match (flat_units(a), flat_units(b)) {
        (Some(x), Some(y)) => x.eq(&y),
        _ => rope_equals(a, b),
    }
}

#[inline(never)]
fn rope_equals(a: u64, b: u64) -> bool {
    if str_len(a) != str_len(b) {
        return false;
    }
    let (fa, fb) = (hash_field_raw(cell(a)), hash_field_raw(cell(b)));
    if fa & fb & HASH_COMPUTED != 0 && fa != fb {
        return false;
    }
    // The parts of the two leaves of now that are not compared yet: the shorter length at a time.
    let (mut xs, mut ys) = (Leaves::new(a), Leaves::new(b));
    let (mut x, mut y) = (JsStr::Latin1(&[]), JsStr::Latin1(&[]));
    loop {
        // (one length in total, so the two end together)
        while x.is_empty() {
            let Some(v) = xs.next() else {
                return true;
            };
            x = v;
        }
        while y.is_empty() {
            let Some(v) = ys.next() else {
                return true;
            };
            y = v;
        }
        let n = x.len().min(y.len());
        let ((p, x2), (q, y2)) = (x.split_at(n), y.split_at(n));
        if p != q {
            return false;
        }
        (x, y) = (x2, y2);
    }
}

/// Equal code units with a text that is not a cell (any string kind; not a GC point).
pub(crate) fn equals_text(a: u64, text: JsStr<'_>) -> bool {
    match flat_units(a) {
        Some(v) => v.eq(&text),
        None => str_len(a) == text.len() && Units::new(a).eq((0..text.len()).map(|i| text.at(i))),
    }
}

/// The first 8 code units of the flat string `b` as one number (`Cx::string_order_key`). Not a GC point.
pub(crate) fn order_key(b: u64) -> u128 {
    let mut key = [0u16; 8];
    match flat_units(b).expect("a flat string") {
        JsStr::Latin1(t) => key.iter_mut().zip(t).for_each(|(k, &u)| *k = u16::from(u)),
        JsStr::Utf16(t) => key.iter_mut().zip(t).for_each(|(k, &u)| *k = u),
    }
    key.iter().fold(0, |all, &u| all << 16 | u128::from(u))
}

/// Code-unit order of two strings (IsLessThan, §7.2.13; any kinds; not a GC point).
pub(crate) fn compare(a: u64, b: u64) -> core::cmp::Ordering {
    match (flat_units(a), flat_units(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => Units::new(a).cmp(Units::new(b)),
    }
}

/// The text of the string `b` (any kind; lone surrogates become U+FFFD). Not a GC point.
pub(crate) fn to_rust_string(b: u64) -> String {
    with_text(b, |t| t.to_string_lossy())
}

// ---- the hash function -------------------------------------------------------------------------

/// SipHash keys of this process: from `EP9_HASH_SEED` if set, random otherwise.
fn sip_keys() -> (u64, u64) {
    static KEYS: OnceLock<(u64, u64)> = OnceLock::new();
    *KEYS.get_or_init(|| {
        let seed = match std::env::var_os("EP9_HASH_SEED") {
            Some(s) => parse_seed(&s.to_string_lossy()),
            None => random_seed(),
        };
        let k0 = splitmix64(seed);
        (k0, splitmix64(k0))
    })
}

/// `EP9_HASH_SEED`: a decimal or `0x` hexadecimal u64; any other text is hashed (FNV-1a) into
/// a seed, so every value gives a fixed seed.
pub(crate) fn parse_seed(s: &str) -> u64 {
    let t = s.trim();
    let parsed = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => t.parse::<u64>().ok(),
    };
    parsed.unwrap_or_else(|| {
        t.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    })
}

/// 64 random bits from the OS (std seeds `RandomState` from the OS random source).
fn random_seed() -> u64 {
    use std::hash::BuildHasher;
    std::collections::hash_map::RandomState::new().hash_one(0x6570_3968_6173_6821_u64)
}

fn splitmix64(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

struct Sip {
    v: [u64; 4],
}

impl Sip {
    fn new((k0, k1): (u64, u64)) -> Sip {
        Sip {
            v: [
                k0 ^ 0x736f_6d65_7073_6575,
                k1 ^ 0x646f_7261_6e64_6f6d,
                k0 ^ 0x6c79_6765_6e65_7261,
                k1 ^ 0x7465_6462_7974_6573,
            ],
        }
    }

    #[inline(always)]
    fn round(&mut self) {
        let [mut v0, mut v1, mut v2, mut v3] = self.v;
        v0 = v0.wrapping_add(v1);
        v1 = v1.rotate_left(13) ^ v0;
        v0 = v0.rotate_left(32);
        v2 = v2.wrapping_add(v3);
        v3 = v3.rotate_left(16) ^ v2;
        v0 = v0.wrapping_add(v3);
        v3 = v3.rotate_left(21) ^ v0;
        v2 = v2.wrapping_add(v1);
        v1 = v1.rotate_left(17) ^ v2;
        v2 = v2.rotate_left(32);
        self.v = [v0, v1, v2, v3];
    }

    /// One 8-byte message word (SipHash-1-3: one compression round).
    #[inline(always)]
    fn word(&mut self, m: u64) {
        self.v[3] ^= m;
        self.round();
        self.v[0] ^= m;
    }

    /// The last word (tail bytes plus the byte length in the top byte), then 3 rounds.
    fn finish(mut self, last: u64) -> u64 {
        self.word(last);
        self.v[2] ^= 0xff;
        self.round();
        self.round();
        self.round();
        self.v[0] ^ self.v[1] ^ self.v[2] ^ self.v[3]
    }
}

/// SipHash-1-3 of the code units as UTF-16LE bytes, with explicit keys.
fn sip13_units_with<T: Copy + Into<u64>>(keys: (u64, u64), units: &[T]) -> u64 {
    let mut s = Sip::new(keys);
    let w = |u: T| -> u64 { u.into() };
    let (blocks, tail) = units.as_chunks::<4>();
    for &[a, b, c, d] in blocks {
        s.word(w(a) | w(b) << 16 | w(c) << 32 | w(d) << 48);
    }
    let mut last = ((2 * units.len()) as u64 & 0xff) << 56;
    for (j, &u) in tail.iter().enumerate() {
        last |= w(u) << (16 * j);
    }
    s.finish(last)
}

/// [`sip13_units_with`] over `len` code units from an iterator (a rope walk).
fn sip13_iter(keys: (u64, u64), len: usize, units: impl Iterator<Item = u16>) -> u64 {
    let mut s = Sip::new(keys);
    let (mut word, mut n) = (0u64, 0u32);
    for u in units {
        word |= u64::from(u) << (16 * n);
        n += 1;
        if n == 4 {
            s.word(word);
            (word, n) = (0, 0);
        }
    }
    s.finish(word | ((2 * len) as u64 & 0xff) << 56)
}

/// The process hash of code units (Latin-1 bytes or UTF-16 units hash alike).
fn sip13_units<T: Copy + Into<u64>>(units: &[T]) -> u64 {
    sip13_units_with(sip_keys(), units)
}

/// The process hash of one u64 (cached array indices).
pub(crate) fn sip13_word(w: u64) -> u64 {
    let mut s = Sip::new(sip_keys());
    s.word(w);
    s.finish(8 << 56)
}

#[cfg(test)]
pub(crate) mod testing {
    //! Hooks for tests/strings.rs.
    use super::*;

    pub(crate) fn sip13(keys: (u64, u64), units: &[u16]) -> u64 {
        sip13_units_with(keys, units)
    }

    pub(crate) fn sip13_latin1(keys: (u64, u64), bytes: &[u8]) -> u64 {
        sip13_units_with(keys, bytes)
    }

    pub(crate) fn keys() -> (u64, u64) {
        sip_keys()
    }

    pub(crate) fn raw_hash_field(b: u64) -> u32 {
        hash_field_raw(cell(b))
    }

    pub(crate) fn set_raw_hash_field(b: u64, f: u32) {
        set_hash_field_raw(cell(b), f);
    }

    /// A SEQ_UTF16 cell even when every unit fits Latin-1.
    pub(crate) fn new_utf16_cell(rt: &Runtime, units: &[u16]) -> u64 {
        new_seq_utf16(rt, units)
    }
}

// ---- search and bulk copy on the payload (OXC-PERF wave 2 STR-SEARCH-SIMD) -----------------

pub(crate) mod search;

/// The direction of a [`search_step`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Dir {
    /// StringIndexOf: the first match at or after the cursor.
    Forward,
    /// The lastIndexOf scan: the last match at or before the cursor.
    Backward,
}

/// One step of a search of the flat string `search` (not empty) in the flat string `s`, on
/// their own code units (no copy). Not a GC point: it takes the views itself, and they end
/// when it returns, so the caller may poll (a GC point) between two steps. The cursor must
/// hold a valid start ([`search::index_of_step`], [`search::last_index_of_step`]).
#[inline(always)]
pub(crate) fn search_step(
    k: search::Kernel,
    dir: Dir,
    s: u64,
    search: u64,
    c: &mut search::Cursor,
) -> search::Step {
    #[inline(always)]
    fn step<H: search::Unit, N: search::Unit>(
        k: search::Kernel,
        dir: Dir,
        h: &[H],
        n: &[N],
        c: &mut search::Cursor,
    ) -> search::Step {
        match dir {
            Dir::Forward => search::index_of_step(k, h, n, c),
            Dir::Backward => search::last_index_of_step(h, n, c),
        }
    }
    match (units(s), units(search)) {
        (JsStr::Latin1(h), JsStr::Latin1(n)) => step(k, dir, h, n, c),
        (JsStr::Latin1(h), JsStr::Utf16(n)) => step(k, dir, h, n, c),
        (JsStr::Utf16(h), JsStr::Latin1(n)) => step(k, dir, h, n, c),
        (JsStr::Utf16(h), JsStr::Utf16(n)) => step(k, dir, h, n, c),
    }
}

/// Appends the code units `from..to` of the flat string `s` to `out` in one bulk copy (a
/// UTF-16 payload is copied as is; a Latin-1 one is widened). Not a GC point. Panics on a
/// range that is not inside `s`.
pub(crate) fn push_units(s: u64, from: usize, to: usize, out: &mut Vec<u16>) {
    match units(s) {
        JsStr::Latin1(x) => out.extend(x[from..to].iter().map(|&b| u16::from(b))),
        JsStr::Utf16(x) => out.extend_from_slice(&x[from..to]),
    }
}

// ---- JSON.stringify text on the payload (OXC-PERF wave 3 W3-JSON-QUOTE) ---------------------

pub(crate) mod json_quote;
pub use json_quote::JsonText;
// JSON-SIMD-READ: the text of JSON.parse, 16 units per step.
pub(crate) mod json_scan;

/// Appends QuoteJSONString of the flat string `s` to `out` by the body of `k`. Not a GC point:
/// it takes the view itself, and the view ends when it returns.
pub(crate) fn json_quote(k: json_quote::Kernel, s: u64, out: &mut JsonText) {
    match units(s) {
        JsStr::Latin1(b) => json_quote::quote_latin1(k, b, out),
        JsStr::Utf16(u) => json_quote::quote_utf16(k, u, out),
    }
}

/// Appends the code units of the flat string `s` to `out` as they are. Not a GC point.
pub(crate) fn json_push(s: u64, out: &mut JsonText) {
    match units(s) {
        JsStr::Latin1(b) => out.push_ascii(b),
        JsStr::Utf16(u) => out.push_units(u),
    }
}

/// The string of a JSON text (`text.len() <= MAX_STRING_LENGTH`): a one-byte text is one
/// copy into a SEQ_LATIN1 cell (no scan); a two-byte text holds a unit above 0xFF (only such a
/// unit widens it), so it is a SEQ_UTF16 cell. GC point.
pub(crate) fn json_text_string(rt: &Runtime, text: JsonText) -> u64 {
    match text.repr {
        json_quote::Repr::One(v) => new_string_latin1(rt, &v),
        json_quote::Repr::Two(v) => {
            debug_assert!(
                v.iter().any(|&u| u > 0xFF),
                "a two-byte text holds a unit > 0xFF"
            );
            new_seq_utf16(rt, &v)
        }
    }
}

/// A SEQ_LATIN1 string of `units` (every unit is at most 0xFF): one cell, each unit narrowed
/// into it, with no temporary copy (PREALLOC K11). GC point; `units` may be a view of a live
/// heap string, as for [`new_seq_utf16`] (cells never move, and the conservative scan finds
/// a cell from an interior pointer).
pub(crate) fn new_latin1_from_units(rt: &Runtime, units: &[u16]) -> u64 {
    debug_assert!(units.iter().all(|&u| u <= 0xFF), "a unit above 0xFF");
    let c = alloc_string(rt, units.len(), false);
    // SAFETY: the new cell has room for `len` bytes at +16 (alloc_string), and it is not
    // `units` (a new cell).
    let data = unsafe { core::slice::from_raw_parts_mut(c.field::<u8>(strf::DATA), units.len()) };
    narrow_into(data, units);
    c.to_value().to_bits()
}

/// `dst[i] = units[i] as u8` (`dst.len() == units.len()`, every unit at most 0xFF).
fn narrow_into(dst: &mut [u8], units: &[u16]) {
    for (d, &u) in dst.iter_mut().zip(units) {
        *d = u as u8;
    }
}

/// A new flat string of `pre`, `mid` and `post` (`pre` and `post` ASCII) in one cell, with the
/// storage that [`new_string_utf16`] gives the joined units: SEQ_LATIN1 when every unit of
/// `mid` is at most 0xFF, else SEQ_UTF16 (PREALLOC K15, Object.prototype.toString). The caller
/// checks the length limit. GC point; `mid` may be a view of a live heap string (see
/// [`new_latin1_from_units`]).
pub(crate) fn new_string_joined(rt: &Runtime, pre: &[u8], mid: JsStr<'_>, post: &[u8]) -> u64 {
    debug_assert!(pre.is_ascii() && post.is_ascii(), "ASCII prefix and suffix");
    let len = pre.len() + mid.len() + post.len();
    let (a, b) = (pre.len(), pre.len() + mid.len());
    let wide = match mid {
        JsStr::Latin1(_) => false,
        JsStr::Utf16(u) => u.iter().any(|&x| x > 0xFF),
    };
    let c = alloc_string(rt, len, wide);
    if wide {
        // SAFETY: the new cell has room for `len` u16 at +16 (8-aligned), and it is not `mid`.
        let d = unsafe { core::slice::from_raw_parts_mut(c.field::<u16>(strf::DATA), len) };
        for (o, &x) in d[..a].iter_mut().zip(pre) {
            *o = u16::from(x);
        }
        if let JsStr::Utf16(u) = mid {
            d[a..b].copy_from_slice(u);
        }
        for (o, &x) in d[b..].iter_mut().zip(post) {
            *o = u16::from(x);
        }
    } else {
        // SAFETY: the new cell has room for `len` bytes at +16, and it is not `mid`.
        let d = unsafe { core::slice::from_raw_parts_mut(c.field::<u8>(strf::DATA), len) };
        d[..a].copy_from_slice(pre);
        match mid {
            JsStr::Latin1(m) => copy_bytes(&mut d[a..b], m),
            JsStr::Utf16(u) => narrow_into(&mut d[a..b], u),
        }
        d[b..].copy_from_slice(post);
    }
    c.to_value().to_bits()
}

/// The process hash of a BigInt (`bigint::hash`, R20 §7): keyed SipHash-1-3 of one word for
/// the sign and the digit count, then one word per digit, then the byte length in the top
/// byte (the [`sip13_word`] form); the low 32 bits. Equal values give equal hashes (H12-Q2:
/// no address input). A keyed hash, because an FNV-1a over words collides for every seed
/// when the top bits of 2 adjacent digits flip. Not a GC point.
pub(crate) fn sip13_bigint(v: ep9_bigint::View<'_>) -> u32 {
    let mut s = Sip::new(sip_keys());
    s.word((u64::from(v.neg) << 63) | v.digits.len() as u64);
    for &d in v.digits {
        s.word(d);
    }
    s.finish(((8 * (v.digits.len() + 1)) as u64 & 0xff) << 56) as u32
}

// ---- one code unit of a flat string (M15-P1 CHARCODE) --------------------------------------

/// What [`seq_read`] gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SeqRead {
    /// The code unit at the index.
    Unit(u16),
    /// The index is at or above the length.
    Range,
    /// A CONS that is not flattened (a rope): its units are not in one cell yet.
    Rope,
    /// A flat string of another form: SLICED, THIN, or a flattened CONS whose first part is
    /// not SEQ. [`flat_unit_at`] reads them.
    Other,
    /// Not a string of kinds 1-5: a value that is not a cell, a cell of another kind, or a
    /// string of the reserved kinds 6-7.
    NotString,
}

/// The string cell of the Value bits `b`, or `None` for a value that is not a cell. Not a
/// panic path (`object::cell` has one), so [`seq_read`] calls nothing.
#[inline(always)]
fn cell_of(b: u64) -> Option<CellPtr> {
    if !is_cell_bits(b) {
        return None;
    }
    CellPtr::from_value(crate::runtime::val(b))
}

/// Code unit `i` of the value `b` when `b` is a SEQ string (Latin-1 or UTF-16) or a flattened
/// CONS whose first part is SEQ: one kind read, one unsigned compare with the u32 length at +8
/// and one load from +16 (for a CONS, first the loads of its 2 parts). Every other value gives
/// its class, with no read of its units. Inline and with no call (not even a panic path), so
/// `leaf::char_code_at` keeps no stack frame. Not a GC point.
#[inline(always)]
pub(crate) fn seq_read(b: u64, i: u32) -> SeqRead {
    let Some(mut c) = cell_of(b) else {
        return SeqRead::NotString;
    };
    // SAFETY: a cell Value held by the VM is a live cell (crate invariant, object.rs).
    let mut k = unsafe { c.header().kind() };
    if k == kind::CONS.get() {
        // A flattened CONS reads as its first part (second = "", the `flatten_cons` form).
        // Its parts are live string cells (it traces them).
        let (Some(first), Some(second)) =
            (cell_of(rd(c, strf::FIRST)), cell_of(rd(c, strf::SECOND)))
        else {
            return SeqRead::Other;
        };
        if len_of(second) != 0 {
            return SeqRead::Rope;
        }
        c = first;
        // SAFETY: as above, for the first part.
        k = unsafe { c.header().kind() };
        if !matches!(k, 1 | 2) {
            return SeqRead::Other;
        }
    }
    let utf16 = match k {
        1 => false,
        2 => true,
        4 | 5 => return SeqRead::Other,
        _ => return SeqRead::NotString,
    };
    // SAFETY: `c` is a live SEQ cell, whose u32 length is at +8 (layout table).
    let len = unsafe { c.field::<u32>(strf::LENGTH).read() };
    if i >= len {
        return SeqRead::Range;
    }
    // SAFETY: `i` < the length, and a live SEQ cell holds its `len` code units from +16 (one
    // byte each for Latin-1, two for UTF-16; +16 is 8-aligned).
    SeqRead::Unit(unsafe {
        if utf16 {
            c.field::<u16>(strf::DATA).add(i as usize).read()
        } else {
            u16::from(c.field::<u8>(strf::DATA).add(i as usize).read())
        }
    })
}

/// Code unit `i` of the flat string `b` (SEQ, SLICED, THIN or a flattened CONS: the forms of
/// [`is_flat`]), or `None` when `i` is at or above the length, when `b` is a CONS that is not
/// flattened (a rope), or for the reserved kinds 6-7. The same unit as `view(..).at(i)`. Not a
/// GC point, and no panic for kinds 1-5. The reader of the `charCodeAt` arm
/// (`interp/slow/call.rs`) for the kinds that [`seq_read`] does not take inline.
#[inline]
pub(crate) fn flat_unit_at(b: u64, i: usize) -> Option<u16> {
    let Ok(iu) = u32::try_from(i) else {
        return None;
    };
    debug_assert!(is_string(b));
    match seq_read(b, iu) {
        SeqRead::Unit(u) => Some(u),
        SeqRead::Range | SeqRead::Rope | SeqRead::NotString => None,
        SeqRead::Other => flat_unit_at_other(b, i),
    }
}

/// The process hash (SipHash-1-3 with the per-process key, as [`hash`]) of `bytes`, each byte
/// one unit (the Latin-1 form). For Rust-side keys made of source text that JS chooses: the
/// eval cache fingerprint (`eval_cache.rs`; R20 section 7: source text takes the seeded hash).
pub(crate) fn sip13_bytes(bytes: &[u8]) -> u64 {
    sip13_units(bytes)
}

/// [`flat_unit_at`] for SLICED, THIN and a flattened CONS whose first part is not SEQ, by the
/// reader of the flat forms (`non_seq_units`); `None` for kinds 6-7. Out of line.
#[inline(never)]
fn flat_unit_at_other(b: u64, i: usize) -> Option<u16> {
    if !matches!(cell_kind(b), 3..=5) {
        return None;
    }
    let v = non_seq_units(b)?;
    (i < v.len()).then(|| v.at(i))
}

/// [`view`] with the SEQ kinds read inline: the JSON.parse fast build takes the view of its
/// text (a SEQ string) again after each `&mut Cx` call (`abi/json_parse.rs`, route
/// JSON-PARSE-FAST). Any other flat kind takes [`view`]. Not a GC point.
#[inline(always)]
pub(crate) fn view_seq_first<'c>(cx: &'c Cx, s: u64) -> JsStr<'c> {
    match cell_kind(s) {
        1 => seq_units(cell(s), false),
        2 => seq_units(cell(s), true),
        _ => view(cx, s),
    }
}

/// A short substring (`1 <= to - from < MIN_SLICE_LENGTH`) of the flat string `f` (RX-SLICE):
/// 1-unit Latin-1 slices reuse the isolate's single-char atom table (`single_char`) with no
/// allocation after first use; 1-unit UTF-16 slices above 0xFF allocate a 1-unit `SEQ_UTF16`
/// directly; longer short slices copy into a new `SEQ` cell. GC point.
#[inline]
fn short_substring(rt: &Runtime, f: u64, from: usize, to: usize) -> u64 {
    if to - from == 1 {
        let u = units(f).at(from);
        return match u8::try_from(u) {
            Ok(c) => single_char(rt, c),
            Err(_) => new_seq_utf16(rt, &[u]),
        };
    }
    match units(f) {
        JsStr::Latin1(x) => new_string_latin1(rt, &x[from..to]),
        JsStr::Utf16(x) => new_string_utf16(rt, &x[from..to]),
    }
}

/// A new SEQ_LATIN1 string of `len` bytes, all written by `fill` (`len <= MAX_STRING_LENGTH`).
/// GC point before `fill`, none in it: `fill` may read views of live strings.
pub(crate) fn new_latin1_with(rt: &Runtime, len: usize, fill: impl FnOnce(&mut [u8])) -> u64 {
    let c = alloc_string(rt, len, false);
    // SAFETY: the new cell has room for `len` bytes at +16 (alloc_string), they are bytes of mapped memory
    // (old ones, or 0) that `fill` only writes, and no other reference to the cell exists yet.
    fill(unsafe { core::slice::from_raw_parts_mut(c.field::<u8>(strf::DATA), len) });
    c.to_value().to_bits()
}

/// [`new_latin1_with`] for a SEQ_UTF16 string of `len` units: one of them is above U+00FF.
pub(crate) fn new_utf16_with(rt: &Runtime, len: usize, fill: impl FnOnce(&mut [u16])) -> u64 {
    let c = alloc_string(rt, len, true);
    // SAFETY: the new cell has room for `len` units at +16, which is aligned for them (alloc_string), they
    // are mapped memory (old units, or 0) that `fill` only writes, and no other reference to the cell exists yet.
    let units = unsafe { core::slice::from_raw_parts_mut(c.field::<u16>(strf::DATA), len) };
    fill(units);
    debug_assert!(units.iter().any(|&u| u > 0xFF));
    c.to_value().to_bits()
}

/// Copies `src` to `dst` (the same length): a short one, such as the parts of a short [`concat()`]
/// and the leaves of a rope, inline and not by a call of `memcpy`.
#[inline(always)]
pub(crate) fn copy_bytes(dst: &mut [u8], src: &[u8]) {
    let n = src.len();
    assert!(n == dst.len());
    if n > json_quote::SMALL {
        ep9_platform::copy::copy_bytes(dst, src);
        return;
    }
    // SAFETY: both slices have `n <= SMALL` bytes, and a `&mut` does not overlap a `&`.
    unsafe { json_quote::copy_small(src.as_ptr(), dst.as_mut_ptr(), n) };
}

/// The order of two Latin-1 texts (the units are the bytes), as `a.cmp(b)` gives it, without a
/// call of `memcmp` for a short common length: 8 bytes at a time as one big-endian number, whose
/// order is the order of the bytes; the last step may read bytes again that were equal before.
#[inline]
fn cmp_latin1(a: &[u8], b: &[u8]) -> core::cmp::Ordering {
    /// From this common length on, `memcmp` (wide vectors) is the shorter way.
    const LONG: usize = 64;
    let n = a.len().min(b.len());
    if n >= LONG {
        return a.cmp(b);
    }
    let (x, y) = (&a[..n], &b[..n]);
    macro_rules! step {
        ($t:ty, $k:literal, $at:expr) => {
            if let (Some(p), Some(q)) = (x[$at..].first_chunk::<$k>(), y[$at..].first_chunk::<$k>())
            {
                let (p, q) = (<$t>::from_be_bytes(*p), <$t>::from_be_bytes(*q));
                if p != q {
                    return p.cmp(&q);
                }
            }
        };
    }
    if n >= 8 {
        let mut i = 0;
        while i + 8 < n {
            step!(u64, 8, i);
            i += 8;
        }
        step!(u64, 8, n - 8);
    } else if n >= 4 {
        step!(u32, 4, 0);
        step!(u32, 4, n - 4);
    } else {
        for (p, q) in x.iter().zip(y) {
            if p != q {
                return p.cmp(q);
            }
        }
    }
    a.len().cmp(&b.len())
}

/// `a == b`, without a call of `memcmp` for up to 16 bytes: the first and the last bytes as two
/// numbers each, which may overlap.
#[inline(always)]
fn eq_latin1(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    macro_rules! ends {
        ($t:ty, $k:literal) => {
            a.first_chunk::<$k>().map(|x| <$t>::from_ne_bytes(*x))
                == b.first_chunk::<$k>().map(|x| <$t>::from_ne_bytes(*x))
                && a.last_chunk::<$k>().map(|x| <$t>::from_ne_bytes(*x))
                    == b.last_chunk::<$k>().map(|x| <$t>::from_ne_bytes(*x))
        };
    }
    match a.len() {
        0 => true,
        1 => a[0] == b[0],
        2..=3 => ends!(u16, 2),
        4..=7 => ends!(u32, 4),
        8..=16 => ends!(u64, 8),
        _ => a == b,
    }
}

/// The order of two strings when both are flat ([`compare`]), for the relational operators
/// (`interp/slow/ops_misc.rs`): `None` if one is a rope (a CONS that is not flattened) or no
/// string. Not a GC point, and nothing throws: the caller records no frame state.
#[inline]
pub(crate) fn compare_flat(a: u64, b: u64) -> Option<core::cmp::Ordering> {
    if !(is_string(a) && is_string(b)) {
        return None;
    }
    Some(flat_units(a)?.cmp(&flat_units(b)?))
}

pub(crate) mod steps;

// ---- the startup snapshot (`snapshot/`) ---------------------------------------------------------

/// Changes `words`, the words of the flat string cell `c` after its word0, to those of an image: no
/// hash (its key is of the process; the index of an array index is not made with it), and 0 in the
/// bytes behind the text.
pub(crate) fn image_words(c: CellPtr, words: &mut [u64]) {
    // The header word: +8 length, +12 hash field (little-endian, as every target of the engine).
    if hash_field_raw(c) & HASH_IS_INDEX == 0 {
        words[0] &= u64::from(u32::MAX);
    }
    let end = if cell_kind(c.to_value().to_bits()) == kind::SEQ_LATIN1.get() {
        latin1_size(c)
    } else {
        utf16_size(c)
    };
    if !end.is_multiple_of(8) {
        let last = words.last_mut().expect("a text of 1 byte or more");
        *last &= (1 << (end % 8 * 8)) - 1;
    }
}

// ---- the join of a step of T1 code (`t1_step`) ---------------------------------------------
//
// At the file end, so no cited line above moves.

/// [`concat()`] of `a` and `b` with a new cell from the TLAB: no GC point and no call. `None`, with nothing
/// changed, for the cases that need more: a result that is too long, a short one with a part that is no SEQ
/// string, and a TLAB with no room.
#[inline(always)]
pub(crate) fn concat_in_tlab(rt: &Runtime, a: u64, b: u64) -> Option<u64> {
    let (la, lb) = (str_len(a), str_len(b));
    if lb == 0 {
        return Some(a);
    }
    if la == 0 {
        return Some(b);
    }
    // (two u32 lengths: no overflow)
    let len = la + lb;
    if len >= MIN_CONS_LENGTH {
        if len > MAX_STRING_LENGTH {
            return None;
        }
        let two = is_two_byte(a) || is_two_byte(b);
        let word0 = new_word0(kind::CONS, if two { FLAG_TWO_BYTE } else { 0 });
        // SAFETY: a CONS cell has this size, whatever its words hold. Its length and hash field are at +8 and
        // +12. The 2 parts are stored before any GC point, into the newest cell (E2).
        let c = unsafe { rt.heap.alloc_in_tlab(strf::ROPE_SIZE, word0) }?;
        // SAFETY: as above.
        unsafe {
            c.field::<u32>(strf::LENGTH).write(len as u32);
            c.field::<u32>(strf::HASH).write(0);
            c.slot(strf::FIRST).init(crate::runtime::val(a));
            c.slot(strf::SECOND).init(crate::runtime::val(b));
        }
        return Some(c.to_value().to_bits());
    }
    let two = match (cell_kind(a), cell_kind(b)) {
        (1, 1) => false,
        (1 | 2, 1 | 2) => true,
        _ => return None,
    };
    let k = if two {
        kind::SEQ_UTF16
    } else {
        kind::SEQ_LATIN1
    };
    let size = (strf::DATA + (len << u32::from(two))).next_multiple_of(8);
    // SAFETY: `size` is of a small cell. The size function of the 2 kinds reads the length, which is written
    // before any GC point. The new cell has room for `len` units of its encoding from +16; `a` and `b` are other
    // cells, live SEQ strings of `la` and `lb` units, and each is shorter than MIN_CONS_LENGTH.
    unsafe {
        let c = rt.heap.alloc_in_tlab(size, new_word0(k, 0))?;
        c.field::<u32>(strf::LENGTH).write(len as u32);
        c.field::<u32>(strf::HASH).write(0);
        core::hint::assert_unchecked(la < MIN_CONS_LENGTH && lb < MIN_CONS_LENGTH);
        let d = c.field::<u8>(strf::DATA);
        if two {
            short_units(a, d.cast(), la);
            short_units(b, d.cast::<u16>().add(la), lb);
        } else {
            json_quote::copy_small(cell(a).field::<u8>(strf::DATA), d, la);
            json_quote::copy_small(cell(b).field::<u8>(strf::DATA), d.add(la), lb);
        }
        Some(c.to_value().to_bits())
    }
}

/// Word0 of a new cell of the kind `k`, which has no shape.
const fn new_word0(k: ep9_heap::KindId, flags: u16) -> u64 {
    use ep9_value::{ShapeId, Word0};
    Word0::pack(ShapeId::new(0), ep9_heap::gc_state::WHITE, k.get(), flags)
}

/// Writes the `n` units of the SEQ string `s` to `d` as UTF-16.
///
/// # Safety
/// `s` is a live SEQ string of `n` units, below [`MIN_CONS_LENGTH`], and `d` has room for them in another
/// cell.
#[inline(always)]
unsafe fn short_units(s: u64, d: *mut u16, n: usize) {
    const { assert!(2 * MIN_CONS_LENGTH <= 32) };
    // SAFETY: the caller's bounds.
    unsafe {
        let from = cell(s).field::<u8>(strf::DATA);
        if cell_kind(s) == kind::SEQ_UTF16.get() {
            json_quote::copy_small(from, d.cast(), 2 * n);
        } else {
            for i in 0..n {
                d.add(i).write(u16::from(*from.add(i)));
            }
        }
    }
}
