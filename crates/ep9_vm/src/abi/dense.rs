//! The dense-Array fast paths of four Array builtins (H20 part 2; route ARRAY-DENSE-FAST):
//! `shift`, and the element loops of `indexOf`, `lastIndexOf` and `includes`, on an Array
//! whose elements are in its dense store (kinds 0-5, H18).
//!
//! ```text
//! Cx::dense_shift          shift (§23.1.3.27) steps 2-9, in one move
//! Cx::dense_index_of       the step-10 loop of indexOf (§23.1.3.17)
//! Cx::dense_last_index_of  the step-8 loop of lastIndexOf (§23.1.3.20)
//! Cx::dense_includes       the step-10 loop of includes (§23.1.3.16)
//! ```
//!
//! Why the result is the spec's: an element of a dense store is an own data property (H18;
//! {w, e, c}, or {w, e} and {e} at an integrity level), so HasProperty and Get of it run no JS
//! and read no prototype. IsStrictlyEqual and SameValueZero run no JS and allocate nothing
//! (`conv::strict_equals`). A hole, and an index at or past `length`, is where the spec steps
//! read the prototype chain, where a getter or a proxy can run JS: the loops stop there
//! ([`DenseFind::Stop`]) and the builtin runs the spec steps for that index. None of these
//! methods is a GC point, and none runs JS, so the Array cannot change while one runs.
//!
//! The guards of [`Cx::dense_shift`], all read before the first write (a failed one changes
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
//! No guard reads the no-elements fuse (`shape::proto_index_keys`; a JetStream realm pops it):
//! with no hole, each Set of `shift` writes an element that exists, and each HasProperty and
//! Get stops at the own element. The kind of the Array does not change (the spec steps make it
//! holey: their Delete of the last index comes before the `length` cut).
//!
//! Each is a human fast path (FASTDIFF rows `array-dense-shift` and `array-dense-search`): with
//! `Cx::set_human_fast_paths(false)`, `dense_shift` gives `None` and a scan gives
//! `Stop(from)`, so the builtin runs only its spec steps.

use ep9_heap::CellPtr;

use super::{Cx, JsObject, Local};
use crate::frame::{HOLE, UNDEFINED};
use crate::object::{self, delems, elems, obj};
use crate::{call, conv, elements, kinds, shape};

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

