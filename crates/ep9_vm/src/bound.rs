//! Bound function exotic objects (§10.4.1): kind BOUND_FUNCTION through the fixed-field API.
//!
//! ```text
//!  BOUND_FUNCTION (H17 v0)                     made by BoundFunctionCreate (§10.4.1.3)
//!  +24 fixed 0  [[BoundTargetFunction]]        a FUNCTION, a BOUND_FUNCTION or a PROXY_CALLABLE
//!  +32 fixed 1  [[BoundThis]]
//!  +40 fixed 2  [[BoundArguments]]             undefined (none), or an internal dense ARRAY
//!  +48, +56     in-object slots: `length`, `name` (SetFunctionLength/Name, by
//!               Function.prototype.bind through the ABI)
//! ```
//!
//! The fields never change after creation, and a bound function never gets a frame. A call
//! walks the chain down to the first FUNCTION or callable proxy (the innermost target) with a
//! loop, never Rust recursion ([`unwrap`]), and that target gets the arguments in spec order:
//! the innermost bound arguments first, then each outer function's, then the call's own (a
//! proxy's `[[Call]]`/`[[Construct]]`: `call.rs`, M5-P3). A second walk copies the bound ones
//! ([`copy_chain_args`]), so a call costs O(chain depth + bound arguments). [`unwrap`] takes
//! one interrupt budget unit per level, so termination stops a call through a long chain. The
//! callers are the three call paths: `slow::call`, `call::call_with` and `call::construct_with`.
//!
//! GC: the copy goes to the VM stack's scratch area (`call.rs`), or to the argument `Vec` of
//! `slow::call`, whose values the caller keeps rooted: the outermost bound function is in the
//! callee register, and everything in the chain is reachable from it.

use core::cell::Cell;

use ep9_value::Throw;

use crate::abi::ready::{self, Form, Name};
use crate::conv::Res;
use crate::error::{stack_overflow, throw_error};
use crate::frame::{UNDEFINED, int32_bits};
use crate::interp::Cx;
use crate::interp::slow::interrupt;
use crate::key::Probe;
use crate::kinds::{self, is_bound, is_function};
use crate::object::{self, arr, attr, fixed};
use crate::props;
use crate::runtime::{Atom, ErrorKind, Runtime, val};
use crate::shape;

/// Fixed-field indices (`object::fixed_get` / `fixed_set`).
mod field {
    pub const TARGET: usize = 0;
    pub const THIS: usize = 1;
    pub const ARGS: usize = 2;
}

/// The places of the 3 fields in the cell, for the assembly of a T1 call (`t1_call::bound_site`).
pub(crate) const TARGET_AT: usize = object::obj::FIXED + 8 * field::TARGET;
pub(crate) const THIS_AT: usize = object::obj::FIXED + 8 * field::THIS;
pub(crate) const ARGS_AT: usize = object::obj::FIXED + 8 * field::ARGS;

/// `[[BoundTargetFunction]]` of the bound function `f`.
#[inline]
pub(crate) fn target(f: u64) -> u64 {
    object::fixed_get(f, field::TARGET)
}

/// `[[BoundThis]]` of the bound function `f`.
#[inline]
pub(crate) fn bound_this(f: u64) -> u64 {
    object::fixed_get(f, field::THIS)
}

/// The number of `[[BoundArguments]]` of the bound function `f`.
#[inline]
pub(crate) fn bound_len(f: u64) -> u32 {
    let a = object::fixed_get(f, field::ARGS);
    if a == UNDEFINED {
        0
    } else {
        object::array_len(a)
    }
}

/// `[[BoundArguments]]`\[i\] of the bound function `f` (`i < bound_len(f)`). The list is
/// dense: its values are JS values, never the hole.
#[inline]
pub(crate) fn bound_arg(f: u64, i: u32) -> u64 {
    let a = object::fixed_get(f, field::ARGS);
    let v = object::array_get(a, i);
    debug_assert!(v.is_some(), "bound argument {i} is a hole");
    v.unwrap_or(UNDEFINED)
}

