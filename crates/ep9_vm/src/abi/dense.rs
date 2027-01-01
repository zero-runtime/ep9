//! The dense-Array fast paths of the Array builtins and of one host form (H20 part 2; routes
//! ARRAY-DENSE-FAST, ARRAY-DENSE-MOVE and HH-10): `shift`, `unshift`, `splice`, `pop`, one item
//! of `push`, the element loops of `indexOf`, `lastIndexOf` and `includes`, and the Set of
//! numbers at a run of indices, on an Array whose elements are in its dense store (kinds 0-5,
//! H18).
//!
//! ```text
//! Cx::dense_shift          shift (§23.1.3.27) steps 2-9, in one move, or none (front.rs)
//! Cx::dense_index_of       the step-10 loop of indexOf (§23.1.3.17)
//! Cx::dense_last_index_of  the step-8 loop of lastIndexOf (§23.1.3.20)
//! Cx::dense_includes       the step-10 loop of includes (§23.1.3.16)
//! Cx::dense_replace        unshift (§23.1.3.37) and splice (§23.1.3.31): the moves and the items
//! Cx::dense_pop            pop (§23.1.3.22) steps 3-4
//! push_in_place            one item of push (§23.1.3.23)   } the section ARRAY-DENSE-MOVE at
//!                                                          } the end has their guards
//! Cx::set_index_numbers    Set of numbers at indices from..from+n (HH-10 B-1; the section at
//!                          the end; no poll; where a guard fails, the set_index loop runs)
//! ```
//!
//! Why the result is the spec's: an element of a dense store is an own data property (H18;
//! {w, e, c}, or {w, e} and {e} at an integrity level), so HasProperty and Get of it run no JS
//! and read no prototype. IsStrictlyEqual and SameValueZero run no JS and allocate
//! nothing, and an element that is equal to a number, a boolean, an object or
//! undefined is one of at most 3 words ([`Store::look`]), so a loop is a scan of words (`scan.rs`,
//! with vector bodies). A hole, and an index at or past `length`, is where the spec steps
//! read the prototype chain, where a getter or a proxy can run JS. While no prototype of the
//! Array has an index key ([`holes_of`], the test of `property::find_index`), there is nothing
//! to read: `indexOf` and `lastIndexOf` pass the index (HasProperty is false), and `includes`
//! finds undefined there. Else the loops stop there ([`DenseFind::Stop`]) and the builtin runs
//! the spec steps for that index. None of these 4 methods allocates or runs JS, so the Array and
//! its prototypes cannot change between two polls.
//!
//! Interrupt polls (DL M2-P2-POLL): the spec loop of each builtin takes one interrupt budget
//! unit per index (`Cx::poll_interrupt`), and these 4 methods take the same units, with
//! the poll at the same index. Each works in budget-sized chunks: the indices whose unit leaves
//! the budget above 0 run with no check, and their units come off the budget in one step; the
//! index whose unit uses the budget up polls (`interp::slow::interrupt`) before its step, as
//! the spec loop does. `Err` if the isolate must stop. A poll runs no JS today (the interrupt
//! callbacks have no `Cx`), but H23 lets a poll collect and an inspector session run JS: so
//! after a poll each method reads the Array again, and where it can no longer take it, it
//! stops ([`DenseFind::Stop`], [`DenseShift::Stop`]) and the builtin runs the spec steps from
//! that index. A stop index takes no unit here: the builtin's spec step for it takes one.
//!
//! The guards of [`Cx::dense_shift`], read before the first write (a failed one changes
//! nothing; the builtin then runs the spec steps from step 2):
//!
//! | Guard | Why |
//! |---|---|
//! | an Array (not a proxy, not another array-like) | only an Array has the dense store and the `length` of ArraySetLength |
//! | a dense elements kind (0-5), not DICTIONARY | a DICTIONARY entry can be an accessor or have other attributes, and its `length` can be read-only |
//! | extensible | only a non-extensible Array has an integrity level (SEALED: no element is configurable; FROZEN: none is writable), so each Set and the Delete succeed |
//! | `length` writable | the Set of `length` succeeds (it holds by the 2 rows above; read again) |
//! | not a prototype | an element that goes away on a prototype is a structural change (OM-8) |
//! | no hole in `0..length`, or no prototype has an index key ([`holes_of`]) | HasProperty of a hole reads the prototype chain; with nothing there a hole moves as a hole: the Delete of step 6.e, and Get of a hole at 0 is undefined |
//!
//! An Array with more than [`front::FEW_SMALL`] elements (fewer in a large store) that may move with no
//! search for holes: the START of its store moves and no element does (front.rs). No loop runs then, so there
//! is no unit and no poll (H23). For the others:
//!
//! The hole guard is read per budget-sized chunk, just before the chunk's move, so no read of
//! the whole store comes before a due poll. A hole in the first chunk is a failed guard. A hole
//! in a later chunk (each one comes after a poll) stops the move at it ([`DenseShift::Stop`]),
//! and the builtin's step 6 goes on from it: the indices below it hold elements, so the move
//! of each is the spec step. After a poll the chunk's check also reads index k - 1, the first
//! index the move writes: a change at the poll can make it a hole, and the Set of a hole reads
//! the prototype chain (an inherited setter, or a read-only property, can be there).
//!
//! For a packed kind no guard of `shift` reads the no-elements fuse (`shape::proto_index_keys`; a
//! JetStream realm pops it): with no hole, each Set writes an element that exists, and each
//! HasProperty and Get stops at the own element. The kind of the Array does not change (the spec steps make it
//! holey: their Delete of the last index comes before the `length` cut).
//!
//! Each is a human fast path (FASTDIFF rows `array-dense-shift` and `array-dense-search`): with
//! `Cx::set_human_fast_paths(false)`, `dense_shift` gives `None` and a scan gives
//! `Stop(from)`, so the builtin runs only its spec steps.

use ep9_heap::{CellPtr, Slot};
use ep9_value::{JsResult, Throw, Value};

use super::ready::{self, At, Builtin};
use super::{Cx, JsArray, JsObject, Local, Rest};
use crate::arguments::InitStores;
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::frame::{HOLE, NULL, UNDEFINED, int32_bits};
use crate::key::Probe;
use crate::object::{self, delems, elems, obj};
use crate::runtime::{Atom, Root, Runtime};
use crate::{accessor, call, conv, elements, interp, kinds, props, shape, string, symbol, words};

mod front;
mod late;
mod run;
mod scan;
mod whole;
pub use late::LateArray;

pub(crate) use self::front::room_at_end;
pub(crate) use self::run::pair_of;
pub(crate) use self::whole::{copy_of, copy_plain};

/// The answer of a dense element loop ([`Cx::dense_index_of`], [`Cx::dense_last_index_of`],
/// [`Cx::dense_includes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DenseFind {
    /// The first index, in the order of the loop, whose element matches.
    Found(u64),
    /// No index of the range matches.
    Absent,
    /// No index before this one (in the order of the loop) matches; this one is a hole or is at
    /// or past `length`, and a prototype may have an index key, or the object is not an Array
    /// with a dense store (then it is the first index of the range). The caller runs the spec
    /// steps for this index.
    Stop(u64),
}

/// The answer of [`Cx::dense_shift`] when its guards hold.
#[derive(Clone, Copy, Debug)]
pub enum DenseShift<'s> {
    /// Steps 2-9 ran: the result of `shift`.
    Done(Local<'s>),
    /// Steps 2-5 ran, and step 6 for each index below `k`; then, after an interrupt poll, the
    /// move could not take index `k`: a hole at `k` (or, after a change at the poll, at
    /// `k - 1`), or the Array is no longer one the move can take (module docs). The builtin
    /// runs step 6 from `k` with this `len` and `first`, then steps 7-9.
    Stop { len: u64, first: Local<'s>, k: u64 },
}

impl<'s> Cx<'s> {
    /// Array.prototype.shift ( ) (§23.1.3.27) steps 2-9 on `o` after step 1, in one move:
    /// when `o` is an extensible Array that is not a prototype, with a dense store, a writable
    /// `length` and no hole that a prototype may fill, each element moves down one index, the last index goes,
    /// `length` becomes `length` - 1, and the result is the old element 0 (undefined for
    /// `length` 0, which changes nothing): [`DenseShift::Done`]. The observable result is that
    /// of the spec steps. `None` if a guard fails (module docs): nothing changed, and the
    /// builtin runs the spec steps from step 2. When the start of the store moves (front.rs) no element
    /// moves, and it takes no unit. Else one interrupt budget unit per index of step 6,
    /// with the poll at the spec loop's index (module docs): `Err` if the isolate must stop
    /// there (the elements below that index have moved, as in the spec loop), and
    /// [`DenseShift::Stop`] at a hole past the first chunk or if the Array changed at a poll.
    /// Runs no JS; allocates nothing.
    pub fn dense_shift(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
    ) -> JsResult<Option<DenseShift<'s>>> {
        let a = o.into().bits();
        let Some(mut store) = shift_store(self.rt(), a) else {
            return Ok(None);
        };
        let len = object::array_len(a);
        if len == 0 {
            // Step 3: Set(O, "length", +0𝔽, true) on a writable `length` of 0 changes nothing.
            call::fast_hit!(10);
            return Ok(Some(DenseShift::Done(Self::local(UNDEFINED))));
        }
        if store.end < len {
            // `length` goes past the store (`a.length = 1` of an empty Array): the last index has no place.
            return Ok(None);
        }
        // Step 4: first = Get(O, "0") (a hole there reads the prototype chain: undefined if no
        // prototype has an index key).
        let mut holes = store.passes_holes(self.rt(), a, len);
        let first = match store.at(0) {
            Some(v) => Self::local(v),
            None if holes => Self::local(UNDEFINED),
            None => return Ok(None),
        };
        if holes && front::is_front(0, len - 1, store.capacity()) {
            // Steps 5-8 with no loop: element 1 is element 0 now.
            call::fast_hit!(10);
            let (_, moved) = store.drop_front(self.rt(), a, 1);
            self.cx.budget -= front::units(moved);
            object::set_array_len(self.rt(), a, len - 1);
            return Ok(Some(DenseShift::Done(first)));
        }
        // Steps 5-6: Set(O, k - 1, Get(O, k), true) for each k in 1..len, in budget-sized
        // chunks (module docs). Each index of a chunk holds an element (checked just before
        // its move), so no Delete of step 6.e runs. The first chunk's check comes before any
        // write: a hole there changes nothing.
        let mut n = self.free_units().min(u64::from(len - 1)) as u32;
        let mut end = store.movable(1, 1 + n, false, holes);
        if end < 1 + n {
            return Ok(None);
        }
        call::fast_hit!(10);
        let mut k = 1;
        loop {
            // Set(O, k - 1, Get(O, k)) for each k of the chunk (`movable` checked them; with
            // no index, `k` can be past the store after a cut of `length` at a poll).
            if k < end {
                store.move_words(self.rt(), k, k - 1, end - k);
            }
            self.cx.budget -= i64::from(end - k);
            if end < k + n {
                // A hole after a poll: one that was there, or one a change at the poll made.
                return Ok(Some(DenseShift::Stop {
                    len: u64::from(len),
                    first,
                    k: u64::from(end),
                }));
            }
            k = end;
            if k == len {
                break;
            }
            self.poll_before_unit()?;
            match shift_store(self.rt(), a) {
                Some(s) => store = s,
                None => {
                    return Ok(Some(DenseShift::Stop {
                        len: u64::from(len),
                        first,
                        k: u64::from(k),
                    }));
                }
            }
            n = self.free_units().min(u64::from(len - k)) as u32;
            holes = store.passes_holes(self.rt(), a, len);
            end = store.movable(k, k + n, true, holes);
        }
        // Steps 7-8: DeletePropertyOrThrow(O, len - 1), then Set(O, "length", len - 1): the
        // hole at len - 1 and the new `length`, as `dense_pop`; the kind stays. (`store` was read
        // after the last poll, and it has the index len - 1: `movable`.)
        let rt = self.rt();
        store.clear(rt, len - 1, len);
        object::set_array_len(rt, a, len - 1);
        // Step 9.
        Ok(Some(DenseShift::Done(first)))
    }

    /// The step-10 loop of Array.prototype.indexOf (§23.1.3.17) over the indices `from..to`
    /// of `o`, ascending, with IsStrictlyEqual: [`DenseFind::Found`] at the first element equal
    /// to `search`, [`DenseFind::Absent`] if no index of the range matches, else
    /// [`DenseFind::Stop`] at the first index whose spec steps it does not take (module docs).
    /// The result is that of the spec steps for the indices it answered. One interrupt budget
    /// unit per index it answered, as the spec loop (module docs): `Err` if the isolate must
    /// stop. Runs no JS; allocates nothing.
    pub fn dense_index_of(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        search: impl Into<Local<'s>>,
        from: u64,
        to: u64,
    ) -> JsResult<DenseFind> {
        let want = Want::of(search.into().bits(), false);
        self.scan_up(o.into().bits(), want, false, from, to)
    }

    /// The step-10 loop of Array.prototype.includes (§23.1.3.16) over the indices `from..to`
    /// of `o`, ascending, with SameValueZero: as [`Cx::dense_index_of`], but NaN matches NaN.
    /// A hole that no prototype has a value for is undefined. The interrupt budget units and
    /// polls of [`Cx::dense_index_of`].
    pub fn dense_includes(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        search: impl Into<Local<'s>>,
        from: u64,
        to: u64,
    ) -> JsResult<DenseFind> {
        let want = Want::of(search.into().bits(), true);
        self.scan_up(o.into().bits(), want, true, from, to)
    }

    /// The step-8 loop of Array.prototype.lastIndexOf (§23.1.3.20) over the indices `from`
    /// down to 0 of `o`, with IsStrictlyEqual: as [`Cx::dense_index_of`], in descending
    /// order, with its interrupt budget units and polls.
    pub fn dense_last_index_of(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        search: impl Into<Local<'s>>,
        from: u64,
    ) -> JsResult<DenseFind> {
        let a = o.into().bits();
        let want = Want::of(search.into().bits(), false);
        let Some(mut store) = search_store(self.rt(), a) else {
            return Ok(DenseFind::Stop(from));
        };
        call::fast_hit!(11);
        // The indices below `hi` are left, read from `hi - 1` down.
        let mut hi = from + 1;
        loop {
            // (up to the next poll: a hole is no stop, `holes_of` said so)
            let mut past = false;
            let lo = hi - self.free_units().min(hi);
            // The indices `at..hi` are done.
            let mut at = hi;
            let hit = loop {
                if at == lo {
                    break None;
                }
                match store.find_down(want, lo, at, past) {
                    // A hole, or the first index of a run at or past the end of the store.
                    Some(DenseFind::Stop(i))
                        if holes_of(self.rt(), a, want, false, from) == Holes::Absent =>
                    {
                        at = i.min(u64::from(store.end)).max(lo);
                        past = true;
                    }
                    hit => break hit,
                }
            };
            self.cx.budget -= match hit {
                Some(DenseFind::Found(i)) => hi - i,
                Some(DenseFind::Stop(i)) => hi - 1 - i,
                _ => hi - lo,
            } as i64;
            if let Some(r) = hit {
                return Ok(r);
            }
            hi = lo;
            if hi == 0 {
                return Ok(DenseFind::Absent);
            }
            self.poll_before_unit()?;
            match search_store(self.rt(), a) {
                Some(s) => store = s,
                None => return Ok(DenseFind::Stop(hi - 1)),
            }
        }
    }

    /// The ascending loop of [`Cx::dense_index_of`] and [`Cx::dense_includes`] (`includes`).
    fn scan_up(
        &mut self,
        a: u64,
        want: Want,
        includes: bool,
        from: u64,
        to: u64,
    ) -> JsResult<DenseFind> {
        let Some(mut store) = search_store(self.rt(), a) else {
            return Ok(DenseFind::Stop(from));
        };
        call::fast_hit!(11);
        let mut k = from;
        while k < to {
            let end = to.min(k.saturating_add(self.free_units()));
            // The indices `k..at` are done.
            let mut at = k;
            // (up to the next poll: a hole is no stop, `holes_of` said so)
            let mut past = false;
            let hit = loop {
                if at == end {
                    break None;
                }
                match store.find_up(want, at, end, past) {
                    // A hole, or the first index of a run at or past the end of the store.
                    Some(DenseFind::Stop(i)) => {
                        match holes_of(self.rt(), a, want, includes, to - 1) {
                            Holes::Absent if i < u64::from(store.end) => (at, past) = (i + 1, true),
                            Holes::Absent => at = end,
                            Holes::Match => break Some(DenseFind::Found(i)),
                            Holes::Stop => break Some(DenseFind::Stop(i)),
                        }
                    }
                    hit => break hit,
                }
            };
            self.cx.budget -= match hit {
                Some(DenseFind::Found(i)) => i + 1 - k,
                Some(DenseFind::Stop(i)) => i - k,
                _ => end - k,
            } as i64;
            if let Some(r) = hit {
                return Ok(r);
            }
            k = end;
            if k < to {
                self.poll_before_unit()?;
                match search_store(self.rt(), a) {
                    Some(s) => store = s,
                    None => return Ok(DenseFind::Stop(k)),
                }
            }
        }
        Ok(DenseFind::Absent)
    }

    /// The number of indices whose interrupt budget unit leaves the budget above 0 (none when
    /// it is at or below 1): a chunk of a dense loop with no poll in it.
    #[inline(always)]
    fn free_units(&self) -> u64 {
        free_units(self.cx)
    }

    /// Whether a function that takes `n` interrupt units polls nowhere now: then it gives no `Err`.
    #[inline(always)]
    pub fn has_units(&self, n: u64) -> bool {
        n <= self.free_units()
    }

    /// The `length` of the Array `o` if it has a dense store with an element at each index below it. Not a GC
    /// point.
    #[inline(always)]
    pub fn dense_length(&self, o: impl Into<Local<'s>>) -> Option<u64> {
        let a = o.into().bits();
        if !kinds::is_array(a) || !call::human_fast_paths(self.rt()) {
            return None;
        }
        let kind = elements::kind_of(a);
        if kind & elements::kind::HOLEY_BIT != 0 || kind >= elements::kind::DICTIONARY {
            return None;
        }
        let n = object::array_len_dense(a);
        if n == 0 {
            return Some(0);
        }
        let e = object::rd(object::cell(a), obj::ELEMENTS);
        if e == UNDEFINED {
            return None;
        }
        let cap = object::rd_i32(object::cell(e), elems::CAPACITY) as u32;
        (cap >= n).then_some(u64::from(n))
    }

    /// The poll for the next index of a dense loop, whose unit uses the budget up (the budget
    /// is at or below 1, [`Cx::free_units`] is 0): the poll that `Cx::poll_interrupt` makes
    /// for that unit, before the index's step. `Err(Throw)` with the termination pending if the
    /// isolate must stop. The poll sets a new budget, and the index's unit came out of the old
    /// one; the next chunk (or the builtin's spec step at a stop) takes that unit again, so the
    /// new budget gets it back: the count stays one unit per index.
    #[inline(always)]
    fn poll_before_unit(&mut self) -> JsResult<()> {
        poll_before_unit(self.cx)
    }
}

