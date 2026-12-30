//! The cells of a result, from the room of the TLAB alone ([`Cells`]).
//!
//! A match of 3 groups makes 6 cells. `Runtime::alloc` can run a GC, so before each cell the ones
//! made so far, the spans and the text must be where a GC finds them or does not touch them. A
//! `TlabRoom` runs no GC: it is there for all cells, or not at all (the TLAB is full: a few results
//! in 1,000; under GC stress each time). So a result is made in one go, with the table of the
//! programs still borrowed and the spans read where the matcher wrote them:
//!
//! ```text
//! match ─> room for the largest result ─> the list ─ piece ─ piece ─ .. ─ the Array ─> the result
//!            └─ no room, or a unit that has no string yet: the cells so far are garbage, whole
//!               and of no one
//!                 └─> the caller lets go of the table, and makes the result with `Runtime::alloc`
//! ```
//!
//! | A rule | Why |
//! |---|---|
//! | A function here gives a cell whose size words (length, capacity) are written | the next GC, which can come at once after a `None`, walks it |
//! | Every other word is `undefined`, or is written before the room is dropped | as above |
//! | No barrier | no GC ran since the first cell, so each cell is new (E2) |

use ep9_heap::{CellPtr, KindId, TlabRoom, gc_state};
use ep9_value::{ShapeId, Word0};

use super::Input;
use crate::atoms::Atom;
use crate::frame::{UNDEFINED, int32_bits, int32_of};
use crate::kinds;
use crate::object;
use crate::runtime::Runtime;
use crate::string::{self, json_quote, strf};

/// Word0 of a new cell of the kind `k` with no shape and no flags.
const fn word0(k: KindId) -> u64 {
    Word0::pack(ShapeId::new(0), gc_state::WHITE, k.get(), 0)
}

/// The most pieces of a result.
pub(super) const MAX_PIECES: usize = 100;

/// The most bytes of the cell of a piece: a slice, or a string of its own with
/// `string::MIN_SLICE_LENGTH - 1` units of 1 or 2 bytes.
const PIECE: usize = (strf::DATA + 2 * (string::MIN_SLICE_LENGTH - 1)).next_multiple_of(8);
const _: () = assert!(strf::ROPE_SIZE <= PIECE);

/// The bytes of a list of `n` elements.
const fn list_size(n: usize) -> usize {
    object::elems::DATA + 8 * n
}

/// The bytes of an Array with `fields` fields in it.
const fn array_size(fields: usize) -> usize {
    object::obj::FIXED + 8 * (object::arr::FIXED + fields)
}

/// The most fields of an Array here (`index`, `input`, `groups`, `indices`).
const MAX_FIELDS: usize = 4;
const _: () = assert!(
    list_size(MAX_PIECES) + PIECE * MAX_PIECES + array_size(MAX_FIELDS) <= 1 << 13,
    "a small cell size"
);

/// The most pieces of a `/d` (`hasIndices`) match result in one TLAB bump.
pub(super) const MAX_INDICES_PIECES: usize = 60;

/// Worst-case bytes for a `/d` match result with `n` groups: match elements, `n` string pieces,
/// indices elements, `n` `[from, to]` pair elements + pair Arrays, indices Array (1 field), and
/// match Array (4 fields).
const fn indices_room(n: usize) -> usize {
    list_size(n)
        + PIECE * n
        + list_size(n)
        + n * (list_size(2) + array_size(0))
        + array_size(1)
        + array_size(4)
}
const _: () = assert!(
    indices_room(MAX_INDICES_PIECES) <= 1 << 13,
    "a small cell size"
);

/// Writes the slot at byte `off` of the new cell `c`.
#[inline(always)]
fn put(c: CellPtr, off: usize, v: u64) {
    if cfg!(debug_assertions) {
        // Checks that the cell is new.
        object::init(c, off, v);
    } else {
        // SAFETY: as in `object::init`: `c` is a live cell (just made), and each caller here gives
        // the offset of a Value slot inside its layout.
        unsafe { c.slot(off) }.init(crate::runtime::val(v));
    }
}

/// Makes the cells of one result: a list, its pieces, and the Array (the module doc).
pub(super) struct Cells<'r> {
    rt: &'r Runtime,
    room: TlabRoom<'r>,
}