/// The innermost target of the bound function `f`: the first FUNCTION or callable proxy.
pub(crate) fn innermost(f: u64) -> u64 {
    let mut t = target(f);
    while is_bound(t) {
        t = target(t);
    }
    debug_assert!(is_function(t) || crate::proxy::is_proxy(t));
    t
}

/// IsConstructor of `f`, a bound function (§10.4.1.3 step 6: `[[Construct]]` if its target
/// has one) or a callable proxy (§10.5.14 step 7.b): `proxy::is_constructor` walks both kinds
/// in one loop. Not a GC point. `object::is_constructor` asks this for every other kind.
pub(crate) fn is_constructor(f: u64) -> bool {
    crate::proxy::is_constructor(f)
}

/// BoundFunctionCreate(targetFunction, boundThis, boundArgs) (§10.4.1.3). `target` is
/// callable; `target`, `this` and `args` are rooted by the caller. GC point.
pub(crate) fn new_bound_function(cx: &mut Cx, target: u64, this: u64, args: &[u64]) -> Res<u64> {
    debug_assert!(kinds::is_callable(target));
    // 1. Let proto be ? targetFunction.[[GetPrototypeOf]]() (a callable proxy asks its own;
    //    GC point).
    let proto = crate::property::try_get_prototype_of(cx, target)?;
    // 2-4. MakeBasicObject with [[Prototype]] proto (below, after the argument list).
    let rt = cx.rt();
    // 9. (the list) GC point first; the list then lives in a Rust local (CSS).
    let list = if args.is_empty() {
        UNDEFINED
    } else {
        let Ok(n) = u32::try_from(args.len()) else {
            return Err(throw_error(cx, ErrorKind::RangeError, "Too many arguments"));
        };
        if n > arr::MAX_LENGTH {
            return Err(throw_error(cx, ErrorKind::RangeError, "Too many arguments"));
        }
        let a = object::new_array(rt, args.len());
        for (i, &v) in args.iter().enumerate() {
            // The capacity is `args.len()`: no growth, so no GC point inside the loop.
            object::array_set(rt, a, i as u32, v);
        }
        a
    };
    // 3-4. GC point: `proto`, `list` and the caller's values live in Rust locals.
    let f = object::new_object_with_fields(rt, kinds::BOUND_FUNCTION, proto, fixed::BOUND);
    // 5-6. [[Call]] and [[Construct]]: `call.rs` and `slow::call` dispatch on the kind;
    //      IsConstructor is the target's ([`is_constructor`]).
    // 7. Set obj.[[BoundTargetFunction]] to targetFunction.
    object::fixed_set(rt, f, field::TARGET, target);
    // 8. Set obj.[[BoundThis]] to boundThis.
    object::fixed_set(rt, f, field::THIS, this);
    // 9. Set obj.[[BoundArguments]] to boundArgs.
    object::fixed_set(rt, f, field::ARGS, list);
    // 10. Return obj.
    Ok(f)
}

