//! The iterator protocol on the builtin ABI (H20 ABI-3): `get_iterator`,
//! `get_iterator_from_method`, `iterator_step_value` and `iterator_close` over an
//! [`IteratorRecord`].
//!
//! ```text
//! let mut rec = cx.get_iterator(iterable)?;          GetIterator(obj, sync)
//! while let Some(v) = cx.iterator_step_value(&mut rec)? {   IteratorStepValue: done -> None
//!     if let Err(t) = work(cx, v) {                  an abrupt completion of the loop body
//!         return cx.iterator_close(&rec, Err(t));    IteratorClose: calls `return`, keeps `t`
//!     }
//! }
//! ```
//!
//! The record holds `Local`s, so it is stack-only (H20 R2): `cargo xtask gc-lint` derives
//! that from its fields, and a `Vec<IteratorRecord>` is a finding. These are the spec steps
//! over ObjectOps; the interpreter's own GetIterator (`interp/slow/iter.rs`) adds fast paths
//! for the built-in array and string iterators, which give the same values.
//!
//! ITER-DIRECT (row `iter-direct` of `ep9_builtins/tests/fastpath_diff.rs`): two calls of built-in
//! functions run in place, with the human fast paths on:
//!
//! ```text
//! GetIteratorFromMethod   method is %Array.prototype.values%, obj an object
//!                           ──> a new array ITERATOR cell, no call
//! IteratorStepValue       next is %ArrayIteratorPrototype%.next and iterator an array ITERATOR
//!                         cell (tested once: a record keeps both), and in this step the cell is
//!                         of kind value over an Array:
//!                           index at or past `length`   ──> done; the cell is done too
//!                           element `index` is there    ──> that element; the cell's index + 1
//!                           a hole, a sparse array      ──> the call
//!                         a finished cell               ──> done
//!                         any other object or kind      ──> the call
//! ```
//!
//! Why a step in place gives what the call gives: the call would run these steps on the same cell
//! (`natives::iterator_next`) and put the value into a new ordinary object with the own data
//! properties `value` and `done`, which IteratorStepValue then reads. An element that is there is
//! an own data property, and so is the `length` of an Array. So no JS runs, and no JS sees the
//! object. The test reads the two functions themselves, not the properties that held them: the
//! Gets of `@@iterator` and of `next` run as written, so a changed method or `next` is found there.

use ep9_value::{JsResult, Throw};

use super::callback::form_of_no_argument;
use super::ready::{self, At, Builtin};
use super::walk::COLLECTION_IDS;
use super::{Args, Cx, HostFn, JsObject, Local, ObjectClass};
use crate::builtins::BuiltinId;
use crate::conv::describe;
use crate::frame::{UNDEFINED, int32_bits};
use crate::runtime::{Atom, Root, Runtime};
use crate::symbol::{self, WellKnownSymbol};
use crate::{call, elements, interp, kinds, natives, object, property};

/// An Iterator Record (§7.4.1): the iterator object, its `next` method and whether it is done.
/// Stack-only (H20 R2): keep it in a Rust local, never in Rust heap memory.
#[derive(Debug)]
pub struct IteratorRecord<'s> {
    iterator: Local<'s, JsObject>,
    next_method: Local<'s>,
    done: bool,
    /// ITER-DIRECT: `next_method` is the built-in `next` of the array iterators, and `iterator` is
    /// one of them.
    direct: bool,
}

impl<'s> IteratorRecord<'s> {
    /// `[[Iterator]]`.
    pub fn iterator(&self) -> Local<'s, JsObject> {
        self.iterator
    }

    /// `[[NextMethod]]`: the value `next` had when the iterator was made (any value).
    pub fn next_method(&self) -> Local<'s> {
        self.next_method
    }

    /// `[[Done]]`: true once a step reported done or threw.
    pub fn is_done(&self) -> bool {
        self.done
    }
}

/// The `kind` of CreateArrayIterator (`sec-createarrayiterator`): what each step of an Array
/// Iterator gives for index `i` of its object. The names are those of the methods that use
/// each kind (`keys`, `values`, `entries`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrayIterKind {
    /// kind key: `i`.
    Keys,
    /// kind value: the element `i`.
    Values,
    /// kind key+value: the array `[i, element]`.
    Entries,
}

