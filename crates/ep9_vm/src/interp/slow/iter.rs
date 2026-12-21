//! Iteration, spread, the arguments object and for-in.
//!
//! ```text
//! GetIterator(obj) (0x8f: for-of, array destructuring, spread elements after the first)
//!   method = GetMethod(obj, @@iterator)       undefined, null or not callable -> TypeError
//!                                             "x is not iterable"
//!   method is %Array.prototype.values%, obj an object        -> a new array ITERATOR cell
//!   method is %String.prototype[@@iterator]%, obj a string   -> a new string ITERATOR cell
//!   else iterator = Call(method, obj)         not an object -> TypeError
//!   (BytecodeGen then loads `next` and calls it each step)
//! CreateArrayFromIterable(obj) (0x6f: `[...obj]`)
//!   the same method lookup; while `next` of the iterator's prototype is also the intrinsic
//!   (an own data property): an Array is copied element by element (holes read through
//!   [[Get]]), a string is split into code points, an in-bounds TypedArray whose method is
//!   %TypedArray.prototype.values% is copied element by element; else the generic IteratorStep
//!   loop
//! ```
//!
//! The fast paths give the same values as the protocol: the cells are what `values` and
//! `[@@iterator]` return, and the copy loops are the steps of their `next` (natives.rs). The
//! intrinsic test (`builtins::existing_function`) runs once per GetIterator, not per step.

use ep9_value::Throw;

use crate::abi::copy_elements;
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::call;
use crate::conv::{Res, describe, num, to_boolean};
use crate::error::{FrameRef, throw_error};
use crate::frame::{NULL, UNDEFINED};
use crate::interp::Cx;
use crate::key::Probe;
use crate::kinds::is_callable;
use crate::natives;
use crate::object::{self, is_array, is_object, is_string};
use crate::property;
use crate::props;
use crate::runtime::{Atom, ErrorKind, Root, Runtime, val};
use crate::symbol::{self, WellKnownSymbol};
use crate::{kinds, shape, typed_array};

use super::{enter, info, interrupt, ret, throw_msg_now};

/// `CreateArrayFromIterable` (0x6f): `[...v]`.
#[cold]
#[inline(never)]
pub(crate) fn array_from_iterable(cx: &mut Cx, fp: *mut u64, pc: *const u8, v: u64) -> u64 {
    enter(cx, fp, pc);
    ret(iterable_to_array(cx, v))
}

/// The TypeError of GetIterator for a value without a callable `@@iterator`.
fn not_iterable(cx: &mut Cx, v: u64) -> Throw {
    let msg = format!("{} is not iterable", describe(v));
    throw_error(cx, ErrorKind::TypeError, &msg)
}

/// GetMethod(v, @@iterator) (§7.3.10) for GetIterator (§7.4.3 steps 1-3): the method, or the
/// TypeError "v is not iterable" for undefined and null (GetV) and when there is no callable
/// method. GC point (a getter).
fn iterator_method(cx: &mut Cx, v: u64) -> Res<u64> {
    if v == UNDEFINED || v == NULL {
        return Err(not_iterable(cx, v));
    }
    let key = symbol::well_known(cx.rt(), WellKnownSymbol::Iterator);
    let method = property::get(cx, v, key)?;
    if !is_callable(method) {
        return Err(not_iterable(cx, v));
    }
    Ok(method)
}

/// The built-in iterators the fast paths make without a call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Builtin {
    /// `method` is %Array.prototype.values% and `v` is an object.
    Array,
    /// `method` is `%String.prototype[@@iterator]%` and `v` is a string primitive.
    String,
    /// `method` is `%TypedArray.prototype.values%` of this realm and `v` is a TypedArray.
    TypedArray,
}

/// True if `f` is the function object of VM builtin `index` in this realm.
fn is_vm_builtin(rt: &Runtime, f: u64, index: u16) -> bool {
    builtins::existing_function(rt, BuiltinId::new(natives::VM_BLOCK, index)) == Some(f)
}

/// Which built-in iterator calling `method` on `v` makes, if the call can be skipped. Not a
/// GC point.
fn builtin_iterator(rt: &Runtime, v: u64, method: u64) -> Option<Builtin> {
    if is_object(v) && is_vm_builtin(rt, method, natives::vm::ARRAY_VALUES) {
        Some(Builtin::Array)
    } else if is_string(v) && is_vm_builtin(rt, method, natives::vm::STRING_ITERATOR) {
        Some(Builtin::String)
    } else if is_typed_array_values(rt, v, method) {
        Some(Builtin::TypedArray)
    } else {
        None
    }
}