/// Function.prototype.bind (§20.2.3.2) steps 3-11 in one go (BIND-READY): the bound function of
/// `target`, `this` and the `argc` arguments that `arg(i)` reads (they and the two Values are
/// rooted by the caller), with its `length` and `name`. `None` (nothing done) if a guard fails:
///
/// | Guard | Why |
/// |---|---|
/// | `target` is a FUNCTION or a BOUND_FUNCTION | `[[GetPrototypeOf]]` and the 4 reads run no trap |
/// | its `length` is an own data property, an int32 | HasOwnProperty is true and Get runs no JS; step 6.b.iii gives max(length - argc, 0) |
/// | its `name` is an own data property, a string | Get runs no JS; SetFunctionName gives "bound " and the name |
/// | its prototype is an object, and there is a kept shape for it (`abi/ready.rs`) | the object is the one that the steps make: `length` and `name`, both {w: false, e: false, c: true} |
///
/// GC point; runs no JS.
pub(crate) fn bind_plain(
    rt: &Runtime,
    target: u64,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) || !(is_function(target) || is_bound(target)) {
        return None;
    }
    let binds = rt.shape_cache.binds();
    let (length, name) = match binds.read(target) {
        Some(at) => at,
        None => {
            let own = |key: Atom| match props::own_get_with(rt, target, rt.atom(key), Probe::Bits) {
                Some((v, a)) if a & attr::ACCESSOR == 0 => Some(v),
                _ => None,
            };
            let read = (own(Atom::Length)?, own(Atom::Name)?);
            binds.note(rt, target);
            read
        }
    };
    let length = val(length).as_int32()?;
    if !kinds::is_string(name) {
        return None;
    }
    let proto = object::proto_of(target);
    if argc > arr::MAX_LENGTH || !kinds::is_object(proto) {
        return None;
    }
    // GC points: `target`, `this`, `name`, `proto`, `s`, `prefix`, `name` and `list` live in
    // Rust locals (CSS), the arguments in the caller's frame.
    let kept = ready::of(rt);
    let s = kept.shape(rt, Form::Bound, proto)?;
    let name = match binds.name(name) {
        Some(bound) => bound,
        None => {
            let prefix = kept.name(rt, Name::BoundSpace);
            // Too long: the steps throw the RangeError.
            let bound = crate::string::concat(rt, prefix, name)?;
            binds.keep_name(name, bound);
            bound
        }
    };
    let list = if argc == 0 {
        UNDEFINED
    } else {
        let a = object::new_array(rt, argc as usize);
        for i in 0..argc {
            // The capacity is `argc`: no growth.
            object::array_set(rt, a, i, arg(i));
        }
        a
    };
    let length = (i64::from(length) - i64::from(argc)).max(0) as i32;
    let f = object::alloc_from_shape(rt, kinds::BOUND_FUNCTION, s);
    // E2: `f` is new, and no GC point follows.
    let at = |i: usize| object::obj::FIXED + 8 * i;
    object::init(f, at(field::TARGET), target);
    object::init(f, at(field::THIS), this);
    object::init(f, at(field::ARGS), list);
    object::init(f, at(fixed::BOUND), int32_bits(length));
    object::init(f, at(fixed::BOUND + 1), name);
    Some(f.to_value().to_bits())
}

/// What [`bind_plain`] read last (BIND-KEPT). Code that Babel or TypeScript compiled for ES5 makes a
/// bound function in each `for-of` loop, always of the same target. Empty after every collection
/// (`shape_cache.rs`), so it keeps nothing alive and no word outlives its cell.
///
/// ```text
///  shape of the target ─► the fields of its data properties `length` and `name`   (a shape says for good
///                         where a data property is; the values are read from the target each time)
///  the string `name`   ─► the string "bound " + name                              (a string never changes,
///                         and no code can tell two equal strings apart)
/// ```
#[derive(Default)]
pub(crate) struct BindCache {
    /// The shape; 0: none.
    shape: Cell<u64>,
    /// The fields of `length` and `name`.
    fields: Cell<[u16; 2]>,
    /// The name of a target and the name of its bound function; 0: none.
    names: Cell<[u64; 2]>,
}

impl BindCache {
    /// The values of the own data properties `length` and `name` of `f`, if its shape is the kept one.
    #[inline(always)]
    fn read(&self, f: u64) -> Option<(u64, u64)> {
        let s = shape::shape_of(f);
        if s != self.shape.get() {
            return None;
        }
        // (no `map` over the pair: it can stay a call of its own, 5% of the instructions of a `bind` with
        // arguments)
        let [length, name] = self.fields.get();
        let at = |i: u16| props::field_get(f, s, usize::from(i));
        Some((at(length), at(name)))
    }

    /// Keeps the fields of `f`, whose own `length` and `name` are data properties. A shape of dictionary
    /// mode has no fields. Not a GC point.
    fn note(&self, rt: &Runtime, f: u64) {
        let s = shape::shape_of(f);
        if shape::is_dictionary(s) {
            return;
        }
        let at = |key: Atom| {
            crate::shape_cache::lookup(rt, s, rt.atom(key), Probe::Bits)
                .and_then(|f| u16::try_from(f.index).ok())
        };
        if let (Some(length), Some(name)) = (at(Atom::Length), at(Atom::Name)) {
            self.fields.set([length, name]);
            self.shape.set(s);
        }
    }