/// [`Cx::free_units`] of the interpreter context.
#[inline(always)]
fn free_units(cx: &interp::Cx) -> u64 {
    (cx.budget - 1).max(0) as u64
}

/// [`Cx::poll_before_unit`] of the interpreter context.
#[cold]
#[inline(never)]
fn poll_before_unit(cx: &mut interp::Cx) -> JsResult<()> {
    cx.budget -= 1;
    debug_assert!(cx.budget <= 0);
    if interp::slow::interrupt(cx, core::ptr::null_mut()) == 0 {
        return Err(Throw);
    }
    cx.budget += 1;
    Ok(())
}

/// The dense store of `a` for a read-only loop: an Array with a dense kind (any integrity
/// level: its elements are data properties too), while the human fast paths are on. Read at
/// the start (the caller counts the FASTDIFF hit) and again after each poll.
fn search_store(rt: &Runtime, a: u64) -> Option<Store> {
    if !call::human_fast_paths(rt) || !kinds::is_array(a) {
        return None;
    }
    Store::of(a)
}

/// The element words of the Array `a` at each index below its length, and true if they are raw doubles (a hole is
/// `delems::HOLE` then, else [`HOLE`]). `None`: a dense store does not have them all. For the leaf forms, which read
/// them before anything else runs. Not a GC point.
#[inline(always)]
pub(crate) fn words_of<'a>(a: u64) -> Option<(&'a [Slot], bool)> {
    let s = Store::of(a)?;
    (s.end == object::array_len(a)).then(|| (s.words(0, s.end), s.doubles))
}

/// The most elements that [`find_in_short`] looks at: it has no poll.
const SHORT: u64 = 256;

/// The longest text that [`find_in_short`] looks for.
const SHORT_TEXT: usize = 64;

/// The index of the first element of the Array `a` that is equal to `v` (`includes`: by SameValueZero,
/// else by IsStrictlyEqual), `Some(None)` if there is none. `None`: the builtin runs its steps (`a` is
/// no dense Array of at most [`SHORT`] elements, a prototype may have the index of a hole, `v` is a long
/// string, or a poll is due). One interrupt budget unit per index, as
/// [`Cx::dense_index_of`]. For the leaf forms. Not a GC point, no JS.
#[inline(always)]
pub(crate) fn find_in_short(
    cx: &mut interp::Cx,
    a: u64,
    v: u64,
    includes: bool,
) -> Option<Option<u64>> {
    if cx.budget <= SHORT as i64 {
        return None;
    }
    let hit = short_hit(cx.rt(), a, v, includes)?;
    cx.budget -= match hit {
        Some(at) => at + 1,
        None => u64::from(object::array_len_dense(a)),
    } as i64;
    Some(hit)
}

/// The search of [`find_in_short`].
#[inline(never)]
fn short_hit(rt: &Runtime, a: u64, v: u64, includes: bool) -> Option<Option<u64>> {
    // Fast path for the common case: PACKED_INT32 Array + int32 search value.
    // Avoids `Store::of`, `Want::of` (`int32 -> f64 -> int32`), hole checks, and `holes_of`.
    if call::human_fast_paths(rt)
        && kinds::is_array(a)
        && elements::kind_of(a) == elements::kind::PACKED_INT32
        && crate::runtime::val(v).is_int32()
    {
        let len = object::array_len_dense(a);
        if len == 0 {
            return Some(None);
        }
        if u64::from(len) <= SHORT {
            let e = object::rd(object::cell(a), obj::ELEMENTS);
            if e != UNDEFINED {
                let cell = object::cell(e);
                let cap = object::rd_i32(cell, elems::CAPACITY) as u32;
                if cap >= len {
                    // SAFETY: `cell` is a live ELEMENTS cell of a PACKED_INT32 array with
                    // `len <= cap`.
                    let words = unsafe { cell.slots(elems::DATA, len as usize) };
                    return Some(scan::first_of(words, [v]).map(|i| i as u64));
                }
            }
        }
    }
    let store = search_store(rt, a)?;
    let len = u64::from(object::array_len_dense(a));
    // (the compares of a long text can take long)
    if len > SHORT || kinds::is_string(v) && string::str_len(v) > SHORT_TEXT {
        return None;
    }
    let want = Want::of(v, includes);
    let mut hit = store.find_up(want, 0, len, false);
    if let Some(DenseFind::Stop(at)) = hit {
        match holes_of(rt, a, want, includes, len - 1) {
            Holes::Stop => return None,
            Holes::Match => return Some(Some(at)),
            Holes::Absent => hit = store.find_up(want, at, len, true),
        }
    }
    match hit {
        None => Some(None),
        Some(DenseFind::Found(at)) => Some(Some(at)),
        Some(_) => None,
    }
}

/// The Numbers of the dense Array `a` from the index `from` on into the front of `out`: the count up to the
/// first element that is no Number, a hole or the end. For `Cx::typed_store_numbers`. Not a GC point, no JS.
pub(crate) fn numbers(rt: &Runtime, a: u64, from: u64, out: &mut [f64]) -> usize {
    let Some(store) = search_store(rt, a) else {
        return 0;
    };
    let to = u64::from(store.end).min(from.saturating_add(out.len() as u64));
    if from >= to {
        return 0;
    }
    let words = store.words(from as u32, (to - from) as u32);
    let mut n = 0;
    for (o, w) in out.iter_mut().zip(words) {
        let w = w.bits();
        if store.doubles {
            if w == delems::HOLE {
                break;
            }
            *o = f64::from_bits(w);
        } else {
            let Some(x) = crate::conv::as_number(w) else {
                break;
            };
            *o = x;
        }
        n += 1;
    }
    n
}

/// What an index with no element is for a search loop ([`holes_of`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holes {
    /// A prototype may have the index: the loop stops there.
    Stop,
    /// No object has it, and the loop goes on: HasProperty is false, or (`includes`) Get is
    /// undefined and the search value is another one.
    Absent,
    /// `includes` of undefined: Get is undefined, a match.
    Match,
}

/// What a hole of the Array `a`, or an index at or past its `length`, is for the search of
/// `want`. `last`: the highest index of the loop (one past 2^32 - 2 is no array index, and the
/// test of the prototypes says nothing about it). The test is that of
/// `property::find_index`, so it holds up to the next poll. Not a GC point.
fn holes_of(rt: &Runtime, a: u64, want: Want, includes: bool, last: u64) -> Holes {
    if last >= u64::from(u32::MAX) {
        return Holes::Stop;
    }
    if shape::proto_index_keys(rt) {
        let p = object::proto_of(a);
        if p != NULL && !shape::read_ends_at(rt, p) {
            return Holes::Stop;
        }
    }
    if includes && matches!(want, Want::Bits(UNDEFINED)) {
        Holes::Match
    } else {
        Holes::Absent
    }
}

/// The dense store of `a` if [`Cx::dense_shift`] can take it: each guard of the module docs
/// except the hole guard (`Store::movable`, per chunk). Read at the start and again after each
/// poll.
fn shift_store(rt: &Runtime, a: u64) -> Option<Store> {
    if !call::human_fast_paths(rt)
        || !kinds::is_array(a)
        || shape::is_prototype_object(a)
        || !shape::is_extensible(shape::shape_of(a))
        || !elements::length_writable(a)
    {
        return None;
    }
    Store::of(a)
}

/// Tests: the element words that the hole guard ([`Store::full`]) asked about on this thread.
#[cfg(test)]
mod guard {
    thread_local! {
        pub(super) static WORDS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
    }
}

/// The dense store of an Array, read once: no JS runs and nothing allocates while a fast path
/// holds it, so its cell, form and bound stay valid up to the next interrupt poll (after which
/// the fast path reads it again).
#[derive(Clone, Copy)]
struct Store {
    /// The elements cell (an ELEMENTS or ELEMENTS_DOUBLE cell); unread when `end` is 0.
    cell: CellPtr,
    /// The cell holds raw f64 words (the DOUBLE kinds), not Values.
    doubles: bool,
    /// The kind is packed (H18): each index below `end` holds an element.
    packed: bool,
    /// The kind is one of int32 Values (and holes): no word is a cell.
    ints: bool,
    /// min(`length`, capacity): an index at or past it has no element.
    end: u32,
}

impl Store {
    /// The dense store of the Array `a` if its kind is dense (0-5): its cell and the bound
    /// below which an index can hold an element. `None` for DICTIONARY. Not a GC point.
    fn of(a: u64) -> Option<Store> {
        debug_assert!(kinds::is_array(a));
        let kind = elements::kind_of(a);
        match elements::storage(kind) {
            Some(elements::Storage::Values | elements::Storage::Doubles) => {}
            _ => return None,
        }
        let packed = kind & elements::kind::HOLEY_BIT == 0;
        let ints = kind & !elements::kind::HOLEY_BIT == elements::kind::PACKED_INT32;
        let e = object::rd(object::cell(a), obj::ELEMENTS);
        if e == UNDEFINED {
            // No cell: every index is a hole (or the Array is empty). The cell field of a
            // Store with `end` 0 is never read; the Array's own cell stands in.
            return Some(Store {
                cell: object::cell(a),
                doubles: false,
                packed,
                ints,
                end: 0,
            });
        }
        let cell = object::cell(e);
        // The cell's kind is its storage form (H18 Rules), as `object::element_at` reads it.
        // SAFETY: `cell` is live (crate invariant).
        let doubles = unsafe { cell.header() }.kind() == kinds::ELEMENTS_DOUBLE.get();
        let cap = object::rd_i32(cell, elems::CAPACITY) as u32;
        Some(Store {
            cell,
            doubles,
            packed,
            ints,
            end: object::array_len(a).min(cap),
        })
    }

    /// Element `i` as a Value, or `None` for a hole or an index at or past `end`.
    #[inline(always)]
    fn at(&self, i: u32) -> Option<u64> {
        if i >= self.end {
            return None;
        }
        if self.doubles {
            self.at_form::<true>(i)
        } else {
            self.at_form::<false>(i)
        }
    }

    /// [`Store::at`] for an index below `end` of a store of the form `DOUBLES`.
    #[inline(always)]
    fn at_form<const DOUBLES: bool>(&self, i: u32) -> Option<u64> {
        debug_assert!(i < self.end && DOUBLES == self.doubles);
        const _: () = assert!(elems::DATA == delems::DATA);
        let off = elems::DATA + 8 * i as usize;
        if DOUBLES {
            let bits = object::raw_get(self.cell, off);
            (bits != delems::HOLE).then(|| object::double_value(bits))
        } else {
            let v = object::rd(self.cell, off);
            (v != HOLE).then_some(v)
        }
    }

    /// The first index of `from..to`, ascending, whose element matches `want`
    /// ([`DenseFind::Found`]) or that holds no element ([`DenseFind::Stop`]); `None` if each
    /// one holds an element that does not match. `past`: an index with no element is no stop.
    #[inline(always)]
    fn find_up(&self, want: Want, from: u64, to: u64, past: bool) -> Option<DenseFind> {
        let stop = to.min(u64::from(self.end));
        if from < stop {
            let words = self.words(from as u32, (stop - from) as u32);
            if past {
                let at = self.first_past(want, words)?;
                return Some(DenseFind::Found(from + at as u64));
            }
            if let Some(i) = self.first(want, words) {
                return Some(self.answer(words, i, from + i as u64));
            }
        }
        // An index at or past the end of the store has no element.
        (stop < to && !past).then_some(DenseFind::Stop(from.max(stop)))
    }

    /// [`Store::find_up`] over `lo..hi`, descending (from `hi - 1` down to `lo`).
    fn find_down(&self, want: Want, lo: u64, hi: u64, past: bool) -> Option<DenseFind> {
        if hi > u64::from(self.end) {
            return Some(DenseFind::Stop(hi - 1));
        }
        let words = self.words(lo as u32, (hi - lo) as u32);
        if past {
            let at = self.last_past(want, words)?;
            return Some(DenseFind::Found(lo + at as u64));
        }
        let i = self.last(want, words)?;
        Some(self.answer(words, i, lo + i as u64))
    }

    /// The answer for word `i` of `words`, which is the element (or the hole) of index `k`: a
    /// scan stops at a match or at a hole.
    #[inline(always)]
    fn answer(&self, words: &[Slot], i: usize, k: u64) -> DenseFind {
        if words[i].bits() == self.hole() {
            DenseFind::Stop(k)
        } else {
            DenseFind::Found(k)
        }
    }

    /// The word of a hole in this store.
    #[inline(always)]
    fn hole(&self) -> u64 {
        if self.doubles { delems::HOLE } else { HOLE }
    }

    /// The first of `words` (words of this store) that is a hole or matches `want`.
    #[inline(always)]
    fn first(&self, want: Want, words: &[Slot]) -> Option<usize> {
        let hole = self.hole();
        match self.look(want) {
            Look::None if self.packed => None,
            Look::One(a) if self.packed => scan::first_of(words, [a]),
            Look::Two(a, b) if self.packed => scan::first_of(words, [a, b]),
            Look::Three(a, b, c) if self.packed => scan::first_of(words, [a, b, c]),
            Look::None => scan::first_of(words, [hole]),
            Look::One(a) => scan::first_of(words, [a, hole]),
            Look::Two(a, b) => scan::first_of(words, [a, b, hole]),
            Look::Three(a, b, c) => scan::first_of(words, [a, b, c, hole]),
            Look::Text(t) => text_place(words, t, !self.packed, false),
        }
    }