impl<'r> Cells<'r> {
    /// Room for a list of `n` pieces and an Array with `fields` fields. `None` for more than
    /// [`MAX_PIECES`] pieces, or when the TLAB has no such room.
    #[inline(always)]
    pub(super) fn new(rt: &'r Runtime, n: usize, fields: usize) -> Option<Cells<'r>> {
        if n > MAX_PIECES {
            return None;
        }
        debug_assert!(fields <= MAX_FIELDS);
        let size = list_size(n) + PIECE * n + array_size(fields);
        // SAFETY: nothing here allocates in another way while the room is there: the functions below
        // take the strings of `Runtime::atom` and `Runtime::single_char`, which are made already.
        let room = unsafe { rt.heap.room_in_tlab(size) }?;
        Some(Cells { rt, room })
    }

    /// The new list of `n` elements, each `undefined`. The first cell, and only once: `n` is the one
    /// of [`Cells::new`].
    #[inline(always)]
    pub(super) fn list(&mut self, n: usize) -> CellPtr {
        // SAFETY: the room was asked for a list of this size; word0 is of a registered kind with no
        // shape and no flags, whose size function reads the capacity, written before any GC.
        let c = unsafe { (self.room).cell(list_size(n), const { word0(kinds::ELEMENTS) }) };
        put(c, object::elems::CAPACITY, int32_bits(n as i32));
        c
    }

    /// Writes element `i` of the new `list`, which has it.
    #[inline(always)]
    pub(super) fn set(&self, list: CellPtr, i: usize, v: u64) {
        put(list, object::elems::DATA + 8 * i, v);
    }

    /// `string::substring(rt, flat, from, to)` of the flat string `flat` with the text `text`: the same
    /// string, or a cell of the same kind. `None` for a unit whose string is not made yet. At most as
    /// often as the list has elements.
    #[inline(always)]
    pub(super) fn piece(
        &mut self,
        flat: u64,
        text: Input<'_>,
        from: usize,
        to: usize,
    ) -> Option<u64> {
        match text {
            Input::Latin1(b) => self.latin1_piece(flat, b, from, to),
            Input::Utf16(u) => self.utf16_piece(flat, u, from, to),
        }
    }

    #[inline(never)]
    fn utf16_piece(&mut self, flat: u64, text: &[u16], from: usize, to: usize) -> Option<u64> {
        let units = text.get(from..to)?;
        let len = units.len();
        if len == text.len() {
            return Some(flat);
        }
        if len >= string::MIN_SLICE_LENGTH {
            return Some(self.slice(flat, from, len));
        }
        if len == 0 {
            return Some(self.rt.atom(Atom::Empty));
        }
        // A text that fits Latin-1 is stored so.
        let wide = units.iter().fold(0, |all, &u| all | u) > 0xFF;
        if len == 1 && !wide {
            let v = self.rt.single_char(units[0] as u8);
            return (v != UNDEFINED).then_some(v);
        }
        let (word0, bytes) = if wide {
            (const { word0(kinds::SEQ_UTF16) }, 2 * len)
        } else {
            (const { word0(kinds::SEQ_LATIN1) }, len)
        };
        // SAFETY: as in [`Cells::latin1_piece`], with `len` units of 2 bytes, or of 1, from +16, which
        // is 8-aligned.
        unsafe {
            let c = (self.room).cell((strf::DATA + bytes).next_multiple_of(8), word0);
            c.field::<u32>(strf::LENGTH).write(len as u32);
            c.field::<u32>(strf::HASH).write(0);
            if wide {
                let to = c.field::<u16>(strf::DATA);
                core::ptr::copy_nonoverlapping(units.as_ptr(), to, len);
            } else {
                let to = c.field::<u8>(strf::DATA);
                for (i, &u) in units.iter().enumerate() {
                    to.add(i).write(u as u8);
                }
            }
            Some(c.to_value().to_bits())
        }
    }

    #[inline(always)]
    fn latin1_piece(&mut self, flat: u64, text: &[u8], from: usize, to: usize) -> Option<u64> {
        let units = text.get(from..to)?;
        let len = units.len();
        if len == text.len() {
            return Some(flat);
        }
        if len >= string::MIN_SLICE_LENGTH {
            return Some(self.slice(flat, from, len));
        }
        match units {
            [] => return Some(self.rt.atom(Atom::Empty)),
            [c] => {
                let v = self.rt.single_char(*c);
                return (v != UNDEFINED).then_some(v);
            }
            _ => {}
        }
        let size = (strf::DATA + len).next_multiple_of(8);
        const { assert!(string::MIN_SLICE_LENGTH <= json_quote::SMALL) };
        // SAFETY: the room was asked for a piece of [`PIECE`] bytes or less; word0 is of a registered
        // kind with no shape and no flags, whose size function reads the length, written here. The
        // new cell has its length at +8, its hash field at +12 and `len` bytes from +16; `units`,
        // whose length is tested above, is in another cell.
        unsafe {
            let c = self.room.cell(size, const { word0(kinds::SEQ_LATIN1) });
            c.field::<u32>(strf::LENGTH).write(len as u32);
            c.field::<u32>(strf::HASH).write(0);
            core::hint::assert_unchecked((2..string::MIN_SLICE_LENGTH).contains(&len));
            json_quote::copy_small(units.as_ptr(), c.field::<u8>(strf::DATA), len);
            Some(c.to_value().to_bits())
        }
    }

    /// The `len` units from `from` on of `flat`, at least `string::MIN_SLICE_LENGTH` and not all: a
    /// slice of `flat`, or of the string that `flat` is a slice of.
    #[inline(always)]
    fn slice(&mut self, flat: u64, from: usize, len: usize) -> u64 {
        let (parent, at) = match slice_parts(flat) {
            Some((parent, at)) => (parent, at + from),
            None => (flat, from),
        };
        // SAFETY: as in [`Cells::latin1_piece`]; each cell of the kind has this size.
        let c = unsafe {
            let c = (self.room).cell(strf::ROPE_SIZE, const { word0(kinds::SLICED) });
            c.field::<u32>(strf::LENGTH).write(len as u32);
            c.field::<u32>(strf::HASH).write(0);
            c
        };
        put(c, strf::PARENT, parent);
        // Below 2^29.
        put(c, strf::OFFSET, int32_bits(at as i32));
        c.to_value().to_bits()
    }

    /// Room for a `/d` (`hasIndices`) match result of `n` pieces (group 0 counted). `None` for
    /// more than [`MAX_INDICES_PIECES`] pieces, or when the TLAB has no such room.
    #[inline(always)]
    pub(super) fn new_with_indices(rt: &'r Runtime, n: usize) -> Option<Cells<'r>> {
        if n > MAX_INDICES_PIECES {
            return None;
        }
        // SAFETY: as in [`Cells::new`]: no other allocation happens while the room is live.
        let room = unsafe { rt.heap.room_in_tlab(indices_room(n)) }?;
        Some(Cells { rt, room })
    }

    /// A `[from, to]` `PACKED_INT32` pair Array of the live 0-field shape `pair_shape`.
    #[inline(always)]
    pub(super) fn pair(&mut self, pair_shape: u64, from: i32, to: i32) -> u64 {
        debug_assert_eq!(
            crate::shape::field_layout(pair_shape),
            (0, kinds::ARRAY.get())
        );
        // SAFETY: the room was asked for `n` pairs of this size; capacity is written before any GC.
        let pe = unsafe { (self.room).cell(list_size(2), const { word0(kinds::ELEMENTS) }) };
        put(pe, object::elems::CAPACITY, int32_bits(2));
        put(pe, object::elems::DATA, int32_bits(from));
        put(pe, object::elems::DATA + 8, int32_bits(to));
        let id = self.rt.heap.shape_id_of(object::cell(pair_shape));
        let w0 = Word0::pack(id, gc_state::WHITE, kinds::ARRAY.get(), 0);
        // SAFETY: exact size of a 0-field `ARRAY` cell with live `pair_shape`.
        let pa = unsafe { self.room.cell(array_size(0), w0) };
        put(pa, object::arr::LENGTH, int32_bits(2));
        put(pa, object::obj::ELEMENTS, pe.to_value().to_bits());
        pa.to_value().to_bits()
    }

    /// An Array of the live fast shape `shape` with `N` in-object fields, without consuming `self`.
    #[inline(always)]
    pub(super) fn array_more<const N: usize>(
        &mut self,
        shape: u64,
        list: CellPtr,
        n: usize,
        fields: [u64; N],
    ) -> u64 {
        debug_assert_eq!(crate::shape::field_layout(shape), (N, kinds::ARRAY.get()));
        let id = self.rt.heap.shape_id_of(object::cell(shape));
        let word0 = Word0::pack(id, gc_state::WHITE, kinds::ARRAY.get(), N as u16);
        // SAFETY: the room was asked for an Array of this size; word0 is of a live `ARRAY` shape.
        let a = unsafe { self.room.cell(array_size(N), word0) };
        put(a, object::arr::LENGTH, int32_bits(n as i32));
        put(a, object::obj::ELEMENTS, list.to_value().to_bits());
        for (i, v) in fields.into_iter().enumerate() {
            debug_assert!(crate::field_rep::fits(
                crate::shape::details_at(shape, i).rep(),
                v
            ));
            put(a, super::RESULT_FIELD0 + 8 * i, v);
        }
        a.to_value().to_bits()
    }

    /// The new Array of the live fast shape `shape`, which has `N` fields, all in the object, and of
    /// the `n` elements of `list`. The last cell; `N` is the one of [`Cells::new`].
    #[inline(always)]
    pub(super) fn array<const N: usize>(
        mut self,
        shape: u64,
        list: CellPtr,
        n: usize,
        fields: [u64; N],
    ) -> u64 {
        self.array_more(shape, list, n, fields)
    }
}

/// A new RegExp object of the live shape `shape` (`super::object_shape`: one field, `lastIndex`, in
/// the object) with the slots cell `slots` and `lastIndex` +0: one cell of the TLAB. `None` when the
/// TLAB has no room.
#[inline(always)]
pub(super) fn regexp(rt: &Runtime, shape: u64, slots: u64) -> Option<u64> {
    let kind = kinds::SLOT_OBJECT;
    debug_assert_eq!(crate::shape::field_layout(shape), (1, kind.get()));
    let word0 = Word0::pack(
        rt.heap.shape_id_of(object::cell(shape)),
        gc_state::WHITE,
        kind.get(),
        1,
    );
    const FIELD0: usize = object::obj::FIXED + 8 * object::slot_obj::FIXED;
    // SAFETY: the size of a SLOT_OBJECT cell with one field in it, and word0 of one with the live
    // shape `shape`.
    let o = unsafe { rt.heap.alloc_in_tlab(FIELD0 + 8, word0) }?;
    let class = crate::abi::ObjectClass::RegExp.id();
    put(o, object::slot_obj::CLASS, int32_bits(i32::from(class)));
    put(o, object::slot_obj::SLOTS, slots);
    // Its representation takes an int32: the add of the field had this value, and a representation
    // only widens.
    debug_assert!(crate::field_rep::fits(
        crate::shape::details_at(shape, 0).rep(),
        int32_bits(0)
    ));
    put(o, FIELD0, int32_bits(0));
    Some(o.to_value().to_bits())
}

/// The longest text of [`latin1`] and [`utf16`].
pub(super) const MAX_TEXT: usize = 1 << 10;

/// A new string of the `len` Latin-1 units that `fill` writes: one cell of the TLAB. `None` for more
/// than [`MAX_TEXT`] units, and when the TLAB has no room.
#[inline(always)]
pub(super) fn latin1(rt: &Runtime, len: usize, fill: impl FnOnce(&mut [u8])) -> Option<u64> {
    if len > MAX_TEXT {
        return None;
    }
    let size = (strf::DATA + len).next_multiple_of(8);
    // SAFETY: `size` is of a small cell, and word0 of a registered kind with no shape and no flags,
    // whose size function reads the length, written before any GC. The new cell has its length at +8,
    // its hash field at +12, and `len` bytes from +16, which the heap filled; no other reference to
    // it exists.
    unsafe {
        let c = (rt.heap).alloc_in_tlab(size, const { word0(kinds::SEQ_LATIN1) })?;
        c.field::<u32>(strf::LENGTH).write(len as u32);
        c.field::<u32>(strf::HASH).write(0);
        fill(core::slice::from_raw_parts_mut(
            c.field::<u8>(strf::DATA),
            len,
        ));
        Some(c.to_value().to_bits())
    }
}

/// As [`latin1`], for UTF-16 units. The caller knows that one of them is above 0xFF.
#[inline(always)]
pub(super) fn utf16(rt: &Runtime, len: usize, fill: impl FnOnce(&mut [u16])) -> Option<u64> {
    if len > MAX_TEXT {
        return None;
    }
    let size = (strf::DATA + 2 * len).next_multiple_of(8);
    // SAFETY: as in [`latin1`], with `len` units of 2 bytes from +16, which is 8-aligned.
    unsafe {
        let c = (rt.heap).alloc_in_tlab(size, const { word0(kinds::SEQ_UTF16) })?;
        c.field::<u32>(strf::LENGTH).write(len as u32);
        c.field::<u32>(strf::HASH).write(0);
        fill(core::slice::from_raw_parts_mut(
            c.field::<u16>(strf::DATA),
            len,
        ));
        Some(c.to_value().to_bits())
    }
}

/// The parent (a SEQ string) and the offset of a SLICED string; `None` for another string.
#[inline(always)]
pub(super) fn slice_parts(s: u64) -> Option<(u64, usize)> {
    if kinds::cell_kind(s) != kinds::SLICED.get() {
        return None;
    }
    let c = object::cell(s);
    let at = int32_of(object::rd(c, strf::OFFSET)) as usize;
    Some((object::rd(c, strf::PARENT), at))
}

/// A flat string and its text.
#[derive(Clone, Copy)]
pub(super) enum Text<'a> {
    Latin1(u64, &'a [u8]),
    Utf16(u64, &'a [u16]),
    /// No String, or a rope that is not flat yet.
    Not,
}

/// The flat form of `s`, any Value, if it needs no work: a string of its own (SEQ), a slice of one (a
/// tokenizer gives the rest of its text), what a rope or an atom's copy points at (the text of a loop
/// was a rope before its first exec). Not a GC point; the caller keeps `s` or the flat string in its
/// frame as long as the text is in use.
#[inline(always)]
pub(super) fn text_of(_: &Runtime, s: u64) -> Text<'_> {
    let kind = kinds::cell_kind(s);
    if kind == kinds::SEQ_LATIN1.get() {
        // SAFETY: `s` is a live cell of the kind.
        return Text::Latin1(s, unsafe { units(s, 0, string::str_len(s)) });
    }
    let (flat, seq, at) = if kind == kinds::SEQ_UTF16.get() {
        (s, s, 0)
    } else if let Some((parent, at)) = slice_parts(s) {
        (s, parent, at)
    } else if kind == kinds::CONS.get() {
        let c = object::cell(s);
        if string::str_len(object::rd(c, strf::SECOND)) != 0 {
            return Text::Not;
        }
        let first = object::rd(c, strf::FIRST);
        (first, first, 0)
    } else if kind == kinds::THIN.get() {
        let atom = object::rd(object::cell(s), strf::ACTUAL);
        (atom, atom, 0)
    } else {
        return Text::Not;
    };
    let kind = kinds::cell_kind(seq);
    let len = string::str_len(s);
    debug_assert!(!matches!(kind, 1 | 2) || at + len <= string::str_len(seq));
    // SAFETY: `seq` is a live SEQ cell of the kind that is tested, and the text of `s` is `len` units of
    // it from `at` on.
    unsafe {
        if kind == kinds::SEQ_LATIN1.get() {
            Text::Latin1(flat, units(seq, at, len))
        } else if kind == kinds::SEQ_UTF16.get() {
            Text::Utf16(flat, units(seq, at, len))
        } else {
            Text::Not
        }
    }
}

/// `len` units from unit `at` on of the SEQ string `seq`. Cells do not move, and no text changes after
/// it was made.
///
/// # Safety
/// `seq` is a live SEQ string of units of the type `T`, with `at + len` or more of them, and stays
/// alive as long as the slice is in use.
#[inline(always)]
unsafe fn units<'a, T>(seq: u64, at: usize, len: usize) -> &'a [T] {
    // SAFETY: the units are from +16 on, which is 8-aligned (the caller's word for the rest).
    unsafe { core::slice::from_raw_parts(object::cell(seq).field::<T>(strf::DATA).add(at), len) }
}