/// GetIterator steps 4-5 with the method found: the iterator object. GC point.
fn iterator_from_method(cx: &mut Cx, v: u64, method: u64) -> Res<u64> {
    let rt = cx.rt();
    match builtin_iterator(rt, v, method) {
        Some(Builtin::Array) => return Ok(natives::new_array_iterator(rt, v)),
        Some(Builtin::String) => return Ok(natives::new_string_iterator(rt, v)),
        // `values` runs: its ValidateTypedArray gives the TypeError of an out-of-bounds view.
        Some(Builtin::TypedArray) | None => {}
    }
    let it = call::call_function(cx, method, v, &[])?;
    if !is_object(it) {
        return Err(throw_error(
            cx,
            ErrorKind::TypeError,
            "Result of the Symbol.iterator method is not an object",
        ));
    }
    Ok(it)
}

/// `GetIterator(obj, sync)` (§7.4.3, 0x8f): the iterator object; BytecodeGen loads `next`
/// next.
#[cold]
#[inline(never)]
pub(crate) fn get_iterator(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64) -> u64 {
    enter(cx, fp, pc);
    ret(iterator_method(cx, o).and_then(|m| iterator_from_method(cx, o, m)))
}

/// True if the own `next` of the iterator prototype `proto` is the data property that the
/// realm made: VM builtin `index`. Then the steps of that native can run without the calls.
fn next_is_intrinsic(rt: &Runtime, proto: u64, index: u16) -> bool {
    object::own_get(proto, rt.atom(Atom::Next)).is_some_and(|(f, _)| is_vm_builtin(rt, f, index))
}

/// True if the steps of IterableToList(v) are those of [`copy_array`] (CALL-SPREAD): `v` is an
/// Array with this realm's %Array.prototype% and no own property besides `length` and its
/// elements, the prototype's own `@@iterator` is the realm's `values`, and `next` of the array
/// iterators is the realm's. Three own-property reads with no walk, no key test and no JS; the
/// lookup below gives the same method. False with the human fast paths off. Not a GC point.
fn plain_array_iteration(rt: &Runtime, v: u64) -> bool {
    if !is_array(v) || !call::human_fast_paths(rt) {
        return false;
    }
    let (s, proto) = (shape::shape_of(v), rt.root(Root::ArrayPrototype));
    if shape::proto(s) != proto || shape::is_dictionary(s) || shape::count(s) != 0 {
        return false;
    }
    // Atoms and symbols compare by bits (`key::probe`). An accessor's value is its pair cell,
    // which is no function.
    let own = |o: u64, key: u64| props::own_get_with(rt, o, key, Probe::Bits).map(|(f, _)| f);
    let values = own(proto, symbol::well_known(rt, WellKnownSymbol::Iterator));
    let next = own(rt.root(Root::ArrayIteratorPrototype), rt.atom(Atom::Next));
    values.is_some_and(|f| is_vm_builtin(rt, f, natives::vm::ARRAY_VALUES))
        && next.is_some_and(|f| is_vm_builtin(rt, f, natives::vm::ITERATOR_NEXT))
}