    /// The first of `words` (words of this store) that matches `want`; a hole is no match.
    fn first_past(&self, want: Want, words: &[Slot]) -> Option<usize> {
        match self.look(want) {
            Look::None => None,
            Look::One(a) => scan::first_of(words, [a]),
            Look::Two(a, b) => scan::first_of(words, [a, b]),
            Look::Three(a, b, c) => scan::first_of(words, [a, b, c]),
            Look::Text(t) => text_place(words, t, false, false),
        }
    }

    /// [`Store::first_past`] from the end.
    fn last_past(&self, want: Want, words: &[Slot]) -> Option<usize> {
        match self.look(want) {
            Look::None => None,
            Look::One(a) => scan::last_of(words, [a]),
            Look::Two(a, b) => scan::last_of(words, [a, b]),
            Look::Three(a, b, c) => scan::last_of(words, [a, b, c]),
            Look::Text(t) => text_place(words, t, false, true),
        }
    }

    /// [`Store::first`] from the end: the last of `words`.
    fn last(&self, want: Want, words: &[Slot]) -> Option<usize> {
        let hole = self.hole();
        match self.look(want) {
            Look::None if self.packed => None,
            Look::One(a) if self.packed => scan::last_of(words, [a]),
            Look::Two(a, b) if self.packed => scan::last_of(words, [a, b]),
            Look::Three(a, b, c) if self.packed => scan::last_of(words, [a, b, c]),
            Look::None => scan::last_of(words, [hole]),
            Look::One(a) => scan::last_of(words, [a, hole]),
            Look::Two(a, b) => scan::last_of(words, [a, b, hole]),
            Look::Three(a, b, c) => scan::last_of(words, [a, b, c, hole]),
            Look::Text(t) => text_place(words, t, !self.packed, true),
        }
    }

    /// The words of this store that match `want`. A number has one word per form: an int32
    /// Value and a double Value of an equal number are equal (`5` and a double 5.0), and so are
    /// +0 and -0; the VM has one NaN word (`Value::double`, `object::double_bits`). A DOUBLE
    /// store holds the raw f64 of numbers only.
    #[inline(always)]
    fn look(&self, want: Want) -> Look {
        match want {
            Want::Bits(_) | Want::Other(_) if self.doubles || self.ints => Look::None,
            Want::Number { x, .. } if self.ints => {
                let v = Value::number(if x == 0.0 { 0.0 } else { x });
                if v.is_int32() {
                    Look::One(v.to_bits())
                } else {
                    Look::None
                }
            }
            Want::Bits(b) => Look::One(b),
            Want::Other(t) => Look::Text(t),
            Want::Number { x, nan } if x.is_nan() => match (nan, self.doubles) {
                (false, _) => Look::None, // IsStrictlyEqual: NaN equals nothing
                (true, true) => Look::One(delems::CANONICAL_NAN),
                (true, false) => Look::One(Value::double(x).to_bits()),
            },
            Want::Number { x, .. } => {
                let zero = x == 0.0;
                if self.doubles {
                    if zero {
                        Look::Two(0.0f64.to_bits(), (-0.0f64).to_bits())
                    } else {
                        Look::One(x.to_bits())
                    }
                } else if zero {
                    Look::Three(
                        int32_bits(0),
                        Value::double(0.0).to_bits(),
                        Value::double(-0.0).to_bits(),
                    )
                } else {
                    let double = Value::double(x).to_bits();
                    let least = Value::number(x).to_bits();
                    if least == double {
                        Look::One(double)
                    } else {
                        Look::Two(least, double)
                    }
                }
            }
        }
    }

    /// The check of a chunk of step 6 of `shift`, the indices k of `from..to` (`from` at least
    /// 1), before its move: the first index of them that holds no element (a hole, or at or
    /// past `end`), else `to`. Step 6 for each index below it reads and writes own elements,
    /// so [`Store::move_words`] moves them; HasProperty of the index it gives reads the
    /// prototype chain. With `target` (after a poll): `from` if index `from - 1`, the first
    /// index the move writes, holds no element (the Set of a hole reads the prototype chain;
    /// each later index the move writes is one this checks). `holes`: a hole of the store moves as a
    /// hole ([`Store::passes_holes`]), so only its end counts.
    fn movable(&self, from: u32, to: u32, target: bool, holes: bool) -> u32 {
        if holes {
            return to.min(self.end).max(from);
        }
        if target && self.at(from - 1).is_none() {
            return from;
        }
        // At or past `end` no index holds an element (a cut of `length` at a poll can put
        // `end` below `from`: then `from`).
        let stop = to.min(self.end).max(from);
        from + self.full(from, stop - from)
    }

    /// Whether the elements below `len` of this store of `a` move with no look at holes: the kind has
    /// none, or no prototype has an index key ([`holes_of`]): then HasProperty of a hole is false, so the
    /// spec steps delete the target, and the Set of a hole finds no setter. Holds up to the next poll.
    #[inline(always)]
    fn passes_holes(&self, rt: &Runtime, a: u64, len: u32) -> bool {
        self.packed || holes_of(rt, a, Want::Bits(NULL), false, u64::from(len)) == Holes::Absent
    }

    /// How many of the `n` elements from `from` on come before the first hole (`from + n` at
    /// most `end`; with `n` 0 it reads nothing). A packed kind has none.
    fn full(&self, from: u32, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        #[cfg(test)]
        guard::WORDS.set(guard::WORDS.get() + u64::from(n));
        if self.packed {
            debug_assert!((from..from + n).all(|i| self.at(i).is_some()));
            return n;
        }
        let hole = scan::first_of(self.words(from, n), [self.hole()]);
        hole.map_or(n, |i| i as u32)
    }

    /// Copies the words of the `n` elements from `from` on to the elements from `to` on, in the
    /// same store: the result is that of a copy through a buffer (the two ranges can overlap).
    /// Both ranges are inside the capacity.
    ///
    /// The barrier (H11) is one test for all words (`Heap::note_moved`): the words are of this cell
    /// already, so a small host has nothing to log, and in a large one the dirty cards go with the
    /// words. Only next to a marker (S2b) each word goes through `object::wr`. Not a GC point.
    #[inline(always)]
    fn move_words(&self, rt: &Runtime, from: u32, to: u32, n: u32) {
        let at = |i: usize| elems::DATA + 8 * i;
        let (from, to, n) = (from as usize, to as usize, n as usize);
        assert!(from.max(to) + n <= self.capacity() as usize);
        if self.doubles {
            // SAFETY: both ranges are data words inside the capacity (asserted above) of the
            // live DOUBLE cell; its words are raw f64 bits that the GC never reads.
            unsafe { move_block(self.cell, at(from), at(to), n, true) };
            return;
        }
        let threshold = rt.heap.barrier().threshold();
        // Vectorized word move is sound when no concurrent marker is running (`threshold < MARKING`,
        // i.e., S0/S1 stop-the-world GC); under S2b concurrent marking, fall back to pure Relaxed
        // AtomicU64 accesses (H11).
        let simd = threshold < ep9_heap::threshold::MARKING;
        if self.ints {
            // Fast path: int32-only stores hold no heap pointers, so no write barrier can fire.
            // SAFETY: both ranges are data words inside the capacity of the live ELEMENTS cell.
            unsafe { move_block(self.cell, at(from), at(to), n, simd) };
            return;
        }
        if !simd {
            let word = |i: usize| {
                let v = object::rd(self.cell, at(from + i));
                object::wr(&rt.heap, self.cell, at(to + i), v);
            };
            if to <= from {
                (0..n).for_each(word);
            } else {
                (0..n).rev().for_each(word);
            }
            return;
        }
        // SAFETY: both ranges are data words inside the capacity (asserted above) of the live
        // ELEMENTS cell. The words are Values of this cell, and no marker runs (`simd`): the logs of
        // the move are those of `note_moved`.
        unsafe {
            rt.heap.note_moved(self.cell, at(from), at(to), 8 * n);
            move_block(self.cell, at(from), at(to), n, true);
        }
    }

    /// Copies `n` Values of another ELEMENTS cell `src`, from its element `from` on, to the elements from `to`
    /// on. Both ranges are inside the capacities. The barrier (H11) is one test for all words
    /// (`Heap::note_copied`): an old small host goes in its list once, an old large one gets a dirty card per
    /// 512 bytes. Not a GC point.
    fn copy_words(&self, rt: &Runtime, to: u32, src: CellPtr, from: u32, n: u32) {
        let at = |i: usize| elems::DATA + 8 * i;
        let (to, from, n) = (to as usize, from as usize, n as usize);
        assert!(!self.doubles && src != self.cell && to + n <= self.capacity() as usize);
        assert!(from + n <= object::rd_i32(src, elems::CAPACITY) as usize);
        if !rt.heap.moves_in_blocks() {
            for i in 0..n {
                let v = object::rd(src, at(from + i));
                object::wr(&rt.heap, self.cell, at(to + i), v);
            }
            return;
        }
        // SAFETY: both ranges are inside live cells that are not the same (asserted above), and no marker runs
        // next to this thread: the logs of the copy are those of `note_copied`.
        unsafe {
            rt.heap.note_copied(self.cell, at(to), 8 * n);
            copy_block((src, at(from)), (self.cell, at(to)), n);
        }
    }

    /// Writes a hole into the elements `from..to`, inside the capacity. A hole is no cell: no
    /// barrier (E1). Not a GC point.
    #[inline(always)]
    fn clear(&self, _rt: &Runtime, from: u32, to: u32) {
        debug_assert!(to <= self.capacity());
        for i in from..to {
            let off = elems::DATA + 8 * i as usize;
            if self.doubles {
                object::raw_set(self.cell, off, delems::HOLE);
            } else {
                // SAFETY: `HOLE` is not a cell (E1: no barrier) and `i < to <= capacity`.
                unsafe { store_non_cell(self.cell, off, HOLE) };
            }
        }
    }

    /// Writes the Value `v` as element `i`, inside the capacity; the kind takes it. Not a GC
    /// point.
    #[inline(always)]
    fn put(&self, rt: &Runtime, i: u32, v: u64) {
        let off = elems::DATA + 8 * i as usize;
        if self.doubles {
            object::raw_set(self.cell, off, object::double_bits(v));
        } else if self.ints {
            // SAFETY: `self.ints` holds only int32 values (E1: not a cell, no barrier), and `i`
            // is inside the capacity.
            unsafe { store_non_cell(self.cell, off, v) };
        } else {
            object::wr(&rt.heap, self.cell, off, v);
        }
    }
}

/// Stores a non-cell Value `v` (e.g. int32 or `HOLE`) into a live cell's slot at `off` with a
/// Relaxed atomic store, skipping the write barrier (H11 rule E1).
///
/// # Safety
/// `c` is a live cell, `off` is an 8-byte aligned Value slot inside `c`, and `v` is not a heap
/// cell (`!kinds::is_cell_bits(v)`).
#[inline(always)]
unsafe fn store_non_cell(c: CellPtr, off: usize, v: u64) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    debug_assert!(!kinds::is_cell_bits(v));
    // SAFETY: caller contract.
    unsafe { (*c.field::<AtomicU64>(off)).store(v, Relaxed) };
}

/// Shortest word run that dispatches to a SIMD word-copy body (`scan::copy_disjoint` /
/// `move_overlap` / `copy_rev`): shorter runs stay inline without the feature-table load.
const SIMD_WORDS: usize = 8;

/// Copies `n` words of the cell `src.0` from byte `src.1` on to the distinct cell `dst.0` from
/// byte `dst.1` on, with no barrier. Uses the detected SIMD body (`scan::copy_disjoint`) for runs
/// longer than [`SIMD_WORDS`] into a brand-new unpublished cell. Not a GC point.
///
/// # Safety
/// Both ranges are inside distinct live cells, no word of them needs a barrier, and no concurrent
/// marker accesses `dst` (`dst` is a brand-new unpublished cell or the GC threshold is below
/// `MARKING`).
#[inline(always)]
unsafe fn copy_block(src: (CellPtr, usize), dst: (CellPtr, usize), n: usize) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    if n == 0 {
        return;
    }
    // SAFETY: both offsets are inside distinct live cells (`n > 0`).
    let (src, dst) = unsafe {
        (
            src.0.field::<AtomicU64>(src.1),
            dst.0.field::<AtomicU64>(dst.1),
        )
    };
    if n > SIMD_WORDS {
        // SAFETY: caller contract.
        return unsafe { scan::copy_disjoint(src, dst, n) };
    }
    // SAFETY: `i < n` lies inside the ranges of the live cells (caller contract).
    let get = |i: usize| unsafe { (*src.add(i)).load(Relaxed) };
    // SAFETY: as above.
    let set = |i: usize, w: u64| unsafe { (*dst.add(i)).store(w, Relaxed) };
    let whole = n & !3;
    let mut i = 0;
    while i < whole {
        let w = (get(i), get(i + 1), get(i + 2), get(i + 3));
        set(i, w.0);
        set(i + 1, w.1);
        set(i + 2, w.2);
        set(i + 3, w.3);
        i += 4;
    }
    while i < n {
        set(i, get(i));
        i += 1;
    }
}

/// Copies `n` words from `src` to `dst` in reverse order (`dst[k] = src[n - 1 - k]`), with no
/// barrier. Uses the detected SIMD reverse body (`scan::copy_rev`) for runs longer than
/// [`SIMD_WORDS`]. Not a GC point.
///
/// # Safety
/// Both ranges of `n` words are inside distinct live cells, no word needs a barrier, and `dst` is
/// a brand-new unpublished cell.
#[inline(always)]
unsafe fn copy_reverse(src: (CellPtr, usize), dst: (CellPtr, usize), n: usize) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    if n == 0 {
        return;
    }
    // SAFETY: both offsets are inside distinct live cells (`n > 0`).
    let (src, dst) = unsafe {
        (
            src.0.field::<AtomicU64>(src.1),
            dst.0.field::<AtomicU64>(dst.1),
        )
    };
    if n > SIMD_WORDS {
        // SAFETY: caller contract.
        return unsafe { scan::copy_rev(src, dst, n) };
    }
    for i in 0..n {
        // SAFETY: `i` and `n - 1 - i` lie inside the `n`-word ranges.
        unsafe { (*dst.add(i)).store((*src.add(n - 1 - i)).load(Relaxed), Relaxed) };
    }
}

/// [`copy_block`] of raw doubles, which the GC never reads, from one ELEMENTS_DOUBLE cell into another one,
/// with one copy of the bytes for a long run. (Values go word by word: H11, a field that the GC can see.)
///
/// # Safety
/// As [`copy_block`]; the cells are not the same.
#[inline(always)]
unsafe fn copy_doubles(src: (CellPtr, usize), dst: (CellPtr, usize), n: usize) {
    if n <= 16 {
        // SAFETY: caller contract.
        return unsafe { copy_block(src, dst, n) };
    }
    // SAFETY: caller contract: `n` words inside each of two live cells that are not the same.
    unsafe {
        crate::block::copy(src.0.field::<u8>(src.1), dst.0.field::<u8>(dst.1), 8 * n);
    }
}

/// A new ELEMENTS cell with the first `n` Values of the ELEMENTS cell `from`. GC point: `from` lives in a Rust
/// local (CSS).
#[inline]
pub(crate) fn elements_copy(rt: &Runtime, from: u64, n: usize) -> u64 {
    let src = object::cell(from);
    assert!(n <= object::rd_i32(src, elems::CAPACITY) as usize);
    let c = rt.alloc(kinds::ELEMENTS, elems::DATA + 8 * n);
    object::init(c, elems::CAPACITY, int32_bits(n as i32));
    // SAFETY: `n` words are inside `src` (the assert) and inside the new cell `c`, the newest one: no GC point
    // since its allocation, and it takes no barrier (E2).
    unsafe { copy_block((src, elems::DATA), (c, elems::DATA), n) };
    c.to_value().to_bits()
}