impl<'s> Cx<'s> {
    /// GetIterator(obj, sync) (§7.4.4): GetMethod(obj, @@iterator), then
    /// [`Cx::get_iterator_from_method`]. TypeError "x is not iterable" for undefined, null and
    /// a value whose `@@iterator` is not callable.
    pub fn get_iterator(&mut self, obj: impl Into<Local<'s>>) -> JsResult<IteratorRecord<'s>> {
        let obj = obj.into();
        // 2.a. Let method be ? GetMethod(obj, %Symbol.iterator%) (GetV throws for undefined
        // and null; the message is the one of the interpreter's GetIterator).
        if obj.is_undefined_or_null() {
            return Err(self.not_iterable(obj));
        }
        let rt = self.rt();
        let known = if obj.is_object() && call::human_fast_paths(rt) {
            ready::of(rt).iterator_above(rt, obj.bits())
        } else {
            None
        };
        let method: Local<'s> = Self::local(match known {
            Some(m) => m,
            None => {
                let key = symbol::well_known(rt, WellKnownSymbol::Iterator);
                property::get(self.cx, obj.bits(), key)?
            }
        });
        // 3. If method is undefined, throw a TypeError exception. (GetMethod step 3: a
        // non-callable method is a TypeError too.)
        if !method.is_callable() {
            return Err(self.not_iterable(obj));
        }
        // 4. Return ? GetIteratorFromMethod(obj, method).
        self.get_iterator_from_method(obj, method)
    }

    /// GetIteratorFromMethod(obj, method) (§7.4.3): calls `method` with `obj` as `this`; the
    /// result must be an object, whose `next` the record keeps.
    pub fn get_iterator_from_method(
        &mut self,
        obj: impl Into<Local<'s>>,
        method: impl Into<Local<'s>>,
    ) -> JsResult<IteratorRecord<'s>> {
        let (obj, method) = (obj.into(), method.into());
        // 1. Let iterator be ? Call(method, obj).
        let iterator = if obj.is_object()
            && is_vm_function(self.rt(), method.bits(), natives::vm::ARRAY_VALUES)
        {
            // The steps of `values`: CreateArrayIterator(? ToObject(this value), value).
            Self::local(natives::new_array_iterator(self.rt(), obj.bits()))
        } else {
            self.call(method, obj, &[])?
        };
        // 2. If iterator is not an Object, throw a TypeError exception.
        let Some(iterator) = iterator.as_object() else {
            return Err(
                self.throw_type_error("Result of the Symbol.iterator method is not an object")
            );
        };
        // 3. Let nextMethod be ? Get(iterator, "next").
        let next = self.atom(Atom::Next);
        let next_method = self.get(iterator, next)?;
        // 4-5. The record, [[Done]] false.
        let direct = is_array_iterator(iterator.bits())
            && is_vm_function(self.rt(), next_method.bits(), natives::vm::ITERATOR_NEXT);
        Ok(IteratorRecord {
            iterator,
            next_method,
            done: false,
            direct,
        })
    }

    /// IteratorStepValue(iteratorRecord) (§7.4.10): the next value, or `None` once the
    /// iterator is done. Any throw (from `next`, a result that is not an object, its `done` or
    /// `value` getter) sets `[[Done]]`, so the caller must not close the iterator then. A
    /// record that is already done gives `None` without a call. Each step takes one interrupt
    /// budget unit: a host `next` never polls.
    pub fn iterator_step_value(
        &mut self,
        rec: &mut IteratorRecord<'s>,
    ) -> JsResult<Option<Local<'s>>> {
        if rec.done {
            return Ok(None);
        }
        self.cx.budget -= 1;
        if self.cx.budget <= 0 && interp::slow::interrupt(self.cx, core::ptr::null_mut()) == 0 {
            rec.done = true;
            return Err(Throw);
        }
        if rec.direct
            && let Some(next) = direct_step(rec.iterator.bits())
        {
            rec.done = next.is_none();
            return Ok(next.map(Self::local));
        }
        let r = self.step(rec);
        if !matches!(r, Ok(Some(_))) {
            rec.done = true;
        }
        r
    }

    /// The number of values that `rec` still gives if no JS changes its Array meanwhile, for the
    /// size of a list. 0 if it is not known: not a direct record (ITER-DIRECT) over an Array with a
    /// dense store for its whole `length`. Not a GC point; runs no JS.
    pub(crate) fn iterator_rest(&self, rec: &IteratorRecord<'s>) -> u32 {
        if !rec.direct || rec.done {
            return 0;
        }
        let (target, i) = object::iterator_state(rec.iterator.bits());
        if !kinds::is_array(target) || elements::dict_of(target).is_some() {
            return 0;
        }
        let len = object::array_len(target);
        // An array of a length alone (`new Array(n)`) has no store.
        let store = object::rd(object::cell(target), object::obj::ELEMENTS);
        if store == UNDEFINED
            || (object::rd_i32(object::cell(store), object::elems::CAPACITY) as u32) < len
        {
            return 0;
        }
        len.saturating_sub(i)
    }

    /// IteratorStepValue steps 1-6 (IteratorNext, IteratorComplete, IteratorValue); the
    /// caller sets `[[Done]]` on a throw or done.
    fn step(&mut self, rec: &IteratorRecord<'s>) -> JsResult<Option<Local<'s>>> {
        self.step_result(rec.iterator, rec.next_method)
    }

    /// IteratorStepValue (§7.4.10) of the record { `iterator`, `next`, false } that the caller keeps as two
    /// values (the iterator helpers): the next value, or `None` at the end. A throw means the iterator is
    /// done: the caller must not close it. One interrupt budget unit. GC point; runs JS.
    pub fn step_value(
        &mut self,
        iterator: impl Into<Local<'s, JsObject>>,
        next: impl Into<Local<'s>>,
    ) -> JsResult<Option<Local<'s>>> {
        let (iterator, next) = (iterator.into(), next.into());
        self.poll_interrupt()?;
        if is_array_iterator(iterator.bits())
            && is_vm_function(self.rt(), next.bits(), natives::vm::ITERATOR_NEXT)
            && let Some(v) = direct_step(iterator.bits())
        {
            return Ok(v.map(Self::local));
        }
        self.step_result(iterator, next)
    }

    /// True if `it` is a Map Iterator or a Set Iterator, and `next` the `next` of its class in the current realm.
    #[inline(always)]
    fn is_collection_step(&self, it: u64, next: u64) -> bool {
        let class = object::slot_class(it);
        let (kept, id) = if class == Some(ObjectClass::SetIterator.id()) {
            (Builtin::SetNext, COLLECTION_IDS.set_next)
        } else if class == Some(ObjectClass::MapIterator.id()) {
            (Builtin::MapNext, COLLECTION_IDS.map_next)
        } else {
            return false;
        };
        let rt = self.rt();
        call::human_fast_paths(rt) && ready::of(rt).builtin(rt, kept, id) == Some(next)
    }

    /// GetIteratorDirect(`obj`) (§7.4.2): Get(`obj`, "next"). GC point; may run JS.
    pub fn next_method(&mut self, obj: impl Into<Local<'s, JsObject>>) -> JsResult<Local<'s>> {
        let next = self.atom(Atom::Next);
        self.get(obj.into(), next)
    }

    /// GetIterator(`obj`, sync) (§7.4.4) of an object whose `@@iterator` is the realm's
    /// `%Array.prototype.values%`, found with no JS run: the new iterator and its `next`. `None` (nothing is done)
    /// for any other value. GC point; runs no JS.
    pub fn array_iterator_of(
        &mut self,
        obj: impl Into<Local<'s>>,
    ) -> Option<(Local<'s, JsObject>, Local<'s>)> {
        let (rt, obj) = (self.rt(), obj.into().bits());
        if !kinds::is_object(obj) || !call::human_fast_paths(rt) {
            return None;
        }
        let ready = ready::of(rt);
        let method = ready.iterator_above(rt, obj)?;
        if !is_vm_function(rt, method, natives::vm::ARRAY_VALUES) {
            return None;
        }
        let proto = rt.root(Root::ArrayIteratorPrototype);
        let (next, false) = ready.own(rt, At::ArrayNext, proto, rt.atom(Atom::Next))? else {
            return None;
        };
        // GC point: `next` lives in a Rust local (CSS).
        let it = natives::new_array_iterator(rt, obj);
        Some((Self::local(it), Self::local(next)))
    }

    /// True if `f` is a function of the current realm that runs the host function `h`, so the steps of `h` in this
    /// realm are those of a call of `f`. False with the human fast paths off. Not a GC point.
    #[inline(always)]
    pub fn runs_host(&self, f: impl Into<Local<'s>>, h: HostFn) -> bool {
        let f = f.into().bits();
        kinds::is_function(f)
            && object::function_info(f)
                .host
                .is_some_and(|g| core::ptr::fn_addr_eq(g, h))
            && object::function_realm(f) == self.cx.realm
            && call::human_fast_paths(self.rt())
    }

    /// IteratorStep (§7.4.9) of the same record: false at the end. `value` of the result is not read.
    pub fn step_only(
        &mut self,
        iterator: impl Into<Local<'s, JsObject>>,
        next: impl Into<Local<'s>>,
    ) -> JsResult<bool> {
        let (iterator, next) = (iterator.into(), next.into());
        self.poll_interrupt()?;
        let (it, f) = (iterator.bits(), next.bits());
        // (an own data property `value`, which nothing reads, is no difference)
        if is_array_iterator(it)
            && is_vm_function(self.rt(), f, natives::vm::ITERATOR_NEXT)
            && let Some(v) = direct_step(it)
        {
            return Ok(v.is_some());
        }
        if self.is_collection_step(it, f) {
            return Ok(self.iterator_step(it)?.is_some());
        }
        let result = self.next_result(iterator, next)?;
        if let Some((_, done)) = object::iter_result_parts(self.rt(), result.bits()) {
            return Ok(!done);
        }
        self.is_a_step(result)
    }

    /// IteratorStepValue steps 1-6 (IteratorNext, IteratorComplete, IteratorValue).
    fn step_result(
        &mut self,
        iterator: Local<'s, JsObject>,
        next: Local<'s>,
    ) -> JsResult<Option<Local<'s>>> {
        if self.is_collection_step(iterator.bits(), next.bits()) {
            // The steps of `next` on this iterator, with no object for the result.
            return self.iterator_step(iterator.bits());
        }
        let result = self.next_result(iterator, next)?;
        // An object as the engine makes it: two data properties.
        if let Some((value, done)) = object::iter_result_parts(self.rt(), result.bits()) {
            return Ok((!done).then(|| Self::local(value)));
        }
        if !self.is_a_step(result)? {
            return Ok(None);
        }
        // IteratorValue: ? Get(iterResult, "value").
        let value = self.atom(Atom::ValueKey);
        self.get(result, value).map(Some)
    }

    /// IteratorNext (§7.4.6): Call(nextMethod, iterator); the result must be an object.
    fn next_result(
        &mut self,
        iterator: Local<'s, JsObject>,
        next: Local<'s>,
    ) -> JsResult<Local<'s, JsObject>> {
        let result = match form_of_no_argument(self.cx, next.bits(), iterator.bits()) {
            Some(r) => Self::local(r),
            None => self.call(next, iterator, &[])?,
        };
        result.as_object().ok_or_else(|| {
            let shown = crate::site_text::shown(self.cx, result.bits());
            self.throw_type_error(&format!("Iterator result {shown} is not an object"))
        })
    }

    /// IteratorComplete (§7.4.7): false if ToBoolean(? Get(`result`, "done")).
    pub(super) fn is_a_step(&mut self, result: Local<'s, JsObject>) -> JsResult<bool> {
        let done = self.atom(Atom::Done);
        let done = self.get(result, done)?;
        Ok(!self.to_boolean(done))
    }

    /// IteratorClose(iteratorRecord, completion) (§7.4.11): calls the iterator's `return`
    /// method, if any, and gives `completion` back. A throw completion (`Err`, with its
    /// exception pending) wins over anything `return` does; for a normal one, a throw from
    /// `return` or a result that is not an object is the result. While the isolate terminates,
    /// a throw completion passes on without running `return`.
    pub fn iterator_close<T>(
        &mut self,
        rec: &IteratorRecord<'s>,
        completion: JsResult<T>,
    ) -> JsResult<T> {
        let rt = self.rt();
        if completion.is_err() && rt.terminating.get() {
            return completion;
        }
        // The pending exception of a throw completion waits in a Rust local (a root by the
        // stack scan) while `return` runs, which needs no pending exception (R4).
        let saved = if completion.is_err() {
            rt.take_pending()
        } else {
            0
        };
        // 3-4. innerResult = Completion(GetMethod(iterator, "return")), then its call.
        let inner = self.call_return(rec.iterator);
        // 5. If completion is a throw completion, return ? completion.
        if completion.is_err() {
            if inner.is_err() {
                rt.take_pending();
            }
            rt.throw_value(saved);
            return completion;
        }
        // 6. If innerResult is a throw completion, return ? innerResult.
        // 7. If innerResult.[[Value]] is not an Object, throw a TypeError exception.
        match inner? {
            None => {}
            Some(r) if r.is_object() => {}
            Some(r) => {
                let msg = format!("Iterator result {} is not an object", describe(r.bits()));
                return Err(self.throw_type_error(&msg));
            }
        }
        // 8. Return ? completion.
        completion
    }

    /// CreateArrayIterator(array, kind) (`sec-createarrayiterator`): a new Array Iterator over
    /// the object `o`, with prototype `%ArrayIteratorPrototype%` of the current realm, for
    /// `keys`, `values` and `entries` of `%TypedArray.prototype%`. Its `next`
    /// (`%ArrayIteratorPrototype%.next`) reads the length of `o` at each step: the closure
    /// reads TypedArrayLength for a TypedArray (a TypeError when it is out of bounds;
    /// TypedArray TA-4 R3 adds that arm), else `LengthOfArrayLike`. GC point.
    pub fn create_array_iterator(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        kind: ArrayIterKind,
    ) -> Local<'s, JsObject> {
        let o = o.into().bits();
        debug_assert!(kinds::is_object(o), "CreateArrayIterator of a non-object");
        let k = match kind {
            ArrayIterKind::Keys => object::iter_kind::KEYS,
            ArrayIterKind::Values => object::iter_kind::VALUES,
            ArrayIterKind::Entries => object::iter_kind::ENTRIES,
        };
        let rt = self.rt();
        // 1-2. The closure and CreateIteratorFromClosure(closure, "%ArrayIteratorPrototype%",
        //      %ArrayIteratorPrototype%): one ITERATOR cell with the object, index 0 and kind
        //      (`natives::new_array_iterator_of_kind`). `o` lives in a Rust local (the stack scan).
        Self::local(natives::new_array_iterator_of_kind(rt, o, k))
    }

    /// CreateIteratorResultObject(value, done) (§7.4.14): a new ordinary object of the current
    /// realm's `%Object.prototype%` with the own data properties `value` and `done`, in this
    /// order, both writable, enumerable and configurable. It runs no user code and cannot throw.
    /// The results of a realm have one shape, also those of the engine's own iterators and
    /// generators, so an inline cache sees one shape; but not while `object::new_iter_result` runs
    /// the spec steps (no free place in the shape tree, or the fast paths off). GC point.
    pub fn create_iterator_result(
        &mut self,
        value: impl Into<Local<'s>>,
        done: bool,
    ) -> Local<'s, JsObject> {
        // `value` lives in a Rust local (the stack scan).
        let value = value.into().bits();
        Self::local(object::new_iter_result(self.rt(), value, done))
    }

    /// `Array.prototype.toString ( )` (`sec-array.prototype.tostring`) with `this`: ? ToObject,
    /// ? Get(array, "join"), then ? Call(join, array), or, when `join` is not callable, the
    /// intrinsic `%Object.prototype.toString%` itself (never the live `Object.prototype`
    /// property). For `%TypedArray%.prototype.toString`, whose initial value is
    /// `%Array.prototype.toString%` (`sec-%typedarray%.prototype.tostring`). GC point; may run
    /// user code.
    pub fn array_prototype_to_string(
        &mut self,
        this: Local<'s>,
        args: Args<'s>,
        new_target: Local<'s>,
    ) -> JsResult<Local<'s>> {
        crate::natives::array_to_string(self, this, args, new_target)
    }

    /// GetMethod(iterator, "return") (§7.3.10, as `interp/slow/iter.rs` cites it) and, if there is one, its call: `None` if the
    /// method is undefined or null (IteratorClose step 4.b).
    fn call_return(&mut self, iterator: Local<'s, JsObject>) -> JsResult<Option<Local<'s>>> {
        let key = self.atom(Atom::Return);
        let method = self.get(iterator, key)?;
        if method.is_undefined_or_null() {
            return Ok(None);
        }
        if !method.is_callable() {
            let msg = format!("{} is not a function", describe(method.bits()));
            return Err(self.throw_type_error(&msg));
        }
        self.call(method, iterator, &[]).map(Some)
    }

    /// The TypeError of GetIterator for a value without a callable `@@iterator`.
    fn not_iterable(&mut self, v: Local<'s>) -> Throw {
        crate::site_text::value_not_iterable(self.cx, v.bits())
    }
}

