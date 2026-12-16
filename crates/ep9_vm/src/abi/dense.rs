//! The dense-Array fast paths of four Array builtins and of one host form (H20 part 2; routes
//! ARRAY-DENSE-FAST and HH-10): `shift`, the element loops of `indexOf`, `lastIndexOf` and
//! `includes`, and the Set of numbers at a run of indices, on an Array whose elements are in its
//! dense store (kinds 0-5, H18).
//!
//! ```text
//! Cx::dense_shift          shift (§23.1.3.27) steps 2-9, in one move
//! Cx::dense_index_of       the step-10 loop of indexOf (§23.1.3.17)
//! Cx::dense_last_index_of  the step-8 loop of lastIndexOf (§23.1.3.20)
//! Cx::dense_includes       the step-10 loop of includes (§23.1.3.16)
//! Cx::set_index_numbers    Set of numbers at indices from..from+n (HH-10 B-1; the section at
//!                          the end; no poll; where a guard fails, the set_index loop runs)
//! ```
//!
//! Why the result is the spec's: an element of a dense store is an own data property (H18;
//! {w, e, c}, or {w, e} and {e} at an integrity level), so HasProperty and Get of it run no JS
//! and read no prototype. IsStrictlyEqual and SameValueZero run no JS and allocate nothing
//! (`conv::strict_equals`). A hole, and an index at or past `length`, is where the spec steps
//! read the prototype chain, where a getter or a proxy can run JS: the loops stop there
//! ([`DenseFind::Stop`]) and the builtin runs the spec steps for that index. None of the 4
//! `dense_*` methods allocates or runs JS, so the Array cannot change between two polls.
//!
//! Interrupt polls (DL M2-P2-POLL): the spec loop of each builtin takes one interrupt budget
//! unit per index (`Cx::poll_interrupt`), and the 4 `dense_*` methods take the same units, with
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
//! | no hole in `0..length` | HasProperty of a hole reads the prototype chain |
//!
//! The hole guard is read per budget-sized chunk, just before the chunk's move, so no read of
//! the whole store comes before a due poll. A hole in the first chunk is a failed guard. A hole
//! in a later chunk (each one comes after a poll) stops the move at it ([`DenseShift::Stop`]),
//! and the builtin's step 6 goes on from it: the indices below it hold elements, so the move
//! of each is the spec step. After a poll the chunk's check also reads index k - 1, the first
//! index the move writes: a change at the poll can make it a hole, and the Set of a hole reads
//! the prototype chain (an inherited setter, or a read-only property, can be there).
//!
//! No guard reads the no-elements fuse (`shape::proto_index_keys`; a JetStream realm pops it):
//! with no hole, each Set of `shift` writes an element that exists, and each HasProperty and
//! Get stops at the own element. The kind of the Array does not change (the spec steps make it
//! holey: their Delete of the last index comes before the `length` cut).
//!
//! Each is a human fast path (FASTDIFF rows `array-dense-shift` and `array-dense-search`): with
//! `Cx::set_human_fast_paths(false)`, `dense_shift` gives `None` and a scan gives
//! `Stop(from)`, so the builtin runs only its spec steps.

use ep9_heap::CellPtr;
use ep9_value::{JsResult, Throw};

use super::{Cx, JsObject, Local};
use crate::frame::{HOLE, UNDEFINED};
use crate::object::{self, delems, elems, obj};
use crate::runtime::Runtime;
use crate::{call, conv, elements, interp, kinds, shape};