/// Copies `n` words of the cell `c` from byte `from` to byte `to`, with the result of a copy
/// through a buffer: ascending if `to` is below `from`, else descending (`scan::move_overlap`). Not
/// a GC point.
///
/// # Safety
/// Both ranges are inside the live cell `c`, and no word of them needs a barrier. When `simd` is
/// true, no concurrent marker reads `c`.
#[inline(always)]
unsafe fn move_block(c: CellPtr, from: usize, to: usize, n: usize, simd: bool) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    if n == 0 || to == from {
        return;
    }
    // SAFETY: both offsets are inside the live cell (the contract, with `n` above 0).
    let (src, dst) = unsafe { (c.field::<AtomicU64>(from), c.field::<AtomicU64>(to)) };
    if simd && n > SIMD_WORDS {
        // SAFETY: caller contract; no concurrent marker reads `c`.
        return unsafe { scan::move_overlap(src, dst, n) };
    }
    if to < from {
        if n > words::LONG {
            // SAFETY: caller contract, and `to` is below `from`.
            return unsafe { words::up(src, dst, n) };
        }
        // SAFETY: each `i < n` lies inside the live cell (caller contract).
        let get = |i: usize| unsafe { (*src.add(i)).load(Relaxed) };
        // SAFETY: as above.
        let set = |i: usize, w: u64| unsafe { (*dst.add(i)).store(w, Relaxed) };
        let whole = n & !3;
        let mut i = 0;
        while i < whole {
            let w = (get(i), get(i + 1), get(i + 2), get(i + 3));
            set(i, w.0);
            set(i + 1, w.1);
            set(i + 2, w.2);
            set(i + 3, w.3);
            i += 4;
        }
        while i < n {
            set(i, get(i));
            i += 1;
        }
        return;
    }
    if n > words::LONG {
        // SAFETY: the contract, and `to` is above `from`.
        return unsafe { words::down(src, dst, n) };
    }
    // SAFETY: each `i` below is below `n`, so the word is inside a range of the live cell (the
    // contract). It is 8-byte aligned, and every access of it is a Relaxed atomic.
    let get = |i: usize| unsafe { (*src.add(i)).load(Relaxed) };
    // SAFETY: as above.
    let set = |i: usize, w: u64| unsafe { (*dst.add(i)).store(w, Relaxed) };
    let whole = n & !3;
    for i in (whole..n).rev() {
        set(i, get(i));
    }
    let mut i = whole;
    while i > 0 {
        i -= 4;
        // As in `copy_block`: the loads of a step come first.
        let w = (get(i), get(i + 1), get(i + 2), get(i + 3));
        set(i, w.0);
        set(i + 1, w.1);
        set(i + 2, w.2);
        set(i + 3, w.3);
    }
}

/// Scans `words` for a string equal to `t` (with flat Latin-1 bytes of length `len32`) or `HOLE`
/// (when `HOLE_STOPS`). Checks `SEQ_LATIN1` elements inline with a single header read + atom
/// identity rejection + length + `eq_data` check; falls back to `string::equals(t, v)` for
/// UTF-16/CONS/SLICED/THIN strings.
#[inline(always)]
fn scan_seq_latin1<const HOLE_STOPS: bool, const REV: bool>(
    words: &[Slot],
    t: u64,
    len32: u32,
    t_atom: bool,
    eq_data: impl Fn(CellPtr) -> bool,
) -> Option<usize> {
    let check = |w: &Slot| {
        let v = w.bits();
        if v == t {
            return true;
        }
        if HOLE_STOPS && v == HOLE {
            return true;
        }
        if !kinds::is_cell_bits(v) {
            return false;
        }
        let c = object::cell(v);
        // SAFETY: `v` is a live cell Value (crate invariant).
        let h = unsafe { c.header() };
        let kind = h.kind();
        if kind == kinds::SEQ_LATIN1.get() {
            if t_atom && h.flags() & kinds::FLAG_ATOM != 0 {
                return false;
            }
            // SAFETY: live SEQ_LATIN1 cell stores its u32 code-unit length at `strf::LENGTH`.
            let len_eq = unsafe { c.field::<u32>(string::strf::LENGTH).read() == len32 };
            len_eq && eq_data(c)
        } else if (1..=7).contains(&kind) {
            !(t_atom && h.flags() & kinds::FLAG_ATOM != 0) && string::equals(t, v)
        } else {
            false
        }
    };
    if REV {
        words.iter().rposition(check)
    } else {
        words.iter().position(check)
    }
}

/// Dispatches [`scan_seq_latin1`] on the flat Latin-1 byte length outside the scan loop so each
/// candidate `SEQ_LATIN1` element checks length + tail/head word(s) with no branch on length class.
#[inline(never)]
fn text_place_latin1<const HOLE_STOPS: bool, const REV: bool>(
    words: &[Slot],
    t: u64,
    bytes: &[u8],
) -> Option<usize> {
    use string::strf::DATA;
    let len = bytes.len();
    let len32 = len as u32;
    let t_atom = string::is_atom(t);
    match len {
        0 => scan_seq_latin1::<HOLE_STOPS, REV>(words, t, 0, t_atom, |_| true),
        1 => {
            let want0 = bytes[0];
            scan_seq_latin1::<HOLE_STOPS, REV>(words, t, 1, t_atom, |c| {
                // SAFETY: live SEQ_LATIN1 cell with length 1 has byte 0 at `DATA`.
                unsafe { c.field::<u8>(DATA).read() == want0 }
            })
        }
        2..=3 => {
            let want_head = u16::from_ne_bytes([bytes[0], bytes[1]]);
            let last_off = len - 1;
            let want_last = bytes[last_off];
            scan_seq_latin1::<HOLE_STOPS, REV>(words, t, len32, t_atom, |c| {
                // SAFETY: live SEQ_LATIN1 cell with length `len` (2 or 3) covers `[0..2)` and `last_off`.
                unsafe {
                    c.field::<u8>(DATA + last_off).read() == want_last
                        && c.field::<u16>(DATA).read_unaligned() == want_head
                }
            })
        }
        4..=8 => {
            let tail_off = len - 4;
            let want_tail = u32::from_ne_bytes([
                bytes[tail_off],
                bytes[tail_off + 1],
                bytes[tail_off + 2],
                bytes[tail_off + 3],
            ]);
            let want_head = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            scan_seq_latin1::<HOLE_STOPS, REV>(words, t, len32, t_atom, |c| {
                // SAFETY: live SEQ_LATIN1 cell with length `len` in 4..=8 covers `[0..4)` and
                // `[tail_off..len)`, which together cover every byte of `0..len`.
                unsafe {
                    c.field::<u32>(DATA + tail_off).read_unaligned() == want_tail
                        && c.field::<u32>(DATA).read_unaligned() == want_head
                }
            })
        }
        9..=16 => {
            let tail_off = len - 8;
            let want_tail = u64::from_ne_bytes(bytes[tail_off..len].try_into().expect("8 bytes"));
            let want_head = u64::from_ne_bytes(bytes[0..8].try_into().expect("8 bytes"));
            scan_seq_latin1::<HOLE_STOPS, REV>(words, t, len32, t_atom, |c| {
                // SAFETY: live SEQ_LATIN1 cell with length `len` in 9..=16 covers `[0..8)` and
                // `[tail_off..len)`, which together cover every byte of `0..len`.
                unsafe {
                    c.field::<u64>(DATA + tail_off).read_unaligned() == want_tail
                        && c.field::<u64>(DATA).read_unaligned() == want_head
                }
            })
        }
        _ => {
            let tail_off = len - 8;
            let want_tail = u64::from_ne_bytes(bytes[tail_off..len].try_into().expect("8 bytes"));
            let want_head = u64::from_ne_bytes(bytes[0..8].try_into().expect("8 bytes"));
            let want_mid = &bytes[8..tail_off];
            scan_seq_latin1::<HOLE_STOPS, REV>(words, t, len32, t_atom, |c| {
                // SAFETY: live SEQ_LATIN1 cell with length `len > 16` covers `[0..8)`,
                // `[8..tail_off)`, and `[tail_off..len)`.
                unsafe {
                    c.field::<u64>(DATA + tail_off).read_unaligned() == want_tail
                        && c.field::<u64>(DATA).read_unaligned() == want_head
                        && core::slice::from_raw_parts(c.field::<u8>(DATA + 8), tail_off - 8)
                            == want_mid
                }
            })
        }
    }
}

/// The first (`from_end`: the last) of `words` that is equal (IsStrictlyEqual) to the string or BigInt `t`, or a
/// hole if `hole_stops`. A loop for each of the two types: an element of another type goes after one test.
#[inline(always)]
fn text_place(words: &[Slot], t: u64, hole_stops: bool, from_end: bool) -> Option<usize> {
    #[inline(always)]
    fn place(words: &[Slot], from_end: bool, hit: impl Fn(u64) -> bool) -> Option<usize> {
        if from_end {
            words.iter().rposition(|w| hit(w.bits()))
        } else {
            words.iter().position(|w| hit(w.bits()))
        }
    }
    if object::is_string(t) {
        let t_cmp = string::thin_target(t).unwrap_or(t);
        let latin1: Option<&[u8]> = if kinds::cell_kind(t_cmp) == kinds::SEQ_LATIN1.get() {
            let c = object::cell(t_cmp);
            let len = string::str_len(t_cmp);
            // SAFETY: `c` is a live SEQ_LATIN1 cell holding `len` bytes at `strf::DATA`.
            Some(unsafe { core::slice::from_raw_parts(c.field::<u8>(string::strf::DATA), len) })
        } else if string::is_flat(t_cmp) {
            string::one_byte_cell(t_cmp).map(|(_, b)| b)
        } else {
            None
        };
        if let Some(bytes) = latin1 {
            return match (hole_stops, from_end) {
                (false, false) => text_place_latin1::<false, false>(words, t_cmp, bytes),
                (true, false) => text_place_latin1::<true, false>(words, t_cmp, bytes),
                (false, true) => text_place_latin1::<false, true>(words, t_cmp, bytes),
                (true, true) => text_place_latin1::<true, true>(words, t_cmp, bytes),
            };
        }
        let hole = |v: u64| v == HOLE && hole_stops;
        let wanted = string::Wanted::new(t);
        place(words, from_end, |v| {
            hole(v) || object::is_string(v) && wanted.equals(v)
        })
    } else {
        let hole = |v: u64| v == HOLE && hole_stops;
        place(words, from_end, |v| {
            hole(v) || kinds::is_bigint(v) && (v == t || crate::bigint::equals(t, v))
        })
    }
}

/// The words of a store that a scan looks for ([`Store::look`]).
enum Look {
    /// No word matches.
    None,
    One(u64),
    Two(u64, u64),
    Three(u64, u64, u64),
    /// A string or a BigInt: the text or the value decides, so an equal element can be another
    /// cell.
    Text(u64),
}

/// What a loop compares each element with: the search value, sorted once so that each element
/// takes one compare in the common cases.
#[derive(Clone, Copy)]
enum Want {
    /// An object, a symbol, undefined, null or a boolean: IsStrictlyEqual and SameValueZero
    /// are the same bits (no other Value of these types is equal to it).
    Bits(u64),
    /// A number: an equal number (+0 equals -0); `nan`: NaN matches NaN (SameValueZero; with
    /// IsStrictlyEqual a NaN matches nothing).
    Number { x: f64, nan: bool },
    /// A string or a BigInt: equal text or value ([`text_place`]; allocates nothing).
    /// SameValueZero is IsStrictlyEqual for these.
    Other(u64),
}

impl Want {
    /// The compare of `search`: IsStrictlyEqual, or SameValueZero if `same_value_zero`.
    fn of(search: u64, same_value_zero: bool) -> Want {
        if let Some(x) = conv::as_number(search) {
            Want::Number {
                x,
                nan: same_value_zero && x.is_nan(),
            }
        } else if object::is_string(search) || kinds::is_bigint(search) {
            Want::Other(search)
        } else {
            Want::Bits(search)
        }
    }
}

// ---- R39 ticket A-3 BOUNDARY-VM, form B-1 (H40 hook HH-10 "host fast forms") ----------------

impl<'s> Cx<'s> {
    /// `Set(O, ! ToString(𝔽(from + i)), 𝔽(values[i]), true)` (§7.3.4) for each i of
    /// `0..values.len()`, in order: the result of the loop of [`Cx::set_index`] with `throw`
    /// true over the values (H40 hook HH-10, form B-1). `Err` at the first Set that throws; the
    /// indices before it hold their new values, as in the loop. Each index is a `u64`, as for
    /// `set_index` (past 2^53 - 1 through 𝔽(index)). A run whose last index
    /// (`from + values.len() - 1`) would pass `u64::MAX` has no loop form: a RangeError before
    /// the first write.
    ///
    /// The fast path (FASTDIFF Switch row `array-dense-set`): when `o` is an extensible Array
    /// that is not a prototype, whose dense store (kinds 0-5) holds an element at each index
    /// `from..from + values.len()` (each below `length`), and whose kind takes each value with
    /// no transition, the values go into the store as `object::array_set` writes an existing
    /// element in place (a DOUBLE word, or a Value through the barrier). Each Set is then the
    /// `[[Value]]` change of an own writable data property below `length` (§10.1.9.2 step 2,
    /// §10.4.2.1 with no `length` change): no JS runs; the kind, `length` and allocation site
    /// stay. The guards are read before the first write: a failed one writes nothing and the
    /// loop runs, as with `Cx::set_human_fast_paths(false)`. The fast path allocates nothing;
    /// the loop is a GC point. Neither takes an interrupt budget unit.
    pub fn set_index_numbers(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        from: u64,
        values: &[f64],
    ) -> JsResult<()> {
        if from
            .checked_add((values.len() as u64).saturating_sub(1))
            .is_none()
        {
            return Err(self.throw_range_error("Cx::set_index_numbers: an index past 2^64 - 1"));
        }
        let o = o.into();
        if set_numbers_in_place(self.rt(), o.bits(), from, values) {
            call::fast_hit!(30);
            return Ok(());
        }
        for (i, &d) in (0u64..).zip(values) {
            self.set_index(o, from + i, Local::number(d), true)?;
        }
        Ok(())
    }
}

/// The fast path of [`Cx::set_index_numbers`]: true if it wrote each value, false (nothing
/// written) if a guard of its docs fails. Not a GC point.
fn set_numbers_in_place(rt: &Runtime, a: u64, from: u64, values: &[f64]) -> bool {
    if !call::human_fast_paths(rt)
        || !kinds::is_array(a)
        || shape::is_prototype_object(a)
        || !shape::is_extensible(shape::shape_of(a))
    {
        return false;
    }
    let Some(store) = Store::of(a) else {
        return false;
    };
    // Each index below `end` (min(length, capacity)): no Set adds an element or moves `length`.
    let Ok(lo) = u32::try_from(from) else {
        return false;
    };
    let Some(hi) = u32::try_from(values.len())
        .ok()
        .and_then(|n| lo.checked_add(n))
    else {
        return false;
    };
    if hi > store.end {
        return false;
    }
    // An element at each index (the Set of a hole reads the prototype chain), and a kind that
    // takes each value with no change (`object::array_set`'s `to == from` below `length`).
    let kind = elements::kind_of(a);
    for (i, &d) in (lo..hi).zip(values) {
        if store.at(i).is_none() || elements::join(kind, elements::value_kind(conv::num(d))) != kind
        {
            return false;
        }
    }
    let at = |i: u32| elems::DATA + 8 * i as usize;
    if store.doubles {
        for (i, &d) in (lo..hi).zip(values) {
            object::raw_set(store.cell, at(i), object::double_bits(conv::num(d)));
        }
    } else {
        for (i, &d) in (lo..hi).zip(values) {
            object::wr(&rt.heap, store.cell, at(i), conv::num(d));
        }
    }
    true
}

// ---- ARRAY-DENSE-COPY: the element loops of slice, concat, splice, reverse and `[...x]` --------
//
//   Cx::dense_copy(a, to, o, from, count, room)      the loop that reads o[from + i] and defines
//                                                    a[to + i]: a prefix of it in one block
//     copy_pair   the guards, read at the start and after each poll
//     Store::run  how many elements come before the first hole
//     put_run     kind of `a` -> join with the values, room in its store, the words, `length`
//   Cx::dense_reverse(o, len)                        steps 5.a-5.l of reverse, a prefix
//   Cx::array_length, Cx::array_species_is_intrinsic, Cx::new_array_of_length: the steps around
//   the loops, with no property read by name
//
// | Rule | Why the result is that of the spec loop |
// |---|---|
// | the source is an Array with a dense store | each element is an own data property: HasProperty and Get of it run no JS |
// | the copy stops at the first hole | HasProperty of a hole reads the prototype chain; the caller runs the spec steps for that index |
// | the target is another Array, extensible, no prototype, no level, a dense kind | CreateDataProperty of an index makes or replaces a {w, e, c} element and calls no setter |
// | `to` is at most the target's `length` | the kind stays as packed as in the spec loop (`object::array_set`) |
// | the new kind is the join with the kinds of the copied values, not with the source's kind | `object::array_set` joins value by value |
// | one interrupt budget unit per element, the poll at the spec loop's index | as the other dense loops (module docs) |