/// One step of the sync iterator `it` with the method `next`, if they are an array iterator and the
/// built-in `next` of the current realm and no JS can run in it (`direct_step`): (value, done). `None`:
/// nothing changed, and the caller calls `next`. For the async-from-sync iterators (`generator.rs`).
/// Not a GC point.
#[inline]
pub(crate) fn step_builtin(rt: &Runtime, it: u64, next: u64) -> Option<(u64, bool)> {
    if !is_array_iterator(it) || !is_vm_function(rt, next, natives::vm::ITERATOR_NEXT) {
        return None;
    }
    direct_step(it).map(|v| (v.unwrap_or(UNDEFINED), v.is_none()))
}

/// True if `f` is the function object of VM builtin `index` in this realm and the human fast paths
/// are on. Not a GC point.
#[inline(always)]
pub(super) fn is_vm_function(rt: &Runtime, f: u64, index: u16) -> bool {
    let kept = match index {
        natives::vm::ARRAY_VALUES => Builtin::ArrayValues,
        natives::vm::ITERATOR_NEXT => Builtin::ArrayNext,
        _ => unreachable!("a builtin of the array iterators"),
    };
    call::human_fast_paths(rt)
        && ready::of(rt).builtin(rt, kept, BuiltinId::new(natives::VM_BLOCK, index)) == Some(f)
}