/// The answer of a dense element loop ([`Cx::dense_index_of`], [`Cx::dense_last_index_of`],
/// [`Cx::dense_includes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DenseFind {
    /// The first index, in the order of the loop, whose element matches.
    Found(u64),
    /// No index of the range matches, and each one holds an element.
    Absent,
    /// Each index before this one (in the order of the loop) holds an element that does not
    /// match; this one is a hole or is at or past `length`, or the object is not an Array with
    /// a dense store (then it is the first index of the range). The caller runs the spec steps
    /// for this index.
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
    /// `length` and no hole below it, each element moves down one index, the last index goes,
    /// `length` becomes `length` - 1, and the result is the old element 0 (undefined for
    /// `length` 0, which changes nothing): [`DenseShift::Done`]. The observable result is that
    /// of the spec steps. `None` if a guard fails (module docs): nothing changed, and the
    /// builtin runs the spec steps from step 2. One interrupt budget unit per index of step 6,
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
        // Step 4: first = Get(O, "0") (a hole there reads the prototype chain).
        let Some(v0) = store.at(0) else {
            return Ok(None);
        };
        let first = Self::local(v0);
        // Steps 5-6: Set(O, k - 1, Get(O, k), true) for each k in 1..len, in budget-sized
        // chunks (module docs). Each index of a chunk holds an element (checked just before
        // its move), so no Delete of step 6.e runs. The first chunk's check comes before any
        // write: a hole there changes nothing.
        let mut n = self.free_units().min(u64::from(len - 1)) as u32;
        let mut end = store.movable(1, 1 + n, false);
        if end < 1 + n {
            return Ok(None);
        }
        call::fast_hit!(10);
        let mut k = 1;
        loop {
            store.shift_down(self.rt(), k, end);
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
            end = store.movable(k, k + n, true);
        }
        // Steps 7-8: DeletePropertyOrThrow(O, len - 1), then Set(O, "length", len - 1): the
        // cut writes the hole at len - 1 and the new `length`, and keeps the kind. Not a GC
        // point (a cut allocates nothing; not a prototype, not a level).
        let cut = object::array_set_length(self.rt(), a, len - 1);
        debug_assert!(cut, "the cut of an extensible dense Array");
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
        self.scan_up(o.into().bits(), want, from, to)
    }

    /// The step-10 loop of Array.prototype.includes (§23.1.3.16) over the indices `from..to`
    /// of `o`, ascending, with SameValueZero: as [`Cx::dense_index_of`], but NaN matches NaN.
    /// A hole stops the loop (Get of it reads the prototype chain). The interrupt budget units
    /// and polls of [`Cx::dense_index_of`].
    pub fn dense_includes(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        search: impl Into<Local<'s>>,
        from: u64,
        to: u64,
    ) -> JsResult<DenseFind> {
        let want = Want::of(search.into().bits(), true);
        self.scan_up(o.into().bits(), want, from, to)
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
        if from >= u64::from(store.end) {
            return Ok(DenseFind::Stop(from)); // no element at `from`
        }
        // The indices below `hi` are left, read from `hi - 1` down.
        let mut hi = from + 1;
        loop {
            let lo = hi - self.free_units().min(hi);
            let hit = store.find_down(want, lo, hi);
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

    /// The ascending loop of [`Cx::dense_index_of`] and [`Cx::dense_includes`].
    fn scan_up(&mut self, a: u64, want: Want, from: u64, to: u64) -> JsResult<DenseFind> {
        let Some(mut store) = search_store(self.rt(), a) else {
            return Ok(DenseFind::Stop(from));
        };
        call::fast_hit!(11);
        let mut k = from;
        while k < to {
            let end = to.min(k.saturating_add(self.free_units()));
            let hit = store.find_up(want, k, end);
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
        (self.cx.budget - 1).max(0) as u64
    }

    /// The poll for the next index of a dense loop, whose unit uses the budget up (the budget
    /// is at or below 1, [`Cx::free_units`] is 0): the poll that `Cx::poll_interrupt` makes
    /// for that unit, before the index's step. `Err(Throw)` with the termination pending if the
    /// isolate must stop. The poll sets a new budget, and the index's unit came out of the old
    /// one; the next chunk (or the builtin's spec step at a stop) takes that unit again, so the
    /// new budget gets it back: the count stays one unit per index.
    #[cold]
    #[inline(never)]
    fn poll_before_unit(&mut self) -> JsResult<()> {
        self.cx.budget -= 1;
        debug_assert!(self.cx.budget <= 0);
        if interp::slow::interrupt(self.cx, core::ptr::null_mut()) == 0 {
            return Err(Throw);
        }
        self.cx.budget += 1;
        Ok(())
    }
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

/// The dense store of an Array, read once: no JS runs and nothing allocates while a fast path
/// holds it, so its cell, form and bound stay valid up to the next interrupt poll (after which
/// the fast path reads it again).
#[derive(Clone, Copy)]
struct Store {
    /// The elements cell (an ELEMENTS or ELEMENTS_DOUBLE cell); unread when `end` is 0.
    cell: CellPtr,
    /// The cell holds raw f64 words (the DOUBLE kinds), not Values.
    doubles: bool,
    /// min(`length`, capacity): an index at or past it has no element.
    end: u32,
}

impl Store {
    /// The dense store of the Array `a` if its kind is dense (0-5): its cell and the bound
    /// below which an index can hold an element. `None` for DICTIONARY. Not a GC point.
    fn of(a: u64) -> Option<Store> {
        debug_assert!(kinds::is_array(a));
        match elements::storage(elements::kind_of(a)) {
            Some(elements::Storage::Values | elements::Storage::Doubles) => {}
            _ => return None,
        }
        let e = object::rd(object::cell(a), obj::ELEMENTS);
        if e == UNDEFINED {
            // No cell: every index is a hole (or the Array is empty). The cell field of a
            // Store with `end` 0 is never read; the Array's own cell stands in.
            return Some(Store {
                cell: object::cell(a),
                doubles: false,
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
    /// one holds an element that does not match.
    #[inline(always)]
    fn find_up(&self, want: Want, from: u64, to: u64) -> Option<DenseFind> {
        self.find(want, from..to)
    }

    /// [`Store::find_up`] over `lo..hi`, descending (from `hi - 1` down to `lo`).
    #[inline(always)]
    fn find_down(&self, want: Want, lo: u64, hi: u64) -> Option<DenseFind> {
        self.find(want, (lo..hi).rev())
    }

    /// The loop of [`Store::find_up`] and [`Store::find_down`] over the indices `ks`: one loop
    /// per form of `want` and of the store, so neither is tested per element.
    #[inline(always)]
    fn find(&self, want: Want, ks: impl Iterator<Item = u64>) -> Option<DenseFind> {
        match want {
            Want::Bits(b) => self.find_by(ks, |v| v == b),
            // IsStrictlyEqual and SameValueZero of numbers: +0 equals -0; NaN equals nothing.
            Want::Number { x, nan: false } => self.find_by(ks, |v| conv::as_number(v) == Some(x)),
            // SameValueZero(NaN, y): y is NaN.
            Want::Number { nan: true, .. } => {
                self.find_by(ks, |v| conv::as_number(v).is_some_and(f64::is_nan))
            }
            Want::Other(s) => self.find_by(ks, |v| conv::strict_equals(s, v)),
        }
    }

    /// [`Store::find`] with the compare `matches`.
    #[inline(always)]
    fn find_by(
        &self,
        ks: impl Iterator<Item = u64>,
        matches: impl Fn(u64) -> bool,
    ) -> Option<DenseFind> {
        if self.doubles {
            self.find_in::<true>(ks, matches)
        } else {
            self.find_in::<false>(ks, matches)
        }
    }

    /// [`Store::find_by`] on a store of the form `DOUBLES`.
    #[inline(always)]
    fn find_in<const DOUBLES: bool>(
        &self,
        ks: impl Iterator<Item = u64>,
        matches: impl Fn(u64) -> bool,
    ) -> Option<DenseFind> {
        for k in ks {
            let e = if k < u64::from(self.end) {
                self.at_form::<DOUBLES>(k as u32)
            } else {
                None
            };
            match e {
                None => return Some(DenseFind::Stop(k)),
                Some(v) if matches(v) => return Some(DenseFind::Found(k)),
                Some(_) => {}
            }
        }
        None
    }

    /// The check of a chunk of step 6 of `shift`, the indices k of `from..to` (`from` at least
    /// 1), before its move: the first index of them that holds no element (a hole, or at or
    /// past `end`), else `to`. Step 6 for each index below it reads and writes own elements,
    /// so [`Store::shift_down`] moves them; HasProperty of the index it gives reads the
    /// prototype chain. With `target` (after a poll): `from` if index `from - 1`, the first
    /// index the move writes, holds no element (the Set of a hole reads the prototype chain;
    /// each later index the move writes is one this checks). One loop per store form.
    fn movable(&self, from: u32, to: u32, target: bool) -> u32 {
        if target && self.at(from - 1).is_none() {
            return from;
        }
        // At or past `end` no index holds an element (a cut of `length` at a poll can put
        // `end` below `from`: then `from`).
        let stop = to.min(self.end).max(from);
        let hole = if self.doubles {
            (from..stop).find(|&i| self.at_form::<true>(i).is_none())
        } else {
            (from..stop).find(|&i| self.at_form::<false>(i).is_none())
        };
        hole.unwrap_or(stop)
    }

    /// Step 6 of `shift` for each k of `from..to`, which [`Store::movable`] checked:
    /// Set(O, k - 1, Get(O, k)) moves element k down one index (a Value through the store
    /// barrier, a DOUBLE word as it is). No check per index.
    fn shift_down(&self, rt: &Runtime, from: u32, to: u32) {
        // `to` = `from` (no move) can be past `end` after a cut of `length` at a poll.
        debug_assert!(1 <= from && from <= to && (to == from || to <= self.end));
        // The loops run over the index j = k - 1 that each move writes (no wrap: the
        // compiler then sees one forward copy).
        let at = |j: usize| elems::DATA + 8 * j;
        let (lo, hi) = (from as usize - 1, to as usize - 1);
        if self.doubles {
            for j in lo..hi {
                object::raw_set(self.cell, at(j), object::raw_get(self.cell, at(j + 1)));
            }
        } else {
            for j in lo..hi {
                let v = object::rd(self.cell, at(j + 1));
                object::wr(&rt.heap, self.cell, at(j), v);
            }
        }
    }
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
    /// A string or a BigInt: `conv::strict_equals` (equal text or value; allocates nothing).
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
            call::fast_hit!(20);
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