impl<'s> Cx<'s> {
    /// Array.prototype.shift ( ) (§23.1.3.27) steps 2-9 on `o` after step 1, in one move:
    /// when `o` is an extensible Array that is not a prototype, with a dense store, a writable
    /// `length` and no hole below it, each element moves down one index, the last index goes,
    /// `length` becomes `length` - 1, and the result is the old element 0 (undefined for
    /// `length` 0, which changes nothing). The observable result is that of the spec steps.
    /// `None` if a guard fails (module docs): nothing changed, and the builtin runs the spec
    /// steps from step 2. Not a GC point; runs no JS.
    pub fn dense_shift(&mut self, o: impl Into<Local<'s, JsObject>>) -> Option<Local<'s>> {
        let a = o.into().bits();
        let rt = self.rt();
        if !call::human_fast_paths(rt)
            || !kinds::is_array(a)
            || shape::is_prototype_object(a)
            || !shape::is_extensible(shape::shape_of(a))
            || !elements::length_writable(a)
        {
            return None;
        }
        let store = Store::of(a)?;
        let len = object::array_len(a);
        if len == 0 {
            // Step 3: Set(O, "length", +0𝔽, true) on a writable `length` of 0 changes nothing.
            call::fast_hit!(10);
            return Some(Self::local(UNDEFINED));
        }
        if store.end < len || (0..len).any(|i| store.at(i).is_none()) {
            return None; // a hole: HasProperty of it reads the prototype chain
        }
        call::fast_hit!(10);
        // Step 4: first = Get(O, "0").
        let first = store.at(0).expect("no hole");
        // Steps 5-6: Set(O, k - 1, Get(O, k), true) for each k in 1..len: each index holds an
        // element, so no Delete of step 6.e runs.
        let at = |i: u32| elems::DATA + 8 * i as usize;
        if store.doubles {
            for k in 1..len {
                object::raw_set(store.cell, at(k - 1), object::raw_get(store.cell, at(k)));
            }
        } else {
            for k in 1..len {
                let v = object::rd(store.cell, at(k));
                object::wr(&rt.heap, store.cell, at(k - 1), v);
            }
        }
        // Steps 7-8: DeletePropertyOrThrow(O, len - 1), then Set(O, "length", len - 1): the
        // cut writes the hole at len - 1 and the new `length`, and keeps the kind. Not a GC
        // point (a cut allocates nothing; not a prototype, not a level).
        let cut = object::array_set_length(rt, a, len - 1);
        debug_assert!(cut, "the cut of an extensible dense Array");
        // Step 9.
        Some(Self::local(first))
    }

    /// The step-10 loop of Array.prototype.indexOf (§23.1.3.17) over the indices `from..to`
    /// of `o`, ascending, with IsStrictlyEqual: [`DenseFind::Found`] at the first element equal
    /// to `search`, [`DenseFind::Absent`] if no index of the range matches, else
    /// [`DenseFind::Stop`] at the first index whose spec steps it does not take (module docs).
    /// The result is that of the spec steps for the indices it answered. Not a GC point; runs
    /// no JS; does not poll.
    pub fn dense_index_of(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        search: impl Into<Local<'s>>,
        from: u64,
        to: u64,
    ) -> DenseFind {
        let want = Want::of(search.into().bits(), false);
        self.scan_up(o.into().bits(), want, from, to)
    }

    /// The step-10 loop of Array.prototype.includes (§23.1.3.16) over the indices `from..to`
    /// of `o`, ascending, with SameValueZero: as [`Cx::dense_index_of`], but NaN matches NaN.
    /// A hole stops the loop (Get of it reads the prototype chain). Not a GC point; runs no JS;
    /// does not poll.
    pub fn dense_includes(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        search: impl Into<Local<'s>>,
        from: u64,
        to: u64,
    ) -> DenseFind {
        let want = Want::of(search.into().bits(), true);
        self.scan_up(o.into().bits(), want, from, to)
    }

    /// The step-8 loop of Array.prototype.lastIndexOf (§23.1.3.20) over the indices `from`
    /// down to 0 of `o`, with IsStrictlyEqual: as [`Cx::dense_index_of`], in descending
    /// order. Not a GC point; runs no JS; does not poll.
    pub fn dense_last_index_of(
        &self,
        o: impl Into<Local<'s, JsObject>>,
        search: impl Into<Local<'s>>,
        from: u64,
    ) -> DenseFind {
        let a = o.into().bits();
        let want = Want::of(search.into().bits(), false);
        let Some(store) = self.search_store(a) else {
            return DenseFind::Stop(from);
        };
        let mut k = from;
        loop {
            match store.at_u64(k) {
                None => return DenseFind::Stop(k),
                Some(v) if want.matches(v) => return DenseFind::Found(k),
                Some(_) => {}
            }
            if k == 0 {
                return DenseFind::Absent;
            }
            k -= 1;
        }
    }

    /// The ascending loop of [`Cx::dense_index_of`] and [`Cx::dense_includes`].
    fn scan_up(&self, a: u64, want: Want, from: u64, to: u64) -> DenseFind {
        let Some(store) = self.search_store(a) else {
            return DenseFind::Stop(from);
        };
        for k in from..to {
            match store.at_u64(k) {
                None => return DenseFind::Stop(k),
                Some(v) if want.matches(v) => return DenseFind::Found(k),
                Some(_) => {}
            }
        }
        DenseFind::Absent
    }

    /// The dense store of `a` for a read-only loop: an Array with a dense kind (any integrity
    /// level: its elements are data properties too), while the human fast paths are on. Counts
    /// the FASTDIFF hit.
    fn search_store(&self, a: u64) -> Option<Store> {
        if !call::human_fast_paths(self.rt()) || !kinds::is_array(a) {
            return None;
        }
        let store = Store::of(a)?;
        call::fast_hit!(11);
        Some(store)
    }
}

/// The dense store of an Array, read once: no JS runs and no GC point comes while a fast path
/// holds it, so its cell, form and bound stay valid.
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
        const _: () = assert!(elems::DATA == delems::DATA);
        let off = elems::DATA + 8 * i as usize;
        if self.doubles {
            let bits = object::raw_get(self.cell, off);
            (bits != delems::HOLE).then(|| object::double_value(bits))
        } else {
            let v = object::rd(self.cell, off);
            (v != HOLE).then_some(v)
        }
    }

    /// [`Store::at`] for an index of the spec's range (up to 2^53 - 1).
    #[inline(always)]
    fn at_u64(&self, k: u64) -> Option<u64> {
        if k >= u64::from(self.end) {
            return None;
        }
        self.at(k as u32)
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

    /// True if the element `v` (a Value, not the hole) matches.
    #[inline(always)]
    fn matches(self, v: u64) -> bool {
        match self {
            Want::Bits(b) => v == b,
            Want::Number { x, nan } => {
                conv::as_number(v).is_some_and(|y| y == x || (nan && y.is_nan()))
            }
            Want::Other(s) => conv::strict_equals(s, v),
        }
    }
}
