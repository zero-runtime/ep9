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

use core::sync::atomic::{AtomicU32, Ordering};

use ep9_value::Throw;

use crate::abi::copy_elements;
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::call;
use crate::conv::{Res, describe, num, to_boolean};
use crate::error::{FrameRef, throw_error};
use crate::frame::{HOLE, NULL, UNDEFINED, int32_bits};
use crate::interp::Cx;
use crate::key::Probe;
use crate::kinds::is_callable;
use crate::natives;
use crate::object::{self, arr, elems, init, is_array, is_object, is_string, obj};
use crate::property;
use crate::props;
use crate::runtime::{Atom, ErrorKind, Root, Runtime, val};
use crate::symbol::{self, WellKnownSymbol};
use crate::{elements, kinds, shape, typed_array};

use super::{enter, info, interrupt, ret, throw_msg_now};

/// `CreateArrayFromIterable` (0x6f): `[...v]`, and the spread operand of a call.
///
/// SPREAD-IN-PLACE: the operand of `f(a, ...v)`, `new F(...v)` and `super(...v)` is `v` itself,
/// with no copy, when nobody can see the difference:
///
/// ```text
///  v is a plain Array ([`plain_array_iteration`]): its iteration runs no JS
///  each index below its length reads with no JS too ([`reads_in_place`])
///  the next instructions only put the result into the last list register of a spread call
///  ([`feeds_spread`]): no JS runs, and no other use of the result exists
///    ──> the result is v; the call reads the elements once, straight into the callee's frame, or
///        into a copy that it keeps alive (`do_call`: its next step may run JS that changes v)
///  anything else ──> a new Array ([`iterable_to_array`])
/// ```
#[cold]
#[inline(never)]
pub(crate) fn array_from_iterable(cx: &mut Cx, fp: *mut u64, pc: *const u8, v: u64) -> u64 {
    let plain = plain_array_iteration(cx.rt(), v);
    // SAFETY: a `pc` that is not null is a `CreateArrayFromIterable` of verified code (null: a
    // call from Rust, with no instruction).
    if plain && !pc.is_null() && reads_in_place(cx.rt(), v) && unsafe { feeds_spread(pc) } {
        call::fast_hit!(37);
        #[cfg(test)]
        SPREADS_IN_PLACE.with(|n| n.set(n.get() + 1));
        return v;
    }
    enter(cx, fp, pc);
    ret(if plain {
        call::fast_hit!(37);
        copy_array(cx, v)
    } else {
        iterate_to_array(cx, v)
    })
}