/// IterableToList(v) (§7.4.15, with GetIterator) as a new Array: the values of
/// CreateArrayFromIterable (`[...v]`, and the spread argument of `f(...v)`, which BytecodeGen
/// lowers to it) and of a call spread operand that is not an Array (`slow::call`). GC point.
pub(super) fn iterable_to_array(cx: &mut Cx, v: u64) -> Res<u64> {
    if plain_array_iteration(cx.rt(), v) {
        call::fast_hit!(37);
        return copy_array(cx, v);
    }
    let method = iterator_method(cx, v)?;
    let rt = cx.rt();
    match builtin_iterator(rt, v, method) {
        Some(Builtin::Array)
            if is_array(v)
                && next_is_intrinsic(
                    rt,
                    rt.root(Root::ArrayIteratorPrototype),
                    natives::vm::ITERATOR_NEXT,
                ) =>
        {
            return copy_array(cx, v);
        }
        Some(Builtin::String)
            if next_is_intrinsic(
                rt,
                builtins::intrinsic(rt, IntrinsicId::StringIteratorPrototype),
                natives::vm::STRING_ITERATOR_NEXT,
            ) =>
        {
            let a = object::new_array(rt, 0);
            push_string_code_points(cx, a, v);
            return Ok(a);
        }
        // An out-of-bounds view takes the generic path: `values` throws its TypeError.
        Some(Builtin::TypedArray)
            if typed_array::length(rt, v).is_some_and(|n| n < u64::from(u32::MAX))
                && next_is_intrinsic(
                    rt,
                    rt.root(Root::ArrayIteratorPrototype),
                    natives::vm::ITERATOR_NEXT,
                ) =>
        {
            return copy_typed_array(cx, v);
        }
        _ => {}
    }
    let it = iterator_from_method(cx, v, method)?;
    let next = property::get(cx, it, rt.atom(Atom::Next))?;
    // GC points below: `v`, `it`, `next`, `a`, `r` and `value` live in Rust locals.
    let a = object::new_array(rt, 0);
    let mut n = 0u32;
    loop {
        // A `next` that is a host function never polls: count the step here.
        cx.budget -= 1;
        if cx.budget <= 0 && interrupt(cx, core::ptr::null_mut()) == 0 {
            return Err(Throw);
        }
        // IteratorStepValue (§7.4.10).
        let r = call::call_function(cx, next, it, &[])?;
        if !is_object(r) {
            let msg = format!("Iterator result {} is not an object", describe(r));
            return Err(throw_error(cx, ErrorKind::TypeError, &msg));
        }
        let done = property::get(cx, r, rt.atom(Atom::Done))?;
        if to_boolean(done) {
            break;
        }
        let value = property::get(cx, r, rt.atom(Atom::ValueKey))?;
        if !object::array_set(rt, a, n, value) {
            return Err(throw_error(
                cx,
                ErrorKind::RangeError,
                "Invalid array length",
            ));
        }
        n += 1;
    }
    Ok(a)
}

/// The steps of %ArrayIteratorPrototype%.next over the Array `v`: element `i` while `i` is
/// below the length (read at each step), a hole through `[[Get]]`. A run of elements goes over
/// in one block (`abi::dense::copy_elements`: up to a hole; no JS runs in it). GC point.
fn copy_array(cx: &mut Cx, v: u64) -> Res<u64> {
    let rt = cx.rt();
    let a = object::new_array(rt, 0);
    if object::array_len(v) == 0 {
        return Ok(a);
    }
    let mut i = 0u32;
    loop {
        let left = u64::from(object::array_len(v).saturating_sub(i));
        i += copy_elements(cx, a, u64::from(i), (v, u64::from(i)), left, 0)? as u32;
        if i >= object::array_len(v) {
            break;
        }
        let x = match object::array_get(v, i) {
            Some(x) => x,
            None => property::get_keyed(cx, v, num(f64::from(i)))?,
        };
        object::array_set(rt, a, i, x);
        i += 1;
    }
    object::array_set_length(rt, a, i);
    Ok(a)
}

/// True if `method` is `%TypedArray.prototype.values%` of this realm (a raw read of the
/// intrinsic: undefined, so no match, until the realm's TypedArray group installs) and `v` is
/// a TypedArray. Not a GC point.
fn is_typed_array_values(rt: &Runtime, v: u64, method: u64) -> bool {
    is_object(v)
        && kinds::is_view(v)
        && method == builtins::intrinsic(rt, IntrinsicId::TypedArrayPrototypeValues)
}

/// The steps of %ArrayIteratorPrototype%.next (kind value) over the TypedArray `v`:
/// TypedArrayLength at each step (a TypeError when out of bounds; the caller checked the first
/// step), then element `i` through TypedArrayGetElement, the `[[Get]]` of an integer index. No
/// user code runs. Each step takes one interrupt budget unit, as a step of the generic loop
/// does, so a termination or an interrupt callback is not held back by a long view: n + 1
/// units for n elements (the done step takes one). The unit of the first step comes before the
/// result allocation, and that poll also runs when the interrupt word is set: a pending
/// termination stops the spread before it allocates the result (Codex M9-P4 r2), not only
/// when the budget runs out. GC point (the result allocation; a BigInt element allocates; the
/// poll): `v` and `a` live in Rust locals.
fn copy_typed_array(cx: &mut Cx, v: u64) -> Res<u64> {
    let rt = cx.rt();
    // The unit of the first `next` call. A set interrupt word (a termination or a callback
    // request) polls now, so a pending termination ends the spread before the allocation.
    cx.budget -= 1;
    let set = rt.terminate.load(core::sync::atomic::Ordering::Relaxed) != 0;
    if (cx.budget <= 0 || set) && interrupt(cx, core::ptr::null_mut()) == 0 {
        return Err(Throw);
    }
    let n = typed_array::length(rt, v).unwrap_or(0);
    let a = object::new_array(rt, n as usize);
    let mut i = 0u32;
    loop {
        // The length is read after the poll of this step.
        let Some(len) = typed_array::length(rt, v) else {
            let msg = "Cannot perform this operation on a detached or out-of-bounds TypedArray";
            return Err(throw_error(cx, ErrorKind::TypeError, msg));
        };
        // The u32 index of the array iterator cell ends the generic loop at 2^32 - 1 too.
        if u64::from(i) >= len || i == u32::MAX {
            break;
        }
        let x = typed_array::get_element(rt, v, f64::from(i));
        object::array_set(rt, a, i, x);
        i += 1;
        // The unit of the next `next` call of the generic loop.
        cx.budget -= 1;
        if cx.budget <= 0 && interrupt(cx, core::ptr::null_mut()) == 0 {
            return Err(Throw);
        }
    }
    object::array_set_length(rt, a, i);
    Ok(a)
}