/// True if `it` is an ITERATOR cell of an array iterator (a string iterator holds a string).
fn is_array_iterator(it: u64) -> bool {
    object::is_iterator(it) && !kinds::is_string(object::iterator_state(it).0)
}

/// ITER-DIRECT: one step of `%ArrayIteratorPrototype%.next` on the array ITERATOR cell `it`, if no
/// JS can run in it: `Some(None)` = done. `None` if the caller must call `next`; then nothing
/// changed. Not a GC point.
#[inline]
fn direct_step(it: u64) -> Option<Option<u64>> {
    let (target, i) = object::iterator_state(it);
    if !kinds::is_array(target) || object::iterator_kind(it) != object::iter_kind::VALUES {
        // Completed, by an earlier step of other code too. `next` that runs (null) is the call's.
        return (target == UNDEFINED).then_some(None);
    }
    // Neither word is a cell: no barrier (E1).
    let set = |at: usize, v: u64| object::init(object::cell(it), at, v);
    if i >= object::array_len(target) {
        set(object::iter::ITERATED, UNDEFINED);
        return Some(None);
    }
    let v = object::array_get(target, i)?;
    set(object::iter::NEXT, int32_bits(i.wrapping_add(1) as i32));
    Some(Some(v))
}

impl<'s> IteratorRecord<'s> {
    /// The record { `iterator`, `next_method`, false } (§7.4.1) of an iterator that a flow kept as two items
    /// of its state (`abi/host_flow.rs`).
    pub fn of(
        iterator: Local<'s, JsObject>,
        next_method: impl Into<Local<'s>>,
    ) -> IteratorRecord<'s> {
        IteratorRecord {
            iterator,
            next_method: next_method.into(),
            done: false,
            direct: false,
        }
    }
}