#[cfg(test)]
std::thread_local! {
    /// Tests: the spread operands that [`array_from_iterable`] gave in place.
    pub(crate) static SPREADS_IN_PLACE: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
    /// Tests: the arrays that [`arguments`] made with their last shape (REST-DIRECT).
    pub(crate) static RESTS_DIRECT: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// True if a read of each index of the Array `v` below its length gives an own element, or
/// undefined at a hole: a packed dense kind, or a holey one while no prototype of a plain Array
/// has an index key (`fuse::no_index_key_from`). `v` is a plain Array ([`plain_array_iteration`]).
/// Not a GC point.
#[inline(always)]
fn reads_in_place(rt: &Runtime, v: u64) -> bool {
    use elements::kind as ek;
    match elements::kind_of(v) {
        ek::PACKED_INT32 | ek::PACKED_ELEMENTS | ek::PACKED_DOUBLE => true,
        ek::HOLEY_INT32 | ek::HOLEY_ELEMENTS | ek::HOLEY_DOUBLE => {
            crate::fuse::no_index_key_from(rt, rt.root(Root::ArrayPrototype))
        }
        _ => false,
    }
}

/// True if the only use of the result of the `CreateArrayFromIterable` at `pc` is the spread
/// operand of a `CallWithSpread` or `ConstructWithSpread` that follows with no JS in between:
///
/// ```text
///  CreateArrayFromIterable
///  ThrowIfNotSuperConstructor c | Mov a, b      (any number; not on r)
///  Star r
///  ThrowIfNotSuperConstructor c | Mov a, b | Ldar a | LdaNewTarget | a context slot load
///                                               (any number; not on r)
///  CallWithSpread f, first, count | ConstructWithSpread f, first, count
///                                               (first + count - 1 = r; also after `Wide`)
/// ```
///
/// Register `r` is a temporary of the call: BytecodeGen reads it nowhere else. A `Wide` form of
/// another instruction, or any other instruction, gives false. Not a GC point.
///
/// # Safety
/// `pc` is a `CreateArrayFromIterable` of verified code. None of the instructions that the walk
/// passes is a jump or an end, so the next one is in the code too.
#[inline(always)]
unsafe fn feeds_spread(pc: *const u8) -> bool {
    use crate::interp::dsl::{Operand, S2, kind};
    use ep9_bytecode::Opcode as O;
    const STAR: u8 = O::Star as u8;
    const MOV: u8 = O::Mov as u8;
    const LDAR: u8 = O::Ldar as u8;
    const LDA_NEW_TARGET: u8 = O::LdaNewTarget as u8;
    const LDA_CURRENT: u8 = O::LdaCurrentContextSlot as u8;
    const LDA_IMMUTABLE_CURRENT: u8 = O::LdaImmutableCurrentContextSlot as u8;
    const THROW_IF_NOT_SUPER: u8 = O::ThrowIfNotSuperConstructor as u8;
    const CALL: u8 = O::CallWithSpread as u8;
    const CONSTRUCT: u8 = O::ConstructWithSpread as u8;
    const WIDE: u8 = O::Wide as u8;
    // The register operand (one byte) that holds the result; above a byte: still the
    // accumulator only.
    let mut held = u32::MAX;
    let mut p = pc.wrapping_add(1);
    // SAFETY: byte `i` of the instruction at `p`, which is in the verified code (the contract of
    // this function); each arm reads only the bytes of its own instruction.
    let at = |p: *const u8, i: usize| unsafe { *p.add(i) };
    for _ in 0..6 {
        match at(p, 0) {
            STAR if held == u32::MAX => {
                held = u32::from(at(p, 1));
                p = p.wrapping_add(2);
            }
            CALL | CONSTRUCT => {
                let last = u32::from(at(p, 2)).wrapping_add(u32::from(at(p, 3)));
                return held.wrapping_add(1) == last && held < 0x80;
            }
            MOV if u32::from(at(p, 1)) != held && u32::from(at(p, 2)) != held => {
                p = p.wrapping_add(3);
            }
            THROW_IF_NOT_SUPER if u32::from(at(p, 1)) != held => p = p.wrapping_add(2),
            // A load of the accumulator: the result must be in its register.
            LDAR if held != u32::MAX && u32::from(at(p, 1)) != held => p = p.wrapping_add(2),
            LDA_CURRENT | LDA_IMMUTABLE_CURRENT if held != u32::MAX => p = p.wrapping_add(2),
            LDA_NEW_TARGET if held != u32::MAX => p = p.wrapping_add(1),
            WIDE if matches!(at(p, 1), CALL | CONSTRUCT) => {
                // SAFETY: operands 1 and 2 of the `Wide` instruction at `p`, 2 bytes each.
                let (first, count) = unsafe {
                    (
                        <kind::RegList as Operand>::read::<S2>(p.add(4)).0,
                        <kind::RegCount as Operand>::read::<S2>(p.add(6)).0,
                    )
                };
                return held < 0x80 && first + count as isize == held as isize + 1;
            }
            _ => return false,
        }
    }
    false
}

/// The operand places that [`feeds_spread`] reads.
const _: () = {
    use ep9_bytecode::{Opcode as O, OperandKind as K, OperandScale};
    const fn single(o: O, n: usize) {
        let info = o.info();
        assert!(info.operands.len() == n && info.size(OperandScale::Single) == 1 + n);
    }
    single(O::CreateArrayFromIterable, 0);
    single(O::Star, 1);
    single(O::Mov, 2);
    single(O::Ldar, 1);
    single(O::LdaNewTarget, 0);
    single(O::LdaCurrentContextSlot, 1);
    single(O::LdaImmutableCurrentContextSlot, 1);
    single(O::ThrowIfNotSuperConstructor, 1);
    single(O::CallWithSpread, 4);
    single(O::ConstructWithSpread, 4);
    let mut i = 0;
    while i < 2 {
        let ops = [O::CallWithSpread, O::ConstructWithSpread][i].info();
        assert!(ops.operands[1].kind as u8 == K::RegList as u8);
        assert!(ops.operands[2].kind as u8 == K::RegCount as u8);
        assert!(ops.size(OperandScale::Wide) == 10);
        i += 1;
    }
};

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
/// iterators is the realm's. Two own-property reads with no walk, no key test and no JS
/// ([`own_method_is`]); the lookup of [`iterate_to_array`] gives the same method. False with the
/// human fast paths off. Not a GC point.
#[inline(always)]
fn plain_array_iteration(rt: &Runtime, v: u64) -> bool {
    if !is_array(v) || !call::human_fast_paths(rt) {
        return false;
    }
    let (s, proto) = (shape::shape_of(v), rt.root(Root::ArrayPrototype));
    if shape::proto(s) != proto || shape::is_dictionary(s) || shape::count(s) != 0 {
        return false;
    }
    let iterator = symbol::well_known(rt, WellKnownSymbol::Iterator);
    own_method_is(rt, proto, iterator, &VALUES_AT, natives::array_values)
        && own_method_is(
            rt,
            rt.root(Root::ArrayIteratorPrototype),
            rt.atom(Atom::Next),
            &NEXT_AT,
            natives::iterator_next,
        )
}

/// The index of `@@iterator` in %Array.prototype%, and of `next` in %ArrayIteratorPrototype%,
/// that [`own_method_is`] found last, in any isolate of the process: a hint, checked before use.
static VALUES_AT: AtomicU32 = AtomicU32::new(0);
static NEXT_AT: AtomicU32 = AtomicU32::new(0);

/// True if the own property `key` (an atom or a symbol: bits compare) of `o` is a data property
/// whose value is a function of the current realm that runs the host function `h`, so a call of
/// it does the steps of `h` in this realm. `at`: where the key was the last time (a wrong index
/// costs one lookup). Not a GC point.
#[inline(always)]
fn own_method_is(rt: &Runtime, o: u64, key: u64, at: &AtomicU32, h: crate::host::HostFn) -> bool {
    let s = shape::shape_of(o);
    let i = at.load(Ordering::Relaxed) as usize;
    // The count of a dictionary shape is 0.
    let f = if i < shape::count(s) && shape::key_at(s, i) == key {
        props::field_get(o, s, i)
    } else {
        find_method(rt, o, key, at)
    };
    // An accessor's value is its pair cell, which is no function.
    object::is_function(f)
        && object::function_info(f)
            .host
            .is_some_and(|g| core::ptr::fn_addr_eq(g, h))
        && object::function_realm(f) == rt.root(Root::Realm)
}

/// The lookup of [`own_method_is`]: the value of the own property `key` of `o`, or undefined;
/// the index of a fast one goes into `at`. Not a GC point.
#[cold]
#[inline(never)]
fn find_method(rt: &Runtime, o: u64, key: u64, at: &AtomicU32) -> u64 {
    let s = shape::shape_of(o);
    if !shape::is_dictionary(s)
        && let Some(found) = shape::lookup(rt, s, key)
    {
        at.store(found.index as u32, Ordering::Relaxed);
        return props::field_get(o, s, found.index);
    }
    props::own_get_with(rt, o, key, Probe::Bits).map_or(UNDEFINED, |(v, _)| v)
}

/// IterableToList(v) (§7.4.15, with GetIterator) as a new Array: the values of
/// CreateArrayFromIterable (`[...v]`, and the spread argument of `f(...v)`, which BytecodeGen
/// lowers to it) and of a call spread operand that is not an Array (`slow::call`). GC point.
pub(super) fn iterable_to_array(cx: &mut Cx, v: u64) -> Res<u64> {
    if plain_array_iteration(cx.rt(), v) {
        call::fast_hit!(37);
        return copy_array(cx, v);
    }
    iterate_to_array(cx, v)
}

/// [`iterable_to_array`] of a value that is not a [`plain_array_iteration`]. GC point.
fn iterate_to_array(cx: &mut Cx, v: u64) -> Res<u64> {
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

/// The most elements [`copy_packed`] copies: a longer copy goes in blocks with a poll between
/// two of them (est.).
const SMALL_COPY: u32 = 256;

/// A new Array with the elements of the Array `v`, when `v` is short, packed, not frozen or
/// sealed, and has a store of Values: the shape of a new array of `v`'s kind is `v`'s own shape
/// ([`plain_array_iteration`] or an equal test held: no own property, this realm's
/// %Array.prototype%). It takes one budget unit per element, as [`copy_elements`]. `None`: the
/// caller copies step by step. GC point.
#[inline(always)]
fn copy_packed(cx: &mut Cx, v: u64) -> Option<u64> {
    use elements::kind as ek;
    let s = shape::shape_of(v);
    let n = object::array_len(v);
    if !matches!(
        shape::elements_kind(s),
        ek::PACKED_INT32 | ek::PACKED_ELEMENTS
    ) || shape::flags(s) != shape::flag::EXTENSIBLE
        || shape::proto(s) != cx.rt().root(Root::ArrayPrototype)
        || shape::count(s) != 0
        || n == 0
        || n > SMALL_COPY
        || cx.budget <= i64::from(n)
    {
        return None;
    }
    let src = object::cell(object::rd(object::cell(v), obj::ELEMENTS));
    debug_assert!(n as usize <= object::rd_i32(src, elems::CAPACITY) as usize);
    cx.budget -= i64::from(n);
    // GC points: `v` lives in a Rust local, and it keeps `src` (no JS runs).
    Some(array_of(cx.rt(), s, n, |i| {
        object::rd(src, elems::DATA + 8 * i as usize)
    }))
}

/// A new Array of `n` elements: `value(i)` for each index, none of them a hole. `shape` is the
/// shape of a new array of this realm whose elements kind keeps Values and fits each value
/// (`shape::new_array_shape`). GC point: `value` reads what the caller keeps rooted.
#[inline(always)]
fn array_of(rt: &Runtime, shape: u64, n: u32, value: impl Fn(u32) -> u64) -> u64 {
    let e = if n > 0 {
        let e = rt.alloc(kinds::ELEMENTS, elems::DATA + 8 * n as usize);
        init(e, elems::CAPACITY, int32_bits(n as i32));
        for i in 0..n {
            let x = value(i);
            debug_assert!(x != HOLE, "a hole in a packed array");
            init(e, elems::DATA + 8 * i as usize, x);
        }
        e.to_value().to_bits()
    } else {
        UNDEFINED
    };
    // GC point: `shape` and `e` live in Rust locals.
    let a = object::alloc_from_shape(rt, kinds::ARRAY, shape);
    // E2: `a` is the newest cell.
    init(a, arr::LENGTH, int32_bits(n as i32));
    init(a, obj::ELEMENTS, e);
    a.to_value().to_bits()
}

/// The steps of %ArrayIteratorPrototype%.next over the Array `v`: element `i` while `i` is
/// below the length (read at each step), a hole through `[[Get]]`. A run of elements goes over
/// in one block ([`copy_packed`], or `abi::dense::copy_elements`: up to a hole; no JS runs in
/// it). GC point.
fn copy_array(cx: &mut Cx, v: u64) -> Res<u64> {
    if let Some(a) = copy_packed(cx, v) {
        return Ok(a);
    }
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
    // REST-DIRECT: the elements kind first, so the array is born with its last shape and makes
    // no transition. Doubles need the other storage form: one store at a time, below.
    let mut k = elements::kind::PACKED_INT32;
    for i in 0..n {
        k = elements::join(k, elements::value_kind(f.arg(from + i)));
    }
    if k != elements::kind::PACKED_DOUBLE {
        #[cfg(test)]
        RESTS_DIRECT.with(|n| n.set(n.get() + 1));
        // GC points: the arguments are in the frame.
        return array_of(rt, shape::new_array_shape(rt, k), n, |i| f.arg(from + i));
    }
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