/// Whether `len` elements are past the dense limit of the Array `a`, whose store stays as holey as it
/// is.
fn is_past_limit(a: u64, len: u64) -> bool {
    object::is_past_dense_limit(a, len, elements::is_holey(elements::kind_of(a)))
}

/// The two stores of a copy, read together: the source `o` and the guards of the target `a`
/// (the table above). `None`: the caller runs the spec steps.
fn copy_pair(rt: &Runtime, a: u64, to: u64, o: u64, count: u64) -> Option<Store> {
    let src = search_store(rt, o)?;
    if a == o
        || !kinds::is_array(a)
        || shape::is_prototype_object(a)
        || !shape::is_extensible(shape::shape_of(a))
    {
        return None;
    }
    let dst = Store::of(a)?;
    // At most `length`, near the store (`object::array_set` moves a far index to DICTIONARY),
    // and below the dense limit to the end.
    let near = u64::from(dst.capacity()) + u64::from(elements::ARRAY_GAP);
    let fits = to
        .checked_add(count)
        .is_some_and(|end| !is_past_limit(a, end));
    (to <= u64::from(object::array_len(a)) && to < near && fits).then_some(src)
}

/// The words of a store that [`put_run`] reads: a view with no hole.
impl Store {
    /// The capacity of the cell (0 with no cell).
    fn capacity(&self) -> u32 {
        // SAFETY: `cell` is live (crate invariant).
        match unsafe { self.cell.header() }.kind() {
            k if k == kinds::ARRAY.get() => 0,
            _ => object::rd_i32(self.cell, elems::CAPACITY) as u32,
        }
    }

    /// The elements `from..` of at most `max` indices that come before the first hole (or the
    /// end of the store).
    fn run(&self, from: u64, max: u64) -> u32 {
        let end = from.saturating_add(max).min(u64::from(self.end)) as u32;
        let Some(n) = u32::try_from(from).ok().and_then(|f| end.checked_sub(f)) else {
            return 0;
        };
        if n == 0 { 0 } else { self.full(from as u32, n) }
    }

    /// The `n` words from element `from` on (`from + n` at most `end`): Values, or raw f64 bits.
    #[inline(always)]
    fn words<'a>(&self, from: u32, n: u32) -> &'a [Slot] {
        assert!(from.checked_add(n).is_some_and(|end| end <= self.end));
        const _: () = assert!(elems::DATA == delems::DATA);
        // SAFETY: the cell is live (crate invariant) and the words are inside its capacity. A
        // DOUBLE word is a plain u64 there: `Slot::bits` reads it and never makes a Value.
        unsafe { self.cell.slots(elems::DATA + 8 * from as usize, n as usize) }
    }

    /// `have` made general enough for the `n` elements from `from` on, value by value.
    fn kind_with(&self, from: u32, n: u32, have: u8) -> u8 {
        let holey = have & elements::kind::HOLEY_BIT;
        let base = have & !elements::kind::HOLEY_BIT;
        if base == elements::kind::PACKED_ELEMENTS {
            return have;
        }
        let words = self.words(from, n);
        let need = if self.doubles {
            let int = |w: &Slot| conv_is_int32(object::double_value(w.bits()));
            if base == elements::kind::PACKED_DOUBLE || words.iter().all(int) {
                base
            } else {
                elements::kind::PACKED_DOUBLE
            }
        } else {
            let mut k = base;
            for w in words {
                k = elements::join(k, elements::value_kind(w.bits()));
                if k == elements::kind::PACKED_ELEMENTS {
                    break;
                }
            }
            k
        };
        need | holey
    }
}

fn conv_is_int32(v: u64) -> bool {
    elements::value_kind(v) == elements::kind::PACKED_INT32
}

/// Defines a[to + i] = src[from + i] for each i below `n` (no hole among them), and `length`
/// when the run ends past it. A new elements cell has room for `room` elements after `to`.
/// GC point: `a` and the source cell live in Rust locals (CSS).
fn put_run(rt: &Runtime, a: u64, to: u32, src: &Store, from: u32, n: u32, room: u64) {
    let have = elements::kind_of(a);
    let need = src.kind_with(from, n, have);
    if need != have {
        elements::transition(rt, a, need);
    }
    let end = to + n;
    let old = Store::of(a).expect("a dense Array");
    let doubles = elements::storage(need) == Some(elements::Storage::Doubles);
    let at = |i: u32| elems::DATA + 8 * i as usize;
    if end > old.capacity() {
        let want = u64::from(to).saturating_add(room).max(u64::from(end));
        let twice = if to == 0 { 0 } else { old.capacity() };
        let grown = object::grown_capacity(twice as usize, end as usize) as u64;
        let limit = object::dense_limit(old.capacity(), elements::is_holey(need));
        let cap = want.min(u64::from(limit)).max(grown) as u32;
        let kept = to.min(old.capacity());
        if doubles {
            let c = elements::new_double_cell(rt, cap as usize);
            // After the GC point: the two source cells lived in this frame.
            let words = src.words(from, n);
            for i in 0..kept {
                object::raw_set(c, at(i), object::raw_get(old.cell, at(i)));
            }
            put_doubles(c, at(to), words, src.doubles);
            object::wr(
                &rt.heap,
                object::cell(a),
                obj::ELEMENTS,
                c.to_value().to_bits(),
            );
        } else {
            // SAFETY: the loops below write each word: the elements before `to`, holes, the new elements
            // and holes up to `cap`.
            let c = unsafe { rt.alloc_unfilled(kinds::ELEMENTS, at(cap)) };
            // No GC point from here to the store of `c` (E2). The two source cells lived in
            // this frame.
            let (put, words) = (InitStores::new(), src.words(from, n));
            put.init(c, elems::CAPACITY, int32_bits(cap as i32));
            let blocks = !ep9_heap::e2_check_on();
            if blocks && kept > 0 {
                // SAFETY: `0..kept` lies inside live `old.cell` and brand-new unpublished `c`.
                unsafe { copy_block((old.cell, elems::DATA), (c, elems::DATA), kept as usize) };
            } else {
                for i in 0..kept {
                    put.init(c, at(i), object::rd(old.cell, at(i)));
                }
            }
            for i in kept..to {
                put.init(c, at(i), HOLE);
            }
            if src.doubles {
                for (i, w) in words.iter().enumerate() {
                    put.init(c, at(to) + 8 * i, object::double_value(w.bits()));
                }
            } else if blocks {
                // SAFETY: `from..from + n` lies inside live `src.cell` and `to..end` lies inside
                // brand-new unpublished `c`.
                unsafe { copy_block((src.cell, at(from)), (c, at(to)), n as usize) };
            } else {
                for (i, w) in words.iter().enumerate() {
                    put.init(c, at(to) + 8 * i, w.bits());
                }
            }
            for i in end..cap {
                put.init(c, at(i), HOLE);
            }
            object::wr(
                &rt.heap,
                object::cell(a),
                obj::ELEMENTS,
                c.to_value().to_bits(),
            );
        }
    } else if doubles {
        put_doubles(old.cell, at(to), src.words(from, n), src.doubles);
    } else if src.doubles {
        for (i, w) in src.words(from, n).iter().enumerate() {
            let v = object::double_value(w.bits());
            object::wr(&rt.heap, old.cell, at(to) + 8 * i, v);
        }
    } else {
        old.copy_words(rt, to, src.cell, from, n);
    }
    if end > object::array_len(a) {
        object::set_array_len(rt, a, end);
    }
}

/// The words of a run into the DOUBLE cell `c` from byte `off` on: the raw bits of a DOUBLE
/// source, or the f64 of each number Value.
fn put_doubles(c: CellPtr, off: usize, words: &[Slot], raw: bool) {
    for (i, w) in words.iter().enumerate() {
        let bits = if raw {
            w.bits()
        } else {
            object::double_bits(w.bits())
        };
        object::raw_set(c, off + 8 * i, bits);
    }
}

/// The copy of [`Cx::dense_copy`] on raw Values; `interp::slow::iter` calls it for `[...x]`.
/// GC point: `a` and `o` live in Rust locals (CSS).
pub(crate) fn copy_elements(
    cx: &mut interp::Cx,
    a: u64,
    to: u64,
    (o, from): (u64, u64),
    count: u64,
    room: u64,
) -> JsResult<u64> {
    let mut done = 0;
    while done < count {
        let left = count - done;
        let Some(src) = copy_pair(cx.rt(), a, to + done, o, left) else {
            break;
        };
        let chunk = free_units(cx).min(left);
        let n = src.run(from + done, chunk);
        if n > 0 {
            // The room of what this source still has, and what the caller says comes after: a
            // guess, so it counts only up to the elements that `a` has then. A wrong guess
            // costs no more than the growth by doubling, and one that is left out one more
            // copy of fewer elements than come after.
            let here = left.min(u64::from(src.end).saturating_sub(from + done));
            let have = (to + done).saturating_add(here);
            let room = here.saturating_add(if room <= have { room } else { 0 });
            put_run(
                cx.rt(),
                a,
                (to + done) as u32,
                &src,
                (from + done) as u32,
                n,
                room,
            );
            cx.budget -= i64::from(n);
            done += u64::from(n);
            call::fast_hit!(32);
        }
        if u64::from(n) < chunk {
            break; // a hole, or the end of the store
        }
        if done < count {
            poll_before_unit(cx)?;
        }
    }
    Ok(done)
}

impl<'s> Cx<'s> {
    /// A prefix of the loop "for each i below `count`: if HasProperty(`o`, `from` + i), then
    /// CreateDataPropertyOrThrow(`a`, `to` + i, Get(`o`, `from` + i))" (Array.prototype.slice
    /// §23.1.3.28 step 12, concat §23.1.3.2 step 5.b.iv, splice §23.1.3.31 step 14) in blocks:
    /// the number of indices it did, 0 if a guard fails (the section comment). The caller runs
    /// the spec steps from that index on. `room`: how many more elements the caller expects to
    /// add after these, for the size of a new store only (a guess above the elements that `a`
    /// has after these is not used). One interrupt budget unit per index it did: `Err` if the
    /// isolate must stop. Runs no JS. GC point.
    pub fn dense_copy(
        &mut self,
        a: impl Into<Local<'s, JsObject>>,
        to: u64,
        o: impl Into<Local<'s, JsObject>>,
        from: u64,
        count: u64,
        room: u64,
    ) -> JsResult<u64> {
        let (a, o) = (a.into().bits(), o.into().bits());
        copy_elements(self.cx, a, to, (o, from), count, room)
    }

    /// How many elements a [`Cx::dense_copy`] from `v` can find: the end of the dense store of
    /// an Array, 0 for any other Value. For the `room` of a copy. Not a GC point; runs no JS.
    pub fn dense_count(&self, v: impl Into<Local<'s>>) -> u64 {
        search_store(self.rt(), v.into().bits()).map_or(0, |s| u64::from(s.end))
    }

    /// A prefix of the loop of Array.prototype.fill (§23.1.3.7 step 7): Set(`o`, k, `v`, true) for each k of
    /// `from..to`; the number of indices that it did, 0 if a guard fails. The guards are those of
    /// [`Cx::dense_shift`], `to` is at most `o`'s `length`, and an index with no element needs a prototype
    /// chain with no index key (its Set then makes an own data property). One interrupt budget unit per
    /// index that it did: `Err` if the isolate must stop. Runs no JS. GC point.
    pub fn dense_fill(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        from: u64,
        to: u64,
        v: impl Into<Local<'s>>,
    ) -> JsResult<u64> {
        let (a, v) = (o.into().bits(), v.into().bits());
        let mut at = from;
        while at < to {
            let stop = to.min(at + self.free_units());
            if at < stop {
                if !fill_run(self.rt(), a, (at, stop), to, v) {
                    break;
                }
                call::fast_hit!(32);
                self.cx.budget -= (stop - at) as i64;
                at = stop;
            }
            if at < to {
                self.poll_before_unit()?;
            }
        }
        Ok(at - from)
    }

    /// A prefix of the loop of Array.prototype.reverse (§23.1.3.26 step 5) on `o` with the
    /// length `len`: the number of passes it did (the `lower` to go on from), 0 if a guard
    /// fails (those of [`Cx::dense_shift`], and `len` is `o`'s `length`). A pass whose two
    /// indices hold elements swaps them; one with a hole moves the other element, if no prototype has an
    /// index key; the loop stops before the first other pass. One
    /// interrupt budget unit per pass: `Err` if the isolate must stop. Runs no JS; allocates
    /// nothing.
    pub fn dense_reverse(&mut self, o: impl Into<Local<'s, JsObject>>, len: u64) -> JsResult<u64> {
        let a = o.into().bits();
        let middle = len / 2;
        let mut lower = 0;
        while lower < middle {
            let Some(store) = shift_store(self.rt(), a).filter(|s| u64::from(s.end) == len) else {
                break;
            };
            let stop = middle.min(lower + self.free_units());
            let first = lower;
            // A pass with a hole makes one element and deletes the other one (or does nothing): the swap of
            // the two words, if no prototype has an index.
            let holes = store.packed
                || holes_of(self.rt(), a, Want::Bits(NULL), false, len - 1) == Holes::Absent;
            while lower < stop {
                let (i, j) = (lower as u32, (len - 1 - lower) as u32);
                if !holes && (store.at(i).is_none() || store.at(j).is_none()) {
                    break;
                }
                store.swap(self.rt(), i, j);
                lower += 1;
            }
            if lower > first {
                call::fast_hit!(32);
                self.cx.budget -= (lower - first) as i64;
            }
            if lower < stop {
                break; // a hole
            }
            if lower < middle {
                self.poll_before_unit()?;
            }
        }
        Ok(lower)
    }

    /// [`Cx::dense_reverse`] of an Array in one shot (no poll, no hole that a prototype may fill): true if the whole
    /// reverse ran, false if nothing changed. Not a GC point; runs no JS.
    pub fn dense_reverse_all(&mut self, o: impl Into<Local<'s, JsObject>>) -> bool {
        let (rt, a) = (self.rt(), o.into().bits());
        if !call::human_fast_paths(rt) || !kinds::is_array(a) {
            return false;
        }
        let len = u64::from(object::array_len(a));
        let middle = len / 2;
        if middle == 0 {
            return true;
        }
        if !self.has_units(middle) {
            return false;
        }
        let Some(store) = shift_store(rt, a).filter(|s| u64::from(s.end) == len) else {
            return false;
        };
        if !store.packed && holes_of(rt, a, Want::Bits(NULL), false, len - 1) != Holes::Absent {
            return false;
        }
        for lower in 0..middle as u32 {
            store.swap(rt, lower, len as u32 - 1 - lower);
        }
        call::fast_hit!(32);
        self.cx.budget -= middle as i64;
        true
    }

    /// The `length` of `v` if it is an Array: LengthOfArrayLike (§7.3.18) with no property
    /// read, since `length` is an own data property whose value is a Number from 0 to 2^32 - 1.
    /// `None` for any other Value (a proxy too). Not a GC point; runs no JS.
    #[inline]
    pub fn array_length(&self, v: impl Into<Local<'s>>) -> Option<u64> {
        let v = v.into().bits();
        kinds::is_array(v).then(|| u64::from(object::array_len(v)))
    }

    /// True if Set(`v`, "length", 𝔽(`len`), true) changes nothing and cannot throw: `v` is an
    /// Array with that `length`, and `length` is writable. Not a GC point; runs no JS.
    #[inline]
    pub fn array_length_is(&self, v: impl Into<Local<'s>>, len: u64) -> bool {
        let v = v.into().bits();
        kinds::is_array(v) && u64::from(object::array_len(v)) == len && elements::length_writable(v)
    }

