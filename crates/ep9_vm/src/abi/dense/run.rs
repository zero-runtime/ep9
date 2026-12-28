//! ARRAY-DENSE-COPY with one source and one kind (BUILTIN-3): the result of `slice`, `with`, `toReversed`,
//! `toSpliced`, `[...a]` and `Array.from(a)` for the usual Array.
//!
//! ```text
//!   source  o has the first shape of its elements kind ─> it is a plain Array of this realm, and the result has
//!           (`Ready::is_array_shape`: one compare)        the same shape: no kind to join, no shape to look up
//!   make    one elements cell of exactly n words, then the Array
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | the shape is the kept one of %Array.prototype% and the kind (0-5) | the prototype is known, `o` has no own property but `length`, and no level: the guards of `whole.rs` hold |
//! | each index of the run is below the end of the store | no index past the store: no hole that the store does not have |
//! | a source that can have holes: `slice` only, while no prototype has an index key | a hole is copied as a hole (`whole.rs`) |
//! | the new values fit in the kind of the source | the kind of the result is the join: that of the source |
//! | the units are there with no poll | nothing changes between the test and the copy |
//!
//! `None`: nothing is done, and the caller goes the way of `whole.rs`, which has all cases.

use super::*;
use crate::elements::kind as ek;

/// The bytes of an ARRAY cell.
const ARRAY_SIZE: usize = obj::FIXED + 8 * object::arr::FIXED;

/// A plain Array that a function of this file copies from.
struct Source {
    /// Its shape, which is also that of the result.
    shape: u64,
    kind: u8,
    /// Its elements cell; `end` 0 if it has none.
    cell: CellPtr,
    /// min(`length`, capacity).
    end: u32,
}

impl Source {
    /// The Value `o`, if it has the first shape of an elements kind (the table). GC point (the first time after a GC):
    /// `o` lives in a Rust local (CSS).
    #[inline(always)]
    fn of(rt: &Runtime, o: u64) -> Option<Source> {
        if !call::human_fast_paths(rt) || !kinds::is_array(o) {
            return None;
        }
        let shape = shape::shape_of(o);
        let kind = shape::elements_kind(shape);
        if !ready::of(rt).is_first_array_shape(rt, shape, kind) {
            return None;
        }
        let len = object::array_len(o);
        let e = object::rd(object::cell(o), obj::ELEMENTS);
        if e == UNDEFINED {
            return Some(Source {
                shape,
                kind,
                cell: object::cell(o),
                end: 0,
            });
        }
        let cell = object::cell(e);
        const _: () = assert!(elems::CAPACITY == delems::CAPACITY);
        let end = len.min(object::rd_i32(cell, elems::CAPACITY) as u32);
        Some(Source {
            shape,
            kind,
            cell,
            end,
        })
    }

    #[inline(always)]
    fn is_packed(&self) -> bool {
        self.kind & ek::HOLEY_BIT == 0
    }

    #[inline(always)]
    fn has_doubles(&self) -> bool {
        self.kind & !ek::HOLEY_BIT == ek::PACKED_DOUBLE
    }

    /// Whether the Value `v`, which is no hole, goes in with no other kind.
    #[inline(always)]
    fn takes(&self, v: u64) -> bool {
        elements::allows(elements::value_kind(v), self.kind)
    }
}

/// The new elements cell while [`Source::make`] writes its words.
struct Run<'a> {
    from: &'a Source,
    cell: CellPtr,
    put: InitStores,
    /// The E2 check mode is off (`InitStores`), or the words are raw doubles: words go over in blocks.
    blocks: bool,
    doubles: bool,
    /// The words of the cell.
    n: u32,
    /// The next one.
    at: u32,
}