    /// "bound " + `name`, if it is the kept one.
    #[inline(always)]
    fn name(&self, name: u64) -> Option<u64> {
        let [from, to] = self.names.get();
        (from == name).then_some(to)
    }

    /// Keeps the string `bound`, which is "bound " + `name`. No GC point lies between its making and here.
    fn keep_name(&self, name: u64, bound: u64) {
        self.names.set([name, bound]);
    }

    /// True if nothing is kept (tests).
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.shape.get() == 0 && self.names.get() == [0; 2]
    }

    /// Empties the cache (every collection).
    pub(crate) fn flush(&self) {
        self.shape.set(0);
        self.names.set([0; 2]);
    }
}

/// A call of a bound function after its chain is walked ([`unwrap`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Unwrapped {
    /// The innermost target: a FUNCTION or a callable proxy (`call.rs` takes either).
    pub target: u64,
    /// The innermost `[[BoundThis]]` (the `this` of `[[Call]]`; `[[Construct]]` ignores it).
    pub this: u64,
    /// The bound arguments of the whole chain, which go before the call's own.
    pub bound: u32,
    /// The new.target for the target: `new_target`, replaced by each bound function's target
    /// while it is that bound function (§10.4.1.2 step 5). Undefined for a call.
    pub new_target: u64,
}

/// Walks the chain of the bound function `f` for `[[Call]]` (§10.4.1.1, `new_target`
/// undefined) or `[[Construct]]` (§10.4.1.2). Steps 1-5 of each level, as a loop: Call(F) =
/// Call(target, boundThis, boundArgs ++ args), Construct(F, args, nt) = Construct(target,
/// boundArgs ++ args, nt == F ? target : nt). Each level takes one interrupt budget unit and
/// polls when the budget runs out: a long chain is a loop with no back edge. RangeError if the
/// bound arguments of the chain do not fit a u32 count. GC point only when it throws.
pub(crate) fn unwrap(cx: &mut Cx, f: u64, new_target: u64) -> Res<Unwrapped> {
    debug_assert!(is_bound(f));
    let mut cur = f;
    let mut u = Unwrapped {
        target: f,
        this: UNDEFINED,
        bound: 0,
        new_target,
    };
    while is_bound(cur) {
        // No back edge polls a long chain: count each level here.
        cx.budget -= 1;
        if cx.budget <= 0 && interrupt(cx, core::ptr::null_mut()) == 0 {
            return Err(Throw);
        }
        // 1. Let target be F.[[BoundTargetFunction]].
        let t = target(cur);
        // 2. Let boundThis be F.[[BoundThis]].
        u.this = bound_this(cur);
        // 3-4. Let args be the list-concatenation of boundArgs and argumentsList.
        let Some(bound) = u.bound.checked_add(bound_len(cur)) else {
            return stack_overflow(cx);
        };
        u.bound = bound;
        // [[Construct]] 5. If SameValue(F, newTarget) is true, set newTarget to target.
        if u.new_target == cur {
            u.new_target = t;
        }
        cur = t;
    }
    u.target = cur;
    Ok(u)
}

/// Writes the bound-argument prefix of a call of the bound function `f` to `out`, whose length
/// is [`Unwrapped::bound`]: the innermost function's bound arguments first, `f`'s last. One
/// walk from `f` inward puts each level's arguments right below the ones it already wrote, so
/// the cost is O(chain depth + `out.len()`). Not a GC point.
pub(crate) fn copy_chain_args(f: u64, out: &mut [u64]) {
    let mut end = out.len();
    let mut cur = f;
    while end > 0 {
        debug_assert!(is_bound(cur), "more bound arguments than the chain has");
        let n = bound_len(cur) as usize;
        let start = end - n;
        for (k, slot) in out[start..end].iter_mut().enumerate() {
            *slot = bound_arg(cur, k as u32);
        }
        end = start;
        cur = target(cur);
    }
}