    /// ArrayCreate(`length`) (§10.4.2.2) with %Array.prototype% of the current realm. GC point;
    /// runs no JS.
    pub fn new_array_of_length(&mut self, length: u32) -> Local<'s, JsArray> {
        Self::local(crate::natives::new_array_of_holes(self.rt(), length))
    }

    /// True if ArraySpeciesCreate(`o`, n) (§10.4.2.3) is ArrayCreate(n) with no JS run and
    /// nothing else observable:
    ///
    /// - `o` is an Array whose `[[Prototype]]` is the current realm's %Array.prototype%, with
    ///   no own `constructor` (step 3 reads the prototype's);
    /// - %Array.prototype% has an own data property `constructor` whose value is the current
    ///   realm's %Array%;
    /// - %Array% has an own `@@species` accessor whose getter is the builtin `species` of this
    ///   realm (`get Array [ @@species ]`, which returns its this value).
    ///
    /// Read at each call: no fuse keeps it (as [`Cx::promise_species_is_intrinsic`]). False with
    /// the human fast paths off. Not a GC point; runs no JS.
    pub fn array_species_is_intrinsic(&self, o: impl Into<Local<'s>>, species: BuiltinId) -> bool {
        let (rt, o) = (self.rt(), o.into().bits());
        if !call::human_fast_paths(rt) || !kinds::is_array(o) {
            return false;
        }
        let proto = rt.root(Root::ArrayPrototype);
        let ctor = builtins::intrinsic(rt, IntrinsicId::Array);
        let s = shape::shape_of(o);
        if shape::proto(s) != proto || !kinds::is_object(ctor) {
            return false;
        }
        // Atoms and symbols compare by bits (`key::probe`).
        let constructor = rt.atom(Atom::Constructor);
        if (shape::is_dictionary(s) || shape::count(s) != 0)
            && props::own_get_with(rt, o, constructor, Probe::Bits).is_some()
        {
            return false;
        }
        array_species_unchanged(rt, species)
    }
}

/// The last 2 rules of [`Cx::array_species_is_intrinsic`], which ask nothing of the Array. Not a GC point; runs no JS.
#[inline(always)]
fn array_species_unchanged(rt: &Runtime, species: BuiltinId) -> bool {
    let proto = rt.root(Root::ArrayPrototype);
    let ctor = builtins::intrinsic(rt, IntrinsicId::Array);
    if !kinds::is_object(ctor) {
        return false;
    }
    // Atoms and symbols compare by bits (`key::probe`).
    let (ready, constructor) = (ready::of(rt), rt.atom(Atom::Constructor));
    if ready.own(rt, At::ArrayConstructor, proto, constructor) != Some((ctor, false)) {
        return false;
    }
    let key = symbol::well_known(rt, symbol::WellKnownSymbol::Species);
    matches!(
        ready.own(rt, At::ArraySpecies, ctor, key),
        Some((pair, true))
            if ready.builtin(rt, Builtin::ArraySpecies, species) == Some(accessor::getter(pair))
    )
}

/// The Sets of [`Cx::dense_fill`] for the indices `run`, below `last` (where its caller ends): false, with
/// nothing changed, if a guard fails. GC point: `a` and `v` live in Rust locals (CSS).
fn fill_run(rt: &Runtime, a: u64, run: (u64, u64), last: u64, v: u64) -> bool {
    let Some(store) = shift_store(rt, a) else {
        return false;
    };
    if last > u64::from(object::array_len(a)) {
        return false;
    }
    let (from, to) = (run.0 as u32, run.1 as u32);
    if (!store.packed || to > store.end)
        && holes_of(rt, a, Want::Bits(NULL), false, last - 1) != Holes::Absent
    {
        return false;
    }
    let have = elements::kind_of(a);
    let need = elements::join(have, elements::value_kind(v));
    let grows = to > store.capacity();
    if grows && (from > store.capacity() || object::is_past_dense_limit(a, last, true)) {
        return false;
    }
    if need != have {
        elements::transition(rt, a, need);
    }
    // (after the GC point of the transition)
    let mut store = Store::of(a).expect("a dense Array");
    let doubles = elements::storage(need) == Some(elements::Storage::Doubles);
    if grows {
        // GC point: `a` and `v` live in this frame. The new cell has room up to the last index.
        let c = if doubles {
            elements::new_double_cell(rt, last as usize)
        } else {
            let at = |i: u32| elems::DATA + 8 * i as usize;
            let c = rt.alloc(kinds::ELEMENTS, at(last as u32));
            let put = InitStores::new();
            put.init(c, elems::CAPACITY, int32_bits(last as i32));
            for i in 0..last as u32 {
                put.init(c, at(i), HOLE);
            }
            c
        };
        let new = Store {
            cell: c,
            doubles,
            packed: false,
            ints: false,
            end: last as u32,
        };
        for i in 0..from.min(store.end) {
            if let Some(x) = store.at(i) {
                new.put(rt, i, x);
            }
        }
        object::wr(
            &rt.heap,
            object::cell(a),
            obj::ELEMENTS,
            c.to_value().to_bits(),
        );
        store = new;
    }
    // (the word is checked once: it is the same for each index)
    assert!(to <= store.capacity());
    let off = |i: u32| elems::DATA + 8 * i as usize;
    if store.doubles {
        let bits = object::double_bits(v);
        (from..to).for_each(|i| object::raw_set(store.cell, off(i), bits));
    } else {
        (from..to).for_each(|i| object::wr(&rt.heap, store.cell, off(i), v));
    }
    true
}

impl Store {
    /// Swaps the words of the elements `i` and `j` (a hole too).
    #[inline(always)]
    fn swap(&self, rt: &Runtime, i: u32, j: u32) {
        let at = |i: u32| elems::DATA + 8 * i as usize;
        if self.doubles {
            let (x, y) = (
                object::raw_get(self.cell, at(i)),
                object::raw_get(self.cell, at(j)),
            );
            object::raw_set(self.cell, at(i), y);
            object::raw_set(self.cell, at(j), x);
        } else {
            let (x, y) = (object::rd(self.cell, at(i)), object::rd(self.cell, at(j)));
            object::wr(&rt.heap, self.cell, at(i), y);
            object::wr(&rt.heap, self.cell, at(j), x);
        }
    }
}

/// Makes room for `n` more elements after the last one of the dense Array `a`, which no script
/// has seen (`Cx::push_substrings`), and gives its ELEMENTS cell: the kind becomes
/// PACKED_ELEMENTS, and a store that is too small grows to twice its size. GC point: `a` lives in
/// this frame.
pub(crate) fn room_for(rt: &Runtime, a: u64, n: u32) -> CellPtr {
    let kind = elements::join(elements::kind_of(a), elements::kind::PACKED_ELEMENTS);
    if elements::kind_of(a) != kind {
        elements::transition(rt, a, kind);
    }
    let old = Store::of(a).expect("a dense Array");
    let len = object::array_len_dense(a);
    let end = len + n;
    if end <= old.capacity() {
        return old.cell;
    }
    let cap = if len == 0 {
        end
    } else {
        object::grown_capacity(old.capacity() as usize, end as usize) as u32
    };
    let at = |i: u32| elems::DATA + 8 * i as usize;
    let c = rt.alloc(kinds::ELEMENTS, at(cap));
    // No GC point from here to the store of `c` (E2). The old cell lived in this frame.
    let put = InitStores::new();
    put.init(c, elems::CAPACITY, int32_bits(cap as i32));
    for i in 0..len {
        put.init(c, at(i), object::rd(old.cell, at(i)));
    }
    for i in len..cap {
        put.init(c, at(i), HOLE);
    }
    object::wr(
        &rt.heap,
        object::cell(a),
        obj::ELEMENTS,
        c.to_value().to_bits(),
    );
    c
}

// ---- ARRAY-DENSE-MOVE: unshift, the tail of splice, pop and the push in place ----------------
//
//   Cx::dense_replace(o, start, delete, items)   unshift step 4 and 5, splice steps 15-18
//   Cx::dense_pop(o)                             pop steps 3-4
//   push_in_place(rt, a, v)                      one item of push, for `natives::array_push`
//
// | Rule | Why the result is that of the spec steps |
// |---|---|
// | the guards of `dense_shift` (module docs) | each Set and each Delete of an own element succeeds and runs no JS |
// | no hole in `start..length`, or no prototype has an index key | HasProperty and Get of each moved index stop at the own element, or a hole moves as a hole |
// | as many items as deleted elements: no hole among these only | no loop of the steps runs, so no other index is read or written |
// | with more items than deleted elements: no prototype has an index key (`shape::store_walks`) | the Set of an index at or past the old `length` finds no setter and no read-only property |
// | the new `length` is at most the dense limit | the Array stays dense |
// | many more elements after the change than before it: those before it move, and the start of the store (front.rs) | the elements and `length` are the same as after the loop, and no JS sees the way |
// | the interrupt units of the loops (one per moved and per deleted index; for a change at the front one per element before it) come off first, with their polls | the move has no poll in it; after the last poll the guards are read again, once. A run that must stop at a poll leaves the Array as it was |
//
// The kind stays packed where it was: the spec steps make a hole for a moment (the first Set of
// unshift goes past `length`), which nothing can see, since no step runs JS.

impl<'s> Cx<'s> {
    /// The steps of `unshift` (§23.1.3.37 steps 4-5, with `start` 0 and `delete` 0) and of
    /// `splice` (§23.1.3.31 steps 15-18) on `o`: the `delete` elements from `start` on go, the
    /// `items` take their place, the elements after them move by one block copy, and `length`
    /// is set. The new `length`, or `None` if a guard fails (the section comment): nothing
    /// changed, and the builtin runs the spec steps. `Err` if the isolate must stop: nothing
    /// changed. Runs no JS. GC point.
    pub fn dense_replace(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        start: u64,
        delete: u64,
        items: Rest<'s>,
    ) -> JsResult<Option<u64>> {
        self.replace_items(o.into().bits(), start, delete, items.items())
    }

    /// [`Cx::dense_replace`] with the one item `item`, or with none.
    pub fn dense_replace_one(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        start: u64,
        delete: u64,
        item: Option<Local<'s>>,
    ) -> JsResult<Option<u64>> {
        self.replace_items(o.into().bits(), start, delete, item.into_iter())
    }