impl Run<'_> {
    /// The `n` words of the source from `from` on.
    #[inline(always)]
    fn copy(&mut self, from: u32, n: u32) {
        let at = |i: u32| elems::DATA + 8 * i as usize;
        assert!(
            from.checked_add(n).is_some_and(|end| end <= self.from.end) && n <= self.n - self.at
        );
        if self.blocks {
            let (source, to) = ((self.from.cell, at(from)), (self.cell, at(self.at)));
            // SAFETY: the words are inside the store of the live source and inside the new cell (asserted), two
            // cells with the same form of words. The stores are init stores into the newest cell (E2): no
            // barrier.
            unsafe {
                if self.doubles {
                    copy_doubles(source, to, n as usize);
                } else {
                    copy_block(source, to, n as usize);
                }
            }
        } else {
            for i in 0..n {
                let v = object::rd(self.from.cell, at(from + i));
                self.put.init(self.cell, at(self.at + i), v);
            }
        }
        self.at += n;
    }

    /// The `n` words of the source up to `end`, the last one first.
    #[inline(always)]
    fn turn(&mut self, end: u32, n: u32) {
        let at = |i: u32| elems::DATA + 8 * i as usize;
        assert!(end <= self.from.end && n <= end && n <= self.n - self.at);
        for i in 0..n {
            let from = at(end - 1 - i);
            let to = at(self.at + i);
            if self.doubles {
                object::raw_set(self.cell, to, object::raw_get(self.from.cell, from));
            } else {
                self.put
                    .init(self.cell, to, object::rd(self.from.cell, from));
            }
        }
        self.at += n;
    }

    /// The Value `v`, which the kind takes ([`Source::takes`]).
    #[inline(always)]
    fn value(&mut self, v: u64) {
        assert!(self.at < self.n);
        let to = elems::DATA + 8 * self.at as usize;
        if self.doubles {
            object::raw_set(self.cell, to, object::double_bits(v));
        } else {
            self.put.init(self.cell, to, v);
        }
        self.at += 1;
    }
}

impl Source {
    /// The new Array of `n` elements that `fill` writes. GC point: the source lives in the caller's frame (CSS), and
    /// `fill` has none.
    #[inline(always)]
    fn make(&self, rt: &Runtime, n: u32, fill: impl FnOnce(&mut Run<'_>)) -> u64 {
        let mut e = UNDEFINED;
        if n > 0 {
            let doubles = self.has_doubles();
            let kind = if doubles {
                kinds::ELEMENTS_DOUBLE
            } else {
                kinds::ELEMENTS
            };
            // SAFETY: the capacity goes in here and `fill` writes each of the `n` words (asserted). It runs no JS and
            // has no GC point.
            let cell = unsafe { rt.alloc_unfilled(kind, elems::DATA + 8 * n as usize) };
            let put = InitStores::new();
            put.init(cell, elems::CAPACITY, int32_bits(n as i32));
            let mut run = Run {
                from: self,
                cell,
                put,
                blocks: doubles || !ep9_heap::e2_check_on(),
                doubles,
                n,
                at: 0,
            };
            fill(&mut run);
            assert!(run.at == n, "a result with words that nobody wrote");
            e = cell.to_value().to_bits();
        }
        new_plain(rt, self.shape, e, n)
    }
}

/// The new Array of the `n` elements of `s` from `from` on. One function for all callers (code size). GC point: the cell
/// of `s` lives in this frame (CSS).
#[inline(never)]
fn copied(rt: &Runtime, s: &Source, from: u32, n: u32) -> u64 {
    s.make(rt, n, |r| r.copy(from, n))
}

/// The new Array « `k`, `v` » of the kind PACKED_ELEMENTS, whose first shape is `s`. GC point: the three live in Rust
/// locals of the caller (CSS).
#[inline(always)]
pub(crate) fn pair_of(rt: &Runtime, s: u64, k: u64, v: u64) -> u64 {
    debug_assert!(k != HOLE && v != HOLE && shape::elements_kind(s) == ek::PACKED_ELEMENTS);
    // SAFETY: the three words after word0 are written here, with no GC point.
    let c = unsafe { rt.alloc_unfilled(kinds::ELEMENTS, elems::DATA + 16) };
    let put = InitStores::new();
    put.init(c, elems::CAPACITY, int32_bits(2));
    put.init(c, elems::DATA, k);
    put.init(c, elems::DATA + 8, v);
    new_plain(rt, s, c.to_value().to_bits(), 2)
}

/// A new Array of the first shape `s` of an elements kind, with the elements cell `e` (or undefined) and `length` `n`,
/// which is below 2^31. GC point: `s` and `e` live in Rust locals (CSS).
#[inline(always)]
fn new_plain(rt: &Runtime, s: u64, e: u64, n: u32) -> u64 {
    debug_assert_eq!(shape::field_layout(s), (0, kinds::ARRAY.get()));
    let c = rt.alloc(kinds::ARRAY, ARRAY_SIZE);
    let a = c.to_value().to_bits();
    shape::install(rt, a, s);
    // E2: `c` is the newest cell, and no GC point follows.
    let put = InitStores::new();
    put.init(c, obj::ELEMENTS, e);
    put.init(c, object::arr::LENGTH, int32_bits(n as i32));
    a
}

impl<'s> Cx<'s> {
    /// [`Cx::dense_slice`] of an Array that has the usual shape, for a run inside its store. `None`: nothing is done
    /// (also if an interrupt poll is due). GC point.
    #[inline(never)]
    pub fn dense_run(
        &mut self,
        o: Local<'s, JsObject>,
        from: u64,
        count: u64,
        species: BuiltinId,
    ) -> Option<Local<'s, JsArray>> {
        let rt = self.rt();
        let s = Source::of(rt, o.bits())?;
        if from.checked_add(count)? > u64::from(s.end)
            || !self.has_units(count)
            || (!s.is_packed() && shape::proto_index_keys(rt))
            || !array_species_unchanged(rt, species)
        {
            return None;
        }
        self.cx.budget -= count as i64;
        let (from, n) = (from as u32, count as u32);
        let a = if n == 0 {
            // (an empty Array can get any value next: the first kind)
            object::new_array(rt, 0)
        } else {
            copied(rt, &s, from, n)
        };
        call::fast_hit!(32);
        Some(Self::local(a))
    }