/// Appends the code points of the string `s` to the array `out` (rooted by the caller, a Rust
/// local), one string each as %StringIteratorPrototype%.next yields them (single-character
/// atoms for Latin-1 units). Returns the new length.
fn push_string_code_points(cx: &mut Cx, out: u64, s: u64) -> u32 {
    let rt = cx.rt();
    let mut n = object::array_len(out);
    let mut i = 0;
    while let Some((cp, len)) = natives::code_point_string(cx, s, i) {
        object::array_set(rt, out, n, cp);
        n += 1;
        i += len;
    }
    object::array_set_length(rt, out, n);
    n
}

/// Keeps a cell in a stack slot until the end of the scope, so the conservative stack scan
/// sees it (for a cell that only a Rust `Vec` would hold otherwise).
pub(super) struct KeepAlive(pub(super) u64);

impl Drop for KeepAlive {
    fn drop(&mut self) {
        core::hint::black_box(&self.0);
    }
}

/// `CreateRestParameter` (`rest = true`): an Array of the arguments past the formal
/// parameters; `rest = false` gives all the arguments. The arguments objects of
/// `CreateMappedArguments` and `CreateUnmappedArguments` are made by `arguments::create`
/// (§10.4.4, M3-P2 VM-ARGS).
#[cold]
#[inline(never)]
pub(crate) fn arguments(cx: &mut Cx, fp: *mut u64, pc: *const u8, rest: bool) -> u64 {
    enter(cx, fp, pc);
    let f = FrameRef(fp);
    let argc = f.argc();
    let from = if rest { info(fp).parameter_count } else { 0 };
    let rt = cx.rt();
    let n = argc.saturating_sub(from);
    let a = object::new_array(rt, n as usize);
    for i in 0..n {
        object::array_set(rt, a, i, f.arg(from + i));
    }
    object::array_set_length(rt, a, n);
    a
}

// ---- for-in --------------------------------------------------------------------------------

/// `ForInEnumerate(receiver)`: the key array, from the key cache if the receiver's shape has an
/// entry (`property::ForInCache`).
#[cold]
#[inline(never)]
pub(crate) fn for_in_enumerate(cx: &mut Cx, fp: *mut u64, pc: *const u8, receiver: u64) -> u64 {
    enter(cx, fp, pc);
    ret(property::for_in_enumerate(cx, receiver))
}

/// `ForInNext`: key `index` of the cache array `keys`, or undefined if the receiver lost it (the
/// filter [`property::for_in_has`]: `[[GetOwnProperty]]` at a proxy, never `has`). A receiver of the
/// shape `ty`, the cache type, still has every key.
#[cold]
#[inline(never)]
pub(crate) fn for_in_next(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    receiver: u64,
    (ty, keys): (u64, u64),
    index: u64,
) -> u64 {
    let i = val(index).as_int32().unwrap_or(-1);
    if !is_array(keys) || i < 0 {
        enter(cx, fp, pc);
        return throw_msg_now(cx, "ForInNext state is broken");
    }
    // The shape after the last key of a cached array is not a key.
    let Some(k) = object::array_get(keys, i as u32).filter(|&k| !property::is_shape_value(k))
    else {
        return UNDEFINED;
    };
    if !is_object(receiver) || crate::shape::shape_of(receiver) == ty {
        return k;
    }
    enter(cx, fp, pc);
    ret(property::for_in_has(cx, receiver, k).map(|h| if h { k } else { UNDEFINED }))
}