    /// [`Cx::dense_replace`] with the items `items`, for a form of [`crate::leaf::ShortList`].
    pub fn dense_replace_list(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        start: u64,
        delete: u64,
        items: &[Local<'s>],
    ) -> JsResult<Option<u64>> {
        self.replace_items(o.into().bits(), start, delete, items.iter().copied())
    }

    #[inline(always)]
    fn replace_items(
        &mut self,
        a: u64,
        start: u64,
        delete: u64,
        items: impl ExactSizeIterator<Item = Local<'s>> + Clone,
    ) -> JsResult<Option<u64>> {
        let Some(mut p) = Replace::of(self.rt(), a, start, delete, items.len()) else {
            return Ok(None);
        };
        // One unit per index of the loops: each moved index, and with fewer items than deleted
        // elements each index that goes.
        let mut units = if p.front {
            u64::from(p.start)
        } else {
            u64::from(p.tail) + delete.saturating_sub(items.len() as u64)
        };
        let mut polled = false;
        loop {
            let free = self.free_units().min(units);
            self.cx.budget -= free as i64;
            units -= free;
            if units == 0 {
                break;
            }
            self.poll_before_unit()?;
            polled = true;
        }
        if polled {
            // A poll can change the Array (H23): read the guards again. Once, after the last
            // poll: nothing is written before it, and the guards read every element that moves.
            match Replace::of(self.rt(), a, start, delete, items.len()) {
                Some(q) if q.len == p.len => p = q,
                _ => return Ok(None),
            }
        }
        call::fast_hit!(10);
        let moved = p.run(self.rt(), a, items);
        self.cx.budget -= front::units(moved);
        Ok(Some(u64::from(p.new_len)))
    }

    /// The steps 3-4 of Array.prototype.pop (§23.1.3.22) on `o`: the last element goes and is
    /// the result (undefined for `length` 0, which changes nothing). `None` if a guard of
    /// [`Cx::dense_shift`] fails, or the last index holds no element (Get of it reads the
    /// prototype chain): nothing changed. Runs no JS; allocates nothing.
    #[inline]
    pub fn dense_pop(&mut self, o: impl Into<Local<'s, JsObject>>) -> Option<Local<'s>> {
        let (rt, a) = (self.rt(), o.into().bits());
        let store = shift_store(rt, a)?;
        let len = object::array_len_dense(a);
        if len == 0 {
            return Some(Self::local(UNDEFINED));
        }
        let v = store.at(len - 1)?;
        call::fast_hit!(10);
        // DeletePropertyOrThrow(O, len - 1), then Set(O, "length", len - 1).
        store.clear(rt, len - 1, len);
        object::wr(
            &rt.heap,
            object::cell(a),
            object::arr::LENGTH,
            int32_bits((len - 1) as i32),
        );
        Some(Self::local(v))
    }
}

impl<'s> Cx<'s> {
    /// Set(`o`, 𝔽(j), `value`(j), true) for each j below `count`, in order (sort step 8,
    /// §23.1.3.30), when each of these indices holds an element of `o`: the guards of the table
    /// above, and a budget with one interrupt unit for each index. False if one fails: nothing
    /// changed, and the builtin runs the spec steps. Runs no JS. GC point (a kind change).
    pub fn dense_put_all(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        count: usize,
        value: impl Fn(usize) -> Local<'s>,
    ) -> bool {
        let (rt, a) = (self.rt(), o.into().bits());
        let Some(store) = shift_store(rt, a) else {
            return false;
        };
        if count as u64 > self.free_units().min(u64::from(store.end)) {
            return false;
        }
        let n = count as u32;
        if store.full(0, n) < n {
            return false;
        }
        let have = elements::kind_of(a);
        let need = (0..count).fold(have, |k, j| {
            elements::join(k, elements::value_kind(value(j).bits()))
        });
        self.cx.budget -= i64::from(n);
        call::fast_hit!(10);
        if need != have {
            // GC point: `a` lives in a Rust local, the values in the caller's frame (CSS).
            elements::transition(rt, a, need);
        }
        let store = Store::of(a).expect("a dense Array");
        for j in 0..n {
            store.put(rt, j, value(j as usize).bits());
        }
        true
    }
}

/// The plan of [`Cx::dense_replace`]: what the guards read.
struct Replace {
    len: u32,
    new_len: u32,
    start: u32,
    /// The first index after the deleted elements, and how many elements move from it on.
    from: u32,
    tail: u32,
    /// The elements before `start` move, and not the tail (front.rs).
    front: bool,
}

impl Replace {
    /// The guards of the section comment, and the numbers of the move. `None` if one fails. Not
    /// a GC point.
    fn of(rt: &Runtime, a: u64, start: u64, delete: u64, items: usize) -> Option<Replace> {
        let store = shift_store(rt, a)?;
        let len = object::array_len_dense(a);
        let from = start.checked_add(delete).filter(|&f| f <= u64::from(len))?;
        let new_len = (u64::from(len) - delete).checked_add(items as u64)?;
        if new_len == u64::from(len) {
            // As many items as deleted elements: no element moves, so only the indices that get an item
            // must hold an element.
            if from > u64::from(store.end)
                || store.full(start as u32, delete as u32) < delete as u32
            {
                return None;
            }
            return Some(Replace {
                len,
                new_len: len,
                start: start as u32,
                from: from as u32,
                tail: 0,
                front: false,
            });
        }
        // The store holds an element at each index of `start..len`.
        if store.end != len
            || is_past_limit(a, new_len)
            || (new_len > u64::from(len) && shape::store_walks(rt, a))
        {
            return None;
        }
        let (start, from, new_len) = (start as u32, from as u32, new_len as u32);
        if !store.passes_holes(rt, a, len.max(new_len))
            && store.full(start, len - start) < len - start
        {
            return None;
        }
        let tail = len - from;
        let front = front::is_front(start, tail, store.capacity())
            && (new_len < len || store.front_way(rt, new_len - len).is_some());
        Some(Replace {
            len,
            new_len,
            start,
            from,
            tail,
            front,
        })
    }

    /// The move, the items and `length`. The guards hold. The elements that a change at the front moved
    /// beside those before `start`. GC point: `a` lives in a Rust local (CSS), the items in the argument
    /// list.
    fn run<'s>(
        &self,
        rt: &Runtime,
        a: u64,
        items: impl ExactSizeIterator<Item = Local<'s>> + Clone,
    ) -> u32 {
        let have = elements::kind_of(a);
        let mut need = have;
        for v in items.clone() {
            need = elements::join(need, elements::value_kind(v.bits()));
        }
        if need != have {
            elements::transition(rt, a, need);
        }
        let count = items.len() as u32;
        let to = self.start + count;
        let mut store = Store::of(a).expect("a dense Array");
        let mut moved = 0;
        // (a new kind can have a new store: the way is that of the store now)
        let more = self.new_len.saturating_sub(self.len);
        let way = (self.front && more > 0).then(|| store.front_way(rt, more));
        if self.new_len == self.len {
            // (no element moves)
        } else if self.front && way.is_none_or(|w| w.is_some()) {
            // GC point as `grow` below.
            let change = (self.start, self.from - self.start, count);
            (store, moved) = store.replace_front(rt, a, change, way.flatten());
        } else if self.new_len > store.capacity() {
            // The old cell lives in this frame over the GC point of the new one.
            store = self.grow(rt, a, &store, to);
        } else {
            store.move_words(rt, self.from, to, self.tail);
            if self.new_len < self.len {
                store.clear(rt, self.new_len, self.len);
            }
        }
        for (i, v) in (self.start..).zip(items) {
            store.put(rt, i, v.bits());
        }
        if self.new_len != self.len {
            object::set_array_len(rt, a, self.new_len);
        }
        moved
    }

    /// The elements of `old` in a new cell with room for the new `length` (twice the old
    /// capacity and 4 elements at least, as `object::array_set`), the tail at `to`, holes for the
    /// items and after the end. GC point.
    #[cold]
    #[inline(never)]
    fn grow(&self, rt: &Runtime, a: u64, old: &Store, to: u32) -> Store {
        let grown = object::grown_capacity(old.capacity() as usize, self.new_len as usize);
        let cap = grown.max(4) as u32;
        let at = |i: u32| elems::DATA + 8 * i as usize;
        // (from, to, count) of the two runs that stay.
        let runs = [(0, 0, self.start), (self.from, to, self.tail)];
        let doubles = elements::storage(elements::kind_of(a)) == Some(elements::Storage::Doubles);
        let c = if doubles {
            let c = elements::new_double_cell(rt, cap as usize);
            for (from, to, n) in runs {
                for i in 0..n {
                    object::raw_set(c, at(to + i), object::raw_get(old.cell, at(from + i)));
                }
            }
            c
        } else {
            let c = rt.alloc(kinds::ELEMENTS, at(cap));
            // No GC point from here to the store of `c` (E2). The old cell lived in this frame.
            let put = InitStores::new();
            let blocks = !ep9_heap::e2_check_on();
            put.init(c, elems::CAPACITY, int32_bits(cap as i32));
            let mut done = 0;
            for (from, to, n) in runs {
                for i in done..to {
                    put.init(c, at(i), HOLE);
                }
                if blocks && n > 0 {
                    // SAFETY: `from..from + n` lies in live `old.cell` and `to..to + n` lies in
                    // brand-new unpublished `c`.
                    unsafe { copy_block((old.cell, at(from)), (c, at(to)), n as usize) };
                } else {
                    for i in 0..n {
                        put.init(c, at(to + i), object::rd(old.cell, at(from + i)));
                    }
                }
                done = to + n;
            }
            for i in done..cap {
                put.init(c, at(i), HOLE);
            }
            c
        };
        object::wr(
            &rt.heap,
            object::cell(a),
            obj::ELEMENTS,
            c.to_value().to_bits(),
        );
        Store {
            cell: c,
            doubles,
            packed: false,
            ints: false,
            end: cap,
        }
    }
}

/// A store with room for `room` elements in the new, empty Array `a` (no JS has seen it), of the
/// kind that its first element `v` needs. GC point: `a` and `v` live in Rust locals (CSS).
pub(crate) fn first_room(rt: &Runtime, a: u64, v: u64, room: u32) {
    if object::rd(object::cell(a), obj::ELEMENTS) != UNDEFINED {
        return;
    }
    let kind = elements::join(elements::kind_of(a), elements::value_kind(v));
    if elements::kind_of(a) != kind {
        elements::transition(rt, a, kind);
    }
    let c = if elements::storage(kind) == Some(elements::Storage::Doubles) {
        elements::new_double_cell(rt, room as usize)
    } else {
        let at = |i: u32| elems::DATA + 8 * i as usize;
        let c = rt.alloc(kinds::ELEMENTS, at(room));
        let put = InitStores::new();
        put.init(c, elems::CAPACITY, int32_bits(room as i32));
        for i in 0..room {
            put.init(c, at(i), HOLE);
        }
        c
    };
    object::wr(
        &rt.heap,
        object::cell(a),
        obj::ELEMENTS,
        c.to_value().to_bits(),
    );
}

/// A new Array of the current realm with the `n` elements `words` (fewer leave holes at the
/// end: a caller's bug), of the elements kind `ek`, which each of them fits (a hole: a holey
/// kind) and whose store holds Values. The Array is the one that `n` stores into an empty Array
/// make. GC point: what `words` reads lives in the caller's frame (CSS); it is read at once, with
/// no GC point in between.
#[inline(always)]
pub(crate) fn new_array_of(rt: &Runtime, ek: u8, n: u32, words: impl Iterator<Item = u64>) -> u64 {
    debug_assert!(elements::storage(ek) == Some(elements::Storage::Values));
    debug_assert!(n <= object::arr::MAX_LENGTH);
    let s = ready::of(rt).array_shape(rt, ek);
    let mut e = UNDEFINED;
    if n > 0 {
        let at = |i: u32| elems::DATA + 8 * i as usize;
        // GC point: `s` lives in a Rust local (CSS).
        // SAFETY: the capacity and each of the `n` words are written below, with no GC point (the contract of
        // `words`).
        let c = unsafe { rt.alloc_unfilled(kinds::ELEMENTS, at(n)) };
        let put = InitStores::new();
        put.init(c, elems::CAPACITY, int32_bits(n as i32));
        #[cfg(not(miri))]
        if !ep9_heap::e2_check_on() {
            // SAFETY: `c` is a brand-new unfilled cell of capacity `n` not yet published to any
            // object or root; `words` has no GC point (caller contract).
            let out = unsafe {
                core::slice::from_raw_parts_mut(
                    c.field::<core::mem::MaybeUninit<u64>>(elems::DATA),
                    n as usize,
                )
            };
            let mut written = 0usize;
            for (slot, v) in out.iter_mut().zip(words) {
                debug_assert!(if v == HOLE {
                    elements::holey(ek) == ek
                } else {
                    elements::join(ek, elements::value_kind(v)) == ek
                });
                slot.write(v);
                written += 1;
            }
            debug_assert_eq!(written, n as usize);
            for slot in &mut out[written..] {
                slot.write(HOLE);
            }
        } else {
            let mut i = 0;
            for v in words.take(n as usize) {
                debug_assert!(if v == HOLE {
                    elements::holey(ek) == ek
                } else {
                    elements::join(ek, elements::value_kind(v)) == ek
                });
                put.init(c, at(i), v);
                i += 1;
            }
            debug_assert_eq!(i, n);
            for i in i..n {
                put.init(c, at(i), HOLE);
            }
        }
        #[cfg(miri)]
        {
            let mut i = 0;
            for v in words.take(n as usize) {
                debug_assert!(if v == HOLE {
                    elements::holey(ek) == ek
                } else {
                    elements::join(ek, elements::value_kind(v)) == ek
                });
                put.init(c, at(i), v);
                i += 1;
            }
            debug_assert_eq!(i, n);
            for i in i..n {
                put.init(c, at(i), HOLE);
            }
        }
        e = c.to_value().to_bits();
    }
    // GC point: `s` and `e` live in Rust locals (CSS).
    run::new_plain(rt, s, e, n)
}

/// [`new_array_of`] for a kind `ek` with a DOUBLE store: each of the `n` words is a Number. GC point.
#[inline(always)]
pub(crate) fn new_array_of_numbers(
    rt: &Runtime,
    ek: u8,
    n: u32,
    words: impl Iterator<Item = u64>,
) -> u64 {
    debug_assert!(elements::storage(ek) == Some(elements::Storage::Doubles));
    let s = ready::of(rt).array_shape(rt, ek);
    // GC points: `s` and `c` live in Rust locals (CSS).
    let c = elements::new_double_cell(rt, n as usize);
    for (i, v) in words.take(n as usize).enumerate() {
        object::raw_set(c, delems::DATA + 8 * i, object::double_bits(v));
    }
    let e = c.to_value().to_bits();
    run::new_plain(rt, s, e, n)
}

/// One item `v` of Array.prototype.push (§23.1.3.23 step 5) on the Array `a`, in place: the new
/// `length`, or `None` (nothing changed) if the store needs more than one word written. The
/// guards: an extensible Array that is no prototype, with a dense kind that takes `v` with no
/// change, room in its cell, and no index key on its prototype chain (`shape::push_walks`; with
/// one, a setter can take the value). Such an Array has a writable `length`. Not a GC point.
#[inline(always)]
pub(crate) fn push_in_place(rt: &Runtime, a: u64, v: u64) -> Option<u32> {
    use elements::kind::{HOLEY_BIT, PACKED_DOUBLE, PACKED_ELEMENTS, PACKED_INT32};
    debug_assert!(kinds::is_array(a));
    let s = shape::shape_of(a);
    if shape::is_prototype_object(a) || !shape::is_extensible(s) {
        return None;
    }
    let x = crate::runtime::val(v);
    // A holey kind takes what its packed kind takes; the new element is at `length`: no hole.
    let (doubles, ints) = match shape::elements_kind(s) & !HOLEY_BIT {
        PACKED_ELEMENTS => (false, false),
        PACKED_INT32 if x.is_int32() => (false, true),
        PACKED_DOUBLE if x.is_number() => (true, false),
        _ => return None,
    };
    let e = object::rd(object::cell(a), obj::ELEMENTS);
    if e == UNDEFINED {
        return None;
    }
    let (cell, len) = (object::cell(e), object::array_len_dense(a));
    // The question about the prototype chain comes last: with no room, `array_push` asks it.
    if len >= object::rd_i32(cell, elems::CAPACITY) as u32 || shape::push_walks(rt, a) {
        return None;
    }
    let store = Store {
        cell,
        doubles,
        packed: false,
        ints,
        end: len,
    };
    store.put(rt, len, v);
    // SAFETY: `len < capacity <= i32::MAX`, so `int32_bits(len + 1)` is a non-cell (E1).
    unsafe {
        store_non_cell(
            object::cell(a),
            object::arr::LENGTH,
            int32_bits(len as i32 + 1),
        )
    };
    Some(len + 1)
}

#[cfg(test)]
mod tests {
    use core::marker::PhantomData;

    use super::*;
    use crate::tests::{config, isolate};
    use crate::{Dispatch, Isolate};

    /// A long move reads its hole guard once with no poll, and twice with polls, not once per
    /// poll: a `splice` in the middle stays linear in the length. (A holey kind below a prototype with an
    /// index key: else there is no guard to read.)
    #[test]
    fn a_long_move_reads_its_guards_at_most_twice() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let rt: &Runtime = &iso.rt;
        let p = cx.new_object();
        cx.set_index(p, 3, Local::int32(0), true).unwrap();
        // 15 interrupt budgets in the second one.
        for (len, want) in [(1_000, 500), (300_000, 300_000)] {
            let a = object::new_array(rt, len as usize + 1);
            for i in 0..len {
                assert!(object::array_set(rt, a, i, int32_bits(i as i32)));
            }
            assert!(object::array_set_length(rt, a, len + 1));
            assert!(object::array_set_length(rt, a, len));
            let a: Local<'_, JsObject> = Local::from_bits(a);
            assert!(cx.set_prototype_of(a, p).unwrap());
            cx.cx.budget = interp::BUDGET;
            guard::WORDS.set(0);
            let middle = len / 2;
            let r = cx.dense_replace_list(a, u64::from(middle), 1, &[]);
            assert_eq!(r, Ok(Some(u64::from(len) - 1)));
            assert_eq!(guard::WORDS.get(), want, "{len} elements");
            for i in [middle, len - 2] {
                let next = int32_bits(i as i32 + 1);
                assert_eq!(object::array_get(a.bits(), i), Some(next));
            }
        }
    }