    /// [`Cx::dense_rebuild`] of an Array that has the usual shape and no hole: its first `head` elements, `items`, and
    /// the `tail.1` elements from `tail.0` on. `None`: nothing is done (also if an interrupt poll is due). GC point.
    #[inline(never)]
    pub fn dense_run_with(
        &mut self,
        o: Local<'s, JsObject>,
        head: u64,
        items: &[Local<'s>],
        tail: (u64, u64),
        turn: bool,
    ) -> Option<Local<'s, JsArray>> {
        let rt = self.rt();
        let s = Source::of(rt, o.bits())?;
        let n = head.checked_add(tail.1)?.checked_add(items.len() as u64)?;
        if !s.is_packed()
            || head > u64::from(s.end)
            || tail.0.checked_add(tail.1)? > u64::from(s.end)
            || (turn && (tail.1 != 0 || !items.is_empty()))
        {
            return None;
        }
        // (a cell of at most `MOST` elements is not past the dense limit)
        if n > u64::from(MOST) || !self.has_units(n) || !items.iter().all(|v| s.takes(v.bits())) {
            return None;
        }
        // (one unit for each index of the source, as `Plan`)
        self.cx.budget -= (head + tail.1) as i64;
        let (head, tail) = (head as u32, (tail.0 as u32, tail.1 as u32));
        let a = if turn {
            debug_assert!(tail.1 == 0 && items.is_empty());
            s.make(rt, n as u32, |r| r.turn(head, head))
        } else {
            s.make(rt, n as u32, |r| {
                r.copy(0, head);
                items.iter().for_each(|v| r.value(v.bits()));
                r.copy(tail.0, tail.1);
            })
        };
        call::fast_hit!(32);
        Some(Self::local(a))
    }
}