    /// The new cell of a run comes unfilled, so `put_run` writes each word of it: the elements that stay,
    /// the holes before the run, the run, and the holes after it. (A cell of more than 8 KiB never comes
    /// from the TLAB, which is filled.)
    #[test]
    fn a_run_writes_every_word_of_its_new_cell() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let rt: &Runtime = &iso.rt;
        let old = [NULL, HOLE, int32_bits(7)];
        for doubles in [false, true] {
            let item = |i: u32| match i % 3 {
                _ if doubles => Value::double(f64::from(i) + 0.5).to_bits(),
                0 => UNDEFINED,
                _ => int32_bits(i as i32),
            };
            let source = object::new_array(rt, 0);
            for i in 0..1500 {
                assert!(object::array_set(rt, source, i, item(i)));
            }
            for (to, n, room, cap) in [
                (2000, 1500, 1500, 3500),
                (2000, 3, 100, 2100),
                (3, 3, 2000, 2003),
                (3, 1500, 1500, 1503),
            ] {
                let a = object::new_array(rt, 0);
                for (i, v) in (0..).zip(old) {
                    assert!(v == HOLE || object::array_set(rt, a, i, v));
                }
                let src = Store::of(source).expect("a dense Array");
                assert_eq!(src.doubles, doubles);
                put_run(rt, a, to, &src, 0, n, room);
                let new = Store::of(a).expect("a dense Array");
                assert_eq!((new.capacity(), new.doubles), (cap, false));
                assert_eq!(object::array_len(a), to + n);
                for i in 0..cap {
                    let want = if (to..to + n).contains(&i) {
                        item(i - to)
                    } else {
                        *old.get(i as usize).unwrap_or(&HOLE)
                    };
                    let word = object::rd(new.cell, elems::DATA + 8 * i as usize);
                    assert_eq!(word, want, "{i} of {to} {n} {room} {doubles}");
                }
            }
        }
    }

    /// `unshift` into an empty Array makes the store that a store of element 0 makes: no chain of
    /// stores for 1, 2 and 4 elements.
    #[test]
    fn the_first_store_of_a_move_has_the_usual_size() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let rt: &Runtime = &iso.rt;
        for item in [int32_bits(-1), Value::double(0.5).to_bits(), UNDEFINED] {
            let (a, b) = (object::new_array(rt, 0), object::new_array(rt, 0));
            let items = Rest {
                a0: &item,
                len: 1,
                _scope: PhantomData,
            };
            let o: Local<'_, JsObject> = Local::from_bits(a);
            assert_eq!(cx.dense_replace(o, 0, 0, items), Ok(Some(1)));
            assert!(object::array_set(rt, b, 0, item));
            let room = |a: u64| Store::of(a).expect("a dense Array").capacity();
            assert_eq!(room(a), room(b));
        }
    }

    /// Public `Cx` ABI guards refuse non-Array objects, `human_fast_paths(false)`, invalid `turn` arguments,
    /// overflow in `more`, and uninstalled TypedArray intrinsics without UB or panics.
    #[test]
    fn public_abi_guards_refuse_invalid_inputs() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let rt: &Runtime = &iso.rt;

        // `dense_list` on a 24-byte empty OBJECT and a plain object with an int32 first field.
        let empty = cx.new_object();
        assert!(matches!(cx.dense_list(empty), Ok(None)));
        cx.set(empty, "a", Local::int32(5), true).unwrap();
        assert!(matches!(cx.dense_list(empty), Ok(None)));

        // `dense_list` with `human_fast_paths(false)` returns None.
        let a = object::new_array(rt, 0);
        assert!(object::array_set(rt, a, 0, int32_bits(1)));
        let arr: Local<'_, JsObject> = Local::from_bits(a);
        cx.set_human_fast_paths(false);
        assert!(matches!(cx.dense_list(arr), Ok(None)));
        cx.set_human_fast_paths(true);
        assert!(cx.dense_list(arr).unwrap().is_some());

        // `dense_run_with` with `turn == true` and non-empty `items`/`tail` returns None instead of panicking.
        assert!(
            cx.dense_run_with(arr, 1, &[Local::int32(2)], (0, 0), true)
                .is_none()
        );
        assert!(cx.dense_run_with(arr, 1, &[], (0, 1), true).is_none());

        // `dense_replace_run` with overflowing `more` returns None cleanly.
        assert!(cx.dense_replace_run(arr, 0, 0, &[], u64::MAX).is_none());

        // `typed_with_plain` and `typed_slice_plain` with uninstalled intrinsics return None cleanly.
        let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
        let buf = cx
            .allocate_array_buffer(obj_proto, 4, None)
            .expect("buffer");
        let view = cx
            .new_typed_array(obj_proto, 1, buf, 0, Some(4))
            .expect("view");
        assert!(
            cx.typed_with_plain(
                view,
                0,
                Local::int32(7),
                IntrinsicId::Uint8ArrayPrototype,
                16
            )
            .is_none()
        );
        assert!(
            cx.typed_slice_plain(
                view,
                0,
                2,
                IntrinsicId::Uint8Array,
                IntrinsicId::Uint8ArrayPrototype,
                BuiltinId::new(1, 0),
            )
            .is_none()
        );
    }

    #[test]
    #[should_panic(expected = "an Array")]
    fn quiet_element_panics_on_non_array() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let mut cx = Cx::new(&mut iso.cx);
        let empty = cx.new_object();
        let _ = cx.quiet_element(empty, 0);
    }

    /// `text_place` (via `dense_index_of`, `dense_last_index_of`, `dense_includes`, and
    /// `find_in_short`) across every length bucket (0..=80), Latin-1, UTF-16, ropes (CONS),
    /// SLICED, packed vs holey arrays, mixed values, and BigInts.
    #[test]
    fn text_place_handles_all_string_lengths_and_representations() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let rt: &Runtime = &iso.rt;

        let samples: &[&str] = &[
            "",
            "a",
            "ab",
            "abc",
            "abcd",
            "abcde",
            "abcdef",
            "item_87",
            "12345678",
            "123456789",
            "0123456789abcde",
            "0123456789abcdef",
            "0123456789abcdefg",
            "the_quick_brown_fox_jumps_over_0",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ];

        for &s in samples {
            let arr = object::new_array(rt, 0);
            // Mix non-strings, near-miss strings (same prefix/suffix/len), and target.
            assert!(object::array_set(rt, arr, 0, int32_bits(42)));
            let mut prefix_diff = s.as_bytes().to_vec();
            if let Some(first) = prefix_diff.first_mut() {
                *first = if *first == b'z' { b'y' } else { b'z' };
            }
            let mut suffix_diff = s.as_bytes().to_vec();
            if let Some(last) = suffix_diff.last_mut() {
                *last = if *last == b'z' { b'y' } else { b'z' };
            }
            let mut mid_diff = s.as_bytes().to_vec();
            if !mid_diff.is_empty() {
                let mid = mid_diff.len() / 2;
                mid_diff[mid] = if mid_diff[mid] == b'z' { b'y' } else { b'z' };
            }
            let d1 = string::new_string_latin1(rt, &prefix_diff);
            let d2 = string::new_string_latin1(rt, &suffix_diff);
            let d3 = string::new_string_latin1(rt, &mid_diff);
            let hit1 = string::new_string_latin1(rt, s.as_bytes());
            let hit2 = string::new_string_latin1(rt, s.as_bytes());
            assert!(object::array_set(rt, arr, 1, d1));
            assert!(object::array_set(rt, arr, 2, d2));
            assert!(object::array_set(rt, arr, 3, d3));
            assert!(object::array_set(rt, arr, 4, hit1));
            assert!(object::array_set(rt, arr, 5, UNDEFINED));
            assert!(object::array_set(rt, arr, 6, hit2));

            let arr_local: Local<'_, JsObject> = Local::from_bits(arr);
            let needle_bits = string::new_string_latin1(rt, s.as_bytes());
            let needle: Local<'_> = Local::from_bits(needle_bits);
            // For empty string, d1/d2/d3 are also empty, so index 1 matches first.
            let expected_first = if s.is_empty() { 1 } else { 4 };
            let expected_last = 6;
            assert_eq!(
                cx.dense_index_of(arr_local, needle, 0, 7).unwrap(),
                DenseFind::Found(expected_first),
                "indexOf len={}",
                s.len()
            );
            assert_eq!(
                cx.dense_last_index_of(arr_local, needle, 6).unwrap(),
                DenseFind::Found(expected_last),
                "lastIndexOf len={}",
                s.len()
            );
            assert_eq!(
                cx.dense_includes(arr_local, needle, 0, 7).unwrap(),
                DenseFind::Found(expected_first),
                "includes len={}",
                s.len()
            );
            if s.len() <= SHORT_TEXT {
                assert_eq!(
                    find_in_short(cx.cx, arr, needle_bits, false),
                    Some(Some(expected_first)),
                    "find_in_short len={}",
                    s.len()
                );
            }
            // UTF-16 needle with same Latin-1 code units must still match SEQ_LATIN1 element.
            let utf16_units: Vec<u16> = s.bytes().map(u16::from).collect();
            let utf16_bits = string::testing::new_utf16_cell(rt, &utf16_units);
            let utf16_needle: Local<'_> = Local::from_bits(utf16_bits);
            assert_eq!(
                cx.dense_index_of(arr_local, utf16_needle, 0, 7).unwrap(),
                DenseFind::Found(expected_first),
                "utf16 needle len={}",
                s.len()
            );
            // Missing string of same length must not match.
            let missing_bytes: Vec<u8> = vec![b'!'; s.len().max(1)];
            let missing: Local<'_> =
                Local::from_bits(string::new_string_latin1(rt, &missing_bytes));
            assert_eq!(
                cx.dense_index_of(arr_local, missing, 0, 7).unwrap(),
                DenseFind::Absent,
                "missing len={}",
                s.len()
            );
        }

        // Holey array with a hole before the target: `dense_index_of` skips hole when no
        // prototype has index keys, and stops at hole when a prototype has index keys.
        let holey = crate::natives::new_array_of_holes(rt, 5);
        let t_bits = string::new_string_latin1(rt, b"item_87");
        assert!(object::array_set(
            rt,
            holey,
            0,
            string::new_string_latin1(rt, b"item_00")
        ));
        assert!(object::array_set(rt, holey, 3, t_bits));
        let holey_local: Local<'_, JsObject> = Local::from_bits(holey);
        let search: Local<'_> = Local::from_bits(string::new_string_latin1(rt, b"item_87"));
        assert_eq!(
            cx.dense_index_of(holey_local, search, 0, 5).unwrap(),
            DenseFind::Found(3)
        );
        assert_eq!(
            cx.dense_last_index_of(holey_local, search, 4).unwrap(),
            DenseFind::Found(3)
        );
    }

    /// Hole-free `HOLEY` dense arrays take `dense_run_with`, `dense_replace_run`, and
    /// `copy_plain` directly (producing packed results on copy/rebuild) and decline cleanly when an
    /// actual hole is present. Also exercises old-gen (post-GC) shifting of heap-pointer elements.
    #[test]
    fn hole_free_holey_dense_fast_paths_and_old_gen_move() {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let rt: &Runtime = &iso.rt;

        // 1. Hole-free HOLEY_INT32 (as `new Array(100)` filled with 0..100).
        let h_int = crate::natives::new_array_of_holes(rt, 100);
        for i in 0..100u32 {
            assert!(object::array_set(rt, h_int, i, int32_bits(i as i32)));
        }
        assert_eq!(elements::kind_of(h_int), elements::kind::HOLEY_INT32);
        let h_obj: Local<'_, JsObject> = Local::from_bits(h_int);

        // `dense_run_with` (toSpliced / with / toReversed) succeeds and produces PACKED_INT32.
        let spliced = cx
            .dense_run_with(h_obj, 50, &[Local::int32(999)], (51, 49), false)
            .expect("hole-free HOLEY_INT32 toSpliced");
        assert_eq!(
            elements::kind_of(spliced.bits()),
            elements::kind::PACKED_INT32
        );
        assert_eq!(object::array_len(spliced.bits()), 100);
        assert_eq!(object::array_get(spliced.bits(), 49), Some(int32_bits(49)));
        assert_eq!(object::array_get(spliced.bits(), 50), Some(int32_bits(999)));
        assert_eq!(object::array_get(spliced.bits(), 51), Some(int32_bits(51)));

        let rev = cx
            .dense_run_with(h_obj, 100, &[], (0, 0), true)
            .expect("hole-free HOLEY_INT32 toReversed");
        assert_eq!(elements::kind_of(rev.bits()), elements::kind::PACKED_INT32);
        assert_eq!(object::array_get(rev.bits(), 0), Some(int32_bits(99)));
        assert_eq!(object::array_get(rev.bits(), 99), Some(int32_bits(0)));

        // `copy_plain` on hole-free HOLEY_INT32 produces PACKED_INT32.
        let copied = copy_plain::<false>(cx.cx, h_int)
            .unwrap()
            .expect("hole-free HOLEY_INT32 copy_plain");
        assert_eq!(elements::kind_of(copied), elements::kind::PACKED_INT32);
        assert_eq!(object::array_get(copied, 99), Some(int32_bits(99)));

        // `dense_replace_run` on hole-free HOLEY_INT32: same-length replace and shift.
        assert_eq!(
            cx.dense_replace_run(h_obj, 50, 1, &[Local::int32(777)], 0),
            Some(100)
        );
        assert_eq!(object::array_get(h_int, 50), Some(int32_bits(777)));
        assert_eq!(cx.dense_replace_run(h_obj, 0, 1, &[], 0), Some(99));
        assert_eq!(object::array_get(h_int, 0), Some(int32_bits(1)));
        assert_eq!(object::array_get(h_int, 49), Some(int32_bits(777)));

        // Introduce an actual hole: `dense_run_with` declines, and so does `dense_replace_run` at the hole,
        // while `dense_rebuild` and `copy_plain` turn the hole into `undefined`.
        assert!(object::array_set(rt, h_int, 10, HOLE));
        assert!(
            cx.dense_run_with(h_obj, 20, &[Local::int32(5)], (21, 78), false)
                .is_none()
        );
        assert!(
            cx.dense_replace_run(h_obj, 10, 1, &[Local::int32(5)], 0)
                .is_none()
        );

        // Replacing the sole hole itself (`with(10, 55)`) still succeeds via single-pass copy +
        // overwrite and produces a PACKED_INT32 array with zero holes.
        let patched_hole = cx
            .dense_run_with(h_obj, 10, &[Local::int32(55)], (11, 88), false)
            .expect("replacing the sole hole produces a packed array");
        assert_eq!(
            elements::kind_of(patched_hole.bits()),
            elements::kind::PACKED_INT32
        );
        assert_eq!(
            object::array_get(patched_hole.bits(), 10),
            Some(int32_bits(55))
        );
        assert_eq!(
            object::array_get(patched_hole.bits(), 9),
            Some(int32_bits(10))
        );
        assert_eq!(
            object::array_get(patched_hole.bits(), 11),
            Some(int32_bits(12))
        );

        let rebuilt = cx
            .dense_rebuild(
                h_obj,
                20,
                core::iter::once(Local::int32(5)),
                (21, 78),
                false,
            )
            .unwrap()
            .expect("holey dense_rebuild");
        assert_eq!(object::array_get(rebuilt.bits(), 10), Some(UNDEFINED));
        assert_eq!(object::array_get(rebuilt.bits(), 20), Some(int32_bits(5)));
        let spread = copy_plain::<false>(cx.cx, h_int)
            .unwrap()
            .expect("holey copy_plain");
        assert_eq!(object::array_get(spread, 10), Some(UNDEFINED));

        // 2. Old-gen array holding young heap-pointer elements: move_words must fire barrier and
        // pass both minor GC (across a card boundary) and major GC heap verification.
        let old_arr = object::new_array(rt, 256);
        for i in 0..256u32 {
            let s = string::new_string_latin1(rt, format!("old_{i}").as_bytes());
            assert!(object::array_set(rt, old_arr, i, s));
        }
        // Promote `old_arr` and its elements cell to old gen via major GC.
        rt.heap.collect();
        // Put a young string into index 130 inside a helper frame so it does not linger in this
        // frame, then shift down by 64 slots across a 512-byte card boundary into index 66.
        #[inline(never)]
        fn store_young_at(rt: &Runtime, arr: u64, idx: u32) {
            let young = string::new_string_latin1(rt, b"young_cell_value");
            assert!(object::array_set(rt, arr, idx, young));
        }
        store_young_at(rt, old_arr, 130);
        let old_local: Local<'_, JsObject> = Local::from_bits(old_arr);
        assert_eq!(cx.dense_replace_run(old_local, 0, 64, &[], 0), Some(192));
        // Run a minor GC first (exercises card marking on the moved young reference), then a
        // major GC, and verify the young string survived at index 66.
        rt.heap.collect_minor();
        let at66_minor = object::array_get(old_arr, 66).expect("element 66 after minor GC");
        assert!(string::is_latin1_text(at66_minor, b"young_cell_value"));
        rt.heap.collect();
        let at66_major = object::array_get(old_arr, 66).expect("element 66 after major GC");
        assert!(string::is_latin1_text(at66_major, b"young_cell_value"));

        // 3. Interned Latin-1 atoms with identical 8-byte prefix and suffix reject in O(1) via
        // atom identity while matching identical atoms and equal non-atom strings.
        let atom_a = crate::atoms::intern_latin1(rt, b"prefix_0_middle_AAAA_suffix_0");
        let atom_b = crate::atoms::intern_latin1(rt, b"prefix_0_middle_BBBB_suffix_0");
        let non_atom_a = string::new_string_latin1(rt, b"prefix_0_middle_AAAA_suffix_0");
        let keys = object::new_array(rt, 2);
        assert!(object::array_set(rt, keys, 0, atom_b));
        assert!(object::array_set(rt, keys, 1, non_atom_a));
        let keys_store = Store::of(keys).expect("dense keys");
        let words = keys_store.words(0, 2);
        // Atom needle rejects distinct `atom_b` and matches equal non-atom `non_atom_a` at index 1.
        assert_eq!(text_place(words, atom_a, false, false), Some(1));
        assert_eq!(text_place(words, atom_b, false, false), Some(0));
        let atom_miss = crate::atoms::intern_latin1(rt, b"prefix_0_middle_CCCC_suffix_0");
        assert_eq!(text_place(words, atom_miss, false, false), None);
    }

    /// A copy into the store that an old Array has already: the first word that is a young cell goes through
    /// the barrier, the rest go in one block, and the young collection finds them all. For a cell on a page and
    /// for a large one.
    #[test]
    fn a_copy_into_an_old_store_keeps_young_elements() {
        /// The young strings die with this frame, but for the copies.
        #[inline(never)]
        fn copy_young(cx: &mut Cx<'_>, rt: &Runtime, a: u64, n: u32) {
            let src = object::new_array(rt, n as usize);
            for i in 0..n {
                let v = match i % 3 {
                    0 => int32_bits(i as i32),
                    _ => string::new_string_latin1(rt, format!("young_{i}").as_bytes()),
                };
                assert!(object::array_set(rt, src, i, v));
            }
            let [a, src] = [a, src].map(Local::<'_, JsObject>::from_bits);
            let n = u64::from(n);
            assert_eq!(cx.dense_copy(a, 2, src, 0, n, 0).unwrap(), n);
        }
        for n in [5, 200, 4_000] {
            let mut c = config(Dispatch::DEFAULT, false);
            c.heap.generational = true;
            c.heap.verify_after_gc = true;
            let mut iso = isolate(c);
            let iso: &mut Isolate = &mut iso;
            let mut cx = Cx::new(&mut iso.cx);
            let rt: &Runtime = &iso.rt;
            let a = object::new_array(rt, n as usize + 2);
            for i in 0..n + 2 {
                let v = string::new_string_latin1(rt, format!("old_{i}").as_bytes());
                assert!(object::array_set(rt, a, i, v));
            }
            rt.heap.collect();
            let cell = Store::of(a).unwrap().cell;
            copy_young(&mut cx, rt, a, n);
            assert_eq!(Store::of(a).unwrap().cell, cell, "the store has the room");
            for full in [false, true] {
                if full {
                    rt.heap.collect();
                } else {
                    rt.heap.collect_minor();
                }
                let is = |i: u32, want: &str| {
                    let v = object::array_get(a, i).expect("an element");
                    assert!(string::is_latin1_text(v, want.as_bytes()), "{i} of {n}");
                };
                is(1, "old_1");
                for i in 0..n {
                    if i % 3 == 0 {
                        assert_eq!(object::array_get(a, i + 2), Some(int32_bits(i as i32)));
                    } else {
                        is(i + 2, &format!("young_{i}"));
                    }
                }
            }
        }
    }
}