impl<'s> Cx<'s> {
    /// [`Cx::dense_replace`] of an Array that has the usual shape and no hole, when no poll is due, its kind takes the
    /// `items` and its store has the room: the new `length`. `more`: the interrupt units beside the one for each element
    /// that moves. `None`: nothing is done. GC point.
    ///
    /// The guards of `Replace::of` that the shape does not give: it is no prototype object (a write of it is a change
    /// that others see), and with a longer result no prototype has an index key (the Set of an index past `length`).
    pub fn dense_replace_run(
        &mut self,
        o: impl Into<Local<'s>>,
        start: u64,
        delete: u64,
        items: &[Local<'s>],
        more: u64,
    ) -> Option<u64> {
        let (rt, a) = (self.rt(), o.into().bits());
        let s = Source::of(rt, a)?;
        let len = u64::from(object::array_len(a));
        let (from, count) = (start.checked_add(delete)?, items.len() as u64);
        if !s.is_packed()
            || u64::from(s.end) != len
            || from > len
            || shape::is_prototype_object(a)
            || !items.iter().all(|v| s.takes(v.bits()))
        {
            return None;
        }
        let new_len = len - delete + count;
        // (as many items as deleted elements: no element moves, and no loop of the steps runs)
        let tail = if new_len == len { 0 } else { len - from };
        let units = tail.checked_add(more)?;
        if !self.has_units(units) || (new_len > len && shape::proto_index_keys(rt)) {
            return None;
        }
        let store = Store {
            cell: s.cell,
            doubles: s.has_doubles(),
            packed: true,
            ints: s.kind == ek::PACKED_INT32,
            end: s.end,
        };
        if new_len > u64::from(store.capacity()) {
            return None;
        }
        self.cx.budget -= units as i64;
        // (all below the capacity, a u32)
        let (start, to, new_len, len) = (
            start as u32,
            (start + count) as u32,
            new_len as u32,
            len as u32,
        );
        if new_len != len {
            store.move_words(rt, from as u32, to, tail as u32);
            if new_len < len {
                store.clear(rt, new_len, len);
            }
            object::set_array_len(rt, a, new_len);
        }
        for (i, v) in (start..).zip(items) {
            store.put(rt, i, v.bits());
        }
        call::fast_hit!(10);
        Some(u64::from(new_len))
    }

    /// The new Array of the elements of the Array `o`, a hole as undefined: what its iteration gives when it runs no JS
    /// ([`Cx::iterates_as_made`]). `None`: nothing is done, and the caller goes step by step. One interrupt unit per
    /// element, with the polls. GC point; runs no JS.
    pub fn dense_list(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let o = o.into().bits();
        if !call::human_fast_paths(self.rt()) || !kinds::is_array(o) {
            return Ok(None);
        }
        let made = whole::copy_plain::<false>(self.cx, o)?;
        if made.is_some() {
            call::fast_hit!(32);
        }
        Ok(made.map(Self::local))
    }
}

/// The most elements of a [`Cx::dense_run_with`].
const MOST: u32 = 1 << 16;

/// A new Array with the elements of the Array `v`, whose store is packed and has the kind `kind`: the result has the
/// first shape of the kind in this realm, whatever the shape of `v`. `None`: the store has fewer elements than
/// `length`, which only an Array that is not packed can have. GC point: `v` lives in a Rust local (CSS).
#[inline(always)]
pub(super) fn copy_packed(rt: &Runtime, v: u64, kind: u8, n: u32) -> Option<u64> {
    debug_assert!(kind & ek::HOLEY_BIT == 0 && kind < ek::DICTIONARY);
    // GC point first (when it is not kept): the shape lives in a Rust local.
    let shape = ready::of(rt).array_shape(rt, kind);
    let e = object::rd(object::cell(v), obj::ELEMENTS);
    let (cell, end) = if e == UNDEFINED {
        (object::cell(v), 0)
    } else {
        let cell = object::cell(e);
        (cell, object::rd_i32(cell, elems::CAPACITY) as u32)
    };
    if end < n || n > i32::MAX as u32 {
        return None;
    }
    let s = Source {
        shape,
        kind,
        cell,
        end: n,
    };
    Some(copied(rt, &s, 0, n))
}
