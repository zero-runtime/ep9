//! Leaf forms: host functions that a call instruction answers with no host frame (lane
//! host-calls).
//!
//! A host call from bytecode writes a frame, calls the Rust function and takes the frame away
//! (H14). For `Math.floor(x)` or `map.get(k)` that work is several times the work of the
//! function. Nothing can see that frame while such a function runs: it calls no JS, throws
//! nothing and reads no frame. So the call instruction runs a second, small body of the builtin
//! first, as `charCodeAt` had it since M15-P1 CHARCODE and `new Array()` since LIST-FIT:
//!
//! ```text
//! CallProperty0-2, CallUndefinedReceiver0-2 (cold body: interp/slow/call.rs call_fixed, bound_answer;
//!                                            T1: entry 23, native.rs rt_call_host)
//!     the callee is a FUNCTION whose FunctionInfo has a leaf form for this argument count
//!       answer: the fast paths are on, the 2 stack tests of the host call hold
//!               a GC form: the callee is of this realm, and the caller's frame is published
//!         --> the form: a result, or DECLINE with no state changed
//!     DECLINE, or no form --> the host call with its frame, as before
//! a read of a property that ends in a getter (call.rs call_accessor; a named load whose site has a case
//!   for the getter: interp/slow/property.rs get_cached; the same in T1: entry 32, native.rs
//!   rt_access_getter): a Leaf::getter form
//! Construct with no argument (interp/slow/call.rs host_construct): a Leaf::new form
//! ```
//!
//! | Rule of a form | Why |
//! |---|---|
//! | It gives the result of the builtin, or [`DECLINE`] before it changes anything that JS can see | the host call then runs every step |
//! | It runs no JS and throws nothing | no error stack, no handler search, no poll can read the frame that is not there |
//! | [`Leaf::pure`]: nothing of a realm, and [`publish`] before an allocation (a string, the store of an Array) | the realm is not switched; the GC sees the frame of the caller |
//! | [`Leaf::gc`]: it allocates, in the callee's realm, which is the current one | the caller's frame is published before the form, as before a host call |
//! | It is for one argument count | a call with another count takes the host call |
//! | [`Leaf::getter`]: no allocation, nothing of a realm; [`Leaf::new`]: the callee is the new.target and of the current realm | their keys are the key of no call instruction, so `f()` of such a function is the host call |
//!
//! A call that a form gives up pays the tests twice, so a form also finishes the common cases that
//! allocate (the first `push` of a new Array, a case mapping that changes the text).
//!
//! The marks (which `BuiltinId` has which form) are in the builtin table of the embedder
//! (`BuiltinTable::with_leaves`, `ep9_builtins::TABLE`), so a form belongs to the function and
//! not to its name. The VM knows its own 3 functions (`charCodeAt`, `push`, `next` of an Array
//! iterator) by their pointers
//! ([`of_host_function`]). A program that replaces `Math.floor` calls another function.
//! `apply` and `call` have the mark [`FORWARD`] and no form: they run the function that they get.

use crate::abi::{self, Local};
use crate::atoms::Atom;
use crate::builtins::{self, IntrinsicId};
use crate::call;
use crate::conv::as_number;
use crate::elements;
use crate::frame::{FALSE, HOLE, NULL, TRUE, UNDEFINED, int32_bits, int32_of};
use crate::interp::Cx;
use crate::key;
use crate::kinds::{self, is_object, is_string};
use crate::object;
use crate::ordered_table::{self as table, Class};
use crate::props;
use crate::runtime::Runtime;
use crate::shape;
use crate::string::{self, SeqRead};

/// A form gives the call back to the host call. 0 is no Value.
pub(crate) const DECLINE: u64 = 0;

/// The body of a form: the receiver and the first 2 arguments (undefined past the argument
/// count of the form) to the result, or [`DECLINE`].
pub(crate) type LeafFn = fn(&mut Cx, u64, u64, u64) -> u64;

/// The leaf form of a builtin: its body, the one argument count that it takes, and whether it
/// may allocate. Or the mark `FORWARD`, with no body.
#[derive(Clone, Copy)]
pub struct Leaf {
    f: Option<LeafFn>,
    key: u8,
}

/// The bit of [`Leaf::key`] of a GC form ([`Leaf::gc`], [`Leaf::getter_gc`], [`Leaf::short_data`]).
pub(crate) const GC_BIT: u8 = 0x80;

/// The bit of [`Leaf::key`] of a method form that takes closure data alongside its arguments
/// ([`DATA1`], [`DATA2`]). Always combined with [`GC_BIT`], so it cannot collide with [`ANY`] or
/// [`LIST`].
pub(crate) const DATA_BIT: u8 = 0x40;

/// The key of a 1-argument GC form that receives closure data in `b` (`form(cx, this, arg0, data)`).
pub(crate) const DATA1: u8 = key(1) | GC_BIT | DATA_BIT;

/// The key of a 2-argument GC form that receives `[arg0, arg1].as_ptr()` in `a` and closure data in
/// `b` (`form(cx, this, ab_ptr, data)`).
pub(crate) const DATA2: u8 = key(2) | GC_BIT | DATA_BIT;

/// The key of `Function.prototype.apply` and `call`: the key of no argument count, and no form. A
/// hint only: entry 23 of T1 code gives such a call to entry 22 with no more tests
/// (`native::call_frame`). An embedder's own `apply` does not have it.
pub(crate) const FORWARD: u8 = 0x7F;

/// The key of `Reflect.construct`: as [`FORWARD`], a mark with no form, whose call entry 23 gives to
/// entry 22 (`slow::call`, `reflect_construct`).
pub(crate) const CONSTRUCT: u8 = 0x7C;

/// The key of the form of a getter ([`Leaf::getter`]): the key of no argument count that a call
/// instruction with a form has (they have 2 arguments at most), so only a read of the property takes
/// the form (`call::call_accessor`).
pub(crate) const GETTER: u8 = 0x7E;

/// The key of the form of an allocating getter ([`Leaf::getter_gc`]): runs in the current realm with
/// the caller's frame published, as a GC form. Its first argument is the closure data of the getter.
pub(crate) const GETTER_GC: u8 = GETTER | GC_BIT;

/// The key of the form of a constructor ([`Leaf::new`]): `new C()` with no argument, whose new.target
/// is `C` itself (`interp/slow/call.rs` `host_construct`). As [`GETTER`], no call has it.
pub(crate) const NEW: u8 = 0x7D;

/// The key of a form for `argc` arguments that is no GC form. 0 is the key of a function with
/// no form.
#[inline(always)]
pub(crate) const fn key(argc: u32) -> u8 {
    argc as u8 + 1
}

impl Leaf {
    /// A form for `argc` arguments that reads nothing of a realm and calls [`publish`] before
    /// it allocates, if it ever does.
    const fn pure(argc: u32, f: LeafFn) -> Leaf {
        Leaf {
            f: Some(f),
            key: key(argc),
        }
    }

    /// A form for `argc` arguments that may allocate, in the current realm.
    const fn gc(argc: u32, f: LeafFn) -> Leaf {
        Leaf {
            f: Some(f),
            key: key(argc) | GC_BIT,
        }
    }

    /// The form of a getter that allocates nothing and reads nothing of a realm. Its first argument is
    /// the closure data of the getter.
    const fn getter(f: LeafFn) -> Leaf {
        Leaf {
            f: Some(f),
            key: GETTER,
        }
    }

    /// The form of a getter that may allocate in the current realm, with the caller's frame published.
    /// Its first argument is the closure data of the getter.
    const fn getter_gc(f: LeafFn) -> Leaf {
        Leaf {
            f: Some(f),
            key: GETTER_GC,
        }
    }

    /// The form of a constructor of the current realm, for no argument. It may allocate, and it answers
    /// each such call (no [`DECLINE`]).
    const fn new(f: LeafFn) -> Leaf {
        Leaf {
            f: Some(f),
            key: NEW,
        }
    }

    /// The body and the key, for the FunctionInfo.
    pub(crate) const fn parts(self) -> (Option<LeafFn>, u8) {
        (self.f, self.key)
    }
}

/// Publishes the frame of the caller, as [`crate::runtime::Runtime::enter`] does before a host
/// call: a form that is no GC form calls it before an allocation. The frame is in `out_fp`
/// (`interp/slow/call.rs` `answer` sets it before the form runs). The offset is the last byte of
/// the call instruction, whose source position and handler are those of the instruction.
#[inline(never)]
fn publish(cx: &Cx) {
    cx.rt().enter(cx.out_fp, cx.out_pc.wrapping_sub(1));
}

// ---- values --------------------------------------------------------------------------------

#[inline(always)]
fn is_int32(v: u64) -> bool {
    v & ep9_value::encoding::NUMBER_TAG == ep9_value::encoding::NUMBER_TAG
}

#[inline(always)]
fn number(d: f64) -> u64 {
    ep9_value::Value::number(d).to_bits()
}

#[inline(always)]
fn boolean(b: bool) -> u64 {
    if b { TRUE } else { FALSE }
}

// ---- Math (§21.3.2) ------------------------------------------------------------------------
//
// A number argument only: ToNumber of another value may run JS or throw. An int32 is its own
// floor, ceil, round, trunc and (at or above 0) abs.

/// The function `f` of a number that maps an int32 to itself.
#[inline(always)]
fn integral(a: u64, f: impl Fn(f64) -> f64) -> u64 {
    if is_int32(a) {
        return a;
    }
    match as_number(a) {
        Some(d) => number(f(d)),
        None => DECLINE,
    }
}

/// Math.floor. x86-64 has no floor instruction below SSE4.1, so `f64::floor` is a call there: a
/// double whose integer part is an int32 needs none. `t` is `d` without its fraction, so 1 more
/// than the floor of a negative `d` with a fraction. A `d` in (-1, 0], NaN and the ends of int32
/// take `f64::floor` (-0 is its own floor).
fn floor(_: &mut Cx, _: u64, a: u64, _: u64) -> u64 {
    #[cfg(target_arch = "x86_64")]
    if !is_int32(a)
        && let Some(d) = as_number(a)
    {
        let t = d as i32;
        if (t != 0 || d > 0.0) && t != i32::MIN && t != i32::MAX {
            return int32_bits(t - i32::from(f64::from(t) > d));
        }
    }
    integral(a, f64::floor)
}

fn ceil(_: &mut Cx, _: u64, a: u64, _: u64) -> u64 {
    integral(a, f64::ceil)
}

fn trunc(_: &mut Cx, _: u64, a: u64, _: u64) -> u64 {
    integral(a, f64::trunc)
}

fn round(_: &mut Cx, _: u64, a: u64, _: u64) -> u64 {
    integral(a, ep9_math::round_js)
}

fn abs(_: &mut Cx, _: u64, a: u64, _: u64) -> u64 {
    if is_int32(a) && int32_of(a) >= 0 {
        return a;
    }
    match as_number(a) {
        Some(d) => number(d.abs()),
        None => DECLINE,
    }
}

fn sqrt(_: &mut Cx, _: u64, a: u64, _: u64) -> u64 {
    match as_number(a) {
        Some(d) => number(d.sqrt()),
        None => DECLINE,
    }
}

fn sign(_: &mut Cx, _: u64, a: u64, _: u64) -> u64 {
    if is_int32(a) {
        return int32_bits(int32_of(a).signum());
    }
    match as_number(a) {
        // NaN, +0 and -0 are their own sign.
        Some(d) if d > 0.0 => int32_bits(1),
        Some(d) if d < 0.0 => int32_bits(-1),
        Some(_) => a,
        None => DECLINE,
    }
}

/// max of 2 numbers: `MAX`, else min. NaN if one is NaN; +0 is above -0.
#[inline(always)]
fn extreme<const MAX: bool>(a: u64, b: u64) -> u64 {
    if is_int32(a) && is_int32(b) {
        let first = if MAX {
            int32_of(a) >= int32_of(b)
        } else {
            int32_of(a) <= int32_of(b)
        };
        return if first { a } else { b };
    }
    let (Some(x), Some(y)) = (as_number(a), as_number(b)) else {
        return DECLINE;
    };
    let (above, below) = if MAX { (x, y) } else { (y, x) };
    if above > below {
        return a;
    }
    if above < below {
        return b;
    }
    if x != y {
        // One of them is NaN.
        return number(f64::NAN);
    }
    // Equal: the 2 differ only when they are +0 and -0.
    if x.is_sign_negative() == MAX { b } else { a }
}

fn max(_: &mut Cx, _: u64, a: u64, b: u64) -> u64 {
    extreme::<true>(a, b)
}

fn min(_: &mut Cx, _: u64, a: u64, b: u64) -> u64 {
    extreme::<false>(a, b)
}

fn imul(_: &mut Cx, _: u64, a: u64, b: u64) -> u64 {
    if !is_int32(a) || !is_int32(b) {
        return DECLINE;
    }
    int32_bits(int32_of(a).wrapping_mul(int32_of(b)))
}

fn random(cx: &mut Cx, _: u64, _: u64, _: u64) -> u64 {
    number(abi::Cx::new(cx).math_random())
}

// ---- Map, Set, WeakMap, WeakSet (§24) ------------------------------------------------------

// `table::Class` has the class and what its tables look like, so a form reads the collection object
// once, and no width of an entry.

/// `get`: the value of the key, or undefined.
#[inline(always)]
fn get(cx: &Cx, o: u64, of: Class, k: u64) -> u64 {
    table::get_of(cx.rt(), o, of, k).unwrap_or(DECLINE)
}

#[inline(always)]
fn has(cx: &Cx, o: u64, of: Class, k: u64) -> u64 {
    table::has_of(cx.rt(), o, of, k).map_or(DECLINE, boolean)
}

fn map_get(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    get(cx, o, Class::MAP, k)
}

fn map_has(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    has(cx, o, Class::MAP, k)
}

fn set_has(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    has(cx, o, Class::SET, k)
}

fn weak_map_get(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    get(cx, o, Class::WEAK_MAP, k)
}

fn weak_map_has(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    has(cx, o, Class::WEAK_MAP, k)
}

fn weak_set_has(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    has(cx, o, Class::WEAK_SET, k)
}

/// `set` and `add`: the receiver. The step that needs no allocation runs here.
#[inline(always)]
fn put(cx: &mut Cx, o: u64, of: Class, k: u64, v: u64) -> u64 {
    if table::put_in_place(cx.rt(), o, of, k, v) {
        o
    } else {
        put_grows(cx, o, of, k, v)
    }
}

/// [`put`] for a full table, for an object that was never a key and for a symbol as a weak key.
/// The builtin has the TypeErrors and the RangeError of a table with 2^24 entries (nothing that JS
/// can see changed by then). GC point: `o`, `k` and `v` are the receiver and the arguments, in
/// registers of the caller's frame.
#[inline(never)]
fn put_grows(cx: &Cx, o: u64, of: Class, k: u64, v: u64) -> u64 {
    // CanBeHeldWeakly (§9.13), as `Cx::can_be_held_weakly`.
    if of.weak && !is_object(k) && !(kinds::is_symbol(k) && !crate::symbol::is_registered(k)) {
        return DECLINE;
    }
    publish(cx);
    match table::put(cx.rt(), o, of, k, v) {
        Some(Ok(())) => o,
        _ => DECLINE,
    }
}

fn map_set(cx: &mut Cx, o: u64, k: u64, v: u64) -> u64 {
    put(cx, o, Class::MAP, k, v)
}

fn set_add(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    put(cx, o, Class::SET, k, UNDEFINED)
}

fn weak_map_set(cx: &mut Cx, o: u64, k: u64, v: u64) -> u64 {
    put(cx, o, Class::WEAK_MAP, k, v)
}

fn weak_set_add(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    put(cx, o, Class::WEAK_SET, k, UNDEFINED)
}

/// `delete`: true if the key was there.
#[inline(always)]
fn delete(cx: &Cx, o: u64, of: Class, k: u64) -> u64 {
    table::remove(cx.rt(), o, of, k).map_or(DECLINE, boolean)
}

fn map_delete(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    delete(cx, o, Class::MAP, k)
}

fn set_delete(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    delete(cx, o, Class::SET, k)
}

fn weak_map_delete(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    delete(cx, o, Class::WEAK_MAP, k)
}

fn weak_set_delete(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    delete(cx, o, Class::WEAK_SET, k)
}

/// `clear`. GC point (the new empty table): `o` is the receiver.
#[inline(always)]
fn clear(cx: &Cx, o: u64, of: Class) -> u64 {
    match table::is_unused(o, of) {
        None => return DECLINE,
        Some(true) => {}
        Some(false) => {
            publish(cx);
            table::clear(cx.rt(), o);
        }
    }
    UNDEFINED
}

fn map_clear(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    clear(cx, o, Class::MAP)
}

fn set_clear(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    clear(cx, o, Class::SET)
}

/// `new C()` for the constructor of a collection of `class` of the current realm:
/// OrdinaryCreateFromConstructor with new.target = `C`, whose `prototype` is `proto` for ever ({w: false,
/// e: false, c: false}), so no JS runs. With no iterable that is the whole constructor. GC point.
#[inline(always)]
fn new_empty(cx: &mut Cx, proto: IntrinsicId, class: abi::ObjectClass) -> u64 {
    let proto: Local<'_> = Local::from_bits(builtins::intrinsic(cx.rt(), proto));
    abi::Cx::new(cx).new_collection(proto, class).bits()
}

fn new_map(cx: &mut Cx, _: u64, _: u64, _: u64) -> u64 {
    new_empty(cx, IntrinsicId::MapPrototype, abi::ObjectClass::Map)
}

fn new_set(cx: &mut Cx, _: u64, _: u64, _: u64) -> u64 {
    new_empty(cx, IntrinsicId::SetPrototype, abi::ObjectClass::Set)
}

fn new_weak_map(cx: &mut Cx, _: u64, _: u64, _: u64) -> u64 {
    new_empty(cx, IntrinsicId::WeakMapPrototype, abi::ObjectClass::WeakMap)
}

fn new_weak_set(cx: &mut Cx, _: u64, _: u64, _: u64) -> u64 {
    new_empty(cx, IntrinsicId::WeakSetPrototype, abi::ObjectClass::WeakSet)
}

/// `get size`: the entry count.
#[inline(always)]
fn size(o: u64, of: Class) -> u64 {
    match table::size_of(o, of).map(i32::try_from) {
        Some(Ok(n)) => int32_bits(n),
        _ => DECLINE,
    }
}

fn map_size(_: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    size(o, Class::MAP)
}

fn set_size(_: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    size(o, Class::SET)
}

/// `keys`, `values` and `entries` (and `@@iterator`, which is one of them): a new iterator of the
/// current realm. GC point: `o` is the receiver.
#[inline(always)]
fn iterate(cx: &mut Cx, o: u64, class: abi::ObjectClass, keys: bool, values: bool) -> u64 {
    if object::slot_class(o) != Some(class.id()) {
        return DECLINE;
    }
    abi::Cx::new(cx)
        .new_iterator_of(o, class, keys, values)
        .bits()
}

fn map_keys(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    iterate(cx, o, abi::ObjectClass::Map, true, false)
}

fn map_values(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    iterate(cx, o, abi::ObjectClass::Map, false, true)
}

fn map_entries(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    iterate(cx, o, abi::ObjectClass::Map, true, true)
}

fn set_values(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    iterate(cx, o, abi::ObjectClass::Set, false, true)
}

fn set_entries(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    iterate(cx, o, abi::ObjectClass::Set, true, true)
}

/// `next` of a Map Iterator or a Set Iterator: a new result object of the current realm. No JS runs
/// and nothing throws: the receiver has the class, and an entry is an Array of 2.
#[inline(always)]
fn iterator_next(cx: &mut Cx, it: u64, class: abi::ObjectClass) -> u64 {
    if object::slot_class(it) != Some(class.id()) {
        return DECLINE;
    }
    // GC points: `it` is the receiver, in a register of the caller's frame, and the value is in a
    // Rust local.
    let (v, done) = match abi::Cx::new(cx).iterator_step(it) {
        Ok(Some(v)) => (v.bits(), false),
        Ok(None) => (UNDEFINED, true),
        Err(_) => unreachable!("an Array of 2 elements"),
    };
    object::new_iter_result(cx.rt(), v, done)
}

/// `next` of an Array iterator (`natives::iterator_next`, §23.1.5.1) for each step that runs no JS and
/// throws nothing:
///
/// | Iterated object | Its length | Element `i` |
/// |---|---|---|
/// | an Array ([`array_next`]) | the `length` | [`object::array_get`]; undefined for a hole that no index key can fill ([`hole`]) |
/// | a TypedArray that is in bounds | TypedArrayLength | `typed_array::get_element` |
/// | an `arguments` object as it was made | the count in field 0 | `arguments::element_value`: a mapped index reads its parameter |
/// | an ordinary object (kind OBJECT) with an own data property `length` that is an int32 of 0 or more | that number | its elements store |
///
/// The builtin takes every other step: a getter or a prototype may answer, or it throws. It also takes
/// the iterator of a string (the iterated value is one) and one whose `next` runs already (it is null).
///
/// The usual step is here: an element of an Array, which is an own data property. GC point.
fn array_iterator_next(cx: &mut Cx, it: u64, _: u64, _: u64) -> u64 {
    if !object::is_iterator(it) {
        return DECLINE;
    }
    let (target, i) = object::iterator_state(it);
    if !kinds::is_array(target) {
        return other_next(cx, it, target, i);
    }
    if object::iterator_kind(it) == object::iter_kind::VALUES
        && let Some(value) = object::array_get(target, i)
    {
        let rt = cx.rt();
        object::set_iterator_next(rt, it, i + 1);
        // GC point: `value` lives in a Rust local.
        return object::new_iter_result(rt, value, false);
    }
    array_next(cx, it, target, i)
}

/// The other steps of [`array_iterator_next`] over the Array `a`: the end, a key, an entry, a hole.
#[inline(never)]
fn array_next(cx: &mut Cx, it: u64, a: u64, i: u32) -> u64 {
    if i >= object::array_len(a) {
        return ended(cx, it, i);
    }
    let kind = object::iterator_kind(it);
    let value = if kind == object::iter_kind::KEYS {
        UNDEFINED
    } else if let Some(value) = object::array_get(a, i).or_else(|| hole(cx.rt(), a)) {
        value
    } else {
        return DECLINE;
    };
    step(cx, it, i, kind, value)
}

/// [`array_iterator_next`] over `target`, which is no Array.
#[inline(never)]
fn other_next(cx: &mut Cx, it: u64, target: u64, i: u32) -> u64 {
    let rt = cx.rt();
    if !kinds::is_cell_bits(target) {
        // Done before. (Null: `next` runs already.)
        return if target == UNDEFINED {
            object::new_iter_result(rt, UNDEFINED, true)
        } else {
            DECLINE
        };
    }
    let of = kinds::cell_kind(target);
    // (an element of a view of a fixed length)
    if kinds::is_view_kind(of)
        && object::iterator_kind(it) == object::iter_kind::VALUES
        && i != u32::MAX
        && let Some(v) = crate::typed_array::plain_get(rt, target, u64::from(i))
    {
        return step(cx, it, i, object::iter_kind::VALUES, v);
    }
    let len = if kinds::is_view_kind(of) {
        crate::typed_array::length(rt, target)
    } else if of == kinds::OBJECT.get() {
        own_length(rt, target)
    } else if of == kinds::ARGUMENTS.get() {
        crate::arguments::unmodified_length(rt, target).map(u64::from)
    } else {
        None
    };
    let Some(len) = len else {
        return DECLINE;
    };
    // The index of the cell has 32 bits: `natives::array_iterator_step` ends there too.
    if u64::from(i) >= len || i == u32::MAX {
        return ended(cx, it, i);
    }
    let kind = object::iterator_kind(it);
    let value = if kind == object::iter_kind::KEYS {
        UNDEFINED
    } else if kinds::is_view_kind(of) {
        // GC point (a BigInt): `it` is the receiver, and it holds the view.
        crate::typed_array::get_element(rt, target, f64::from(i))
    } else {
        let value = if of == kinds::OBJECT.get() {
            object::element_get(target, i)
        } else {
            crate::arguments::element_value(target, i)
        };
        let Some(value) = value else {
            return DECLINE;
        };
        value
    };
    step(cx, it, i, kind, value)
}

/// The end of the iterator `it` at index `i`: it is done for good.
#[inline(always)]
fn ended(cx: &mut Cx, it: u64, i: u32) -> u64 {
    let rt = cx.rt();
    object::set_iterator_state(rt, it, UNDEFINED, i);
    object::new_iter_result(rt, UNDEFINED, true)
}

/// The step `i` of the iterator `it` of `kind`: the index, the element `value`, or an Array of both.
/// GC point: the values live in Rust locals.
#[inline(always)]
fn step(cx: &mut Cx, it: u64, i: u32, kind: i32, value: u64) -> u64 {
    object::set_iterator_next(cx.rt(), it, i + 1);
    let value = match kind {
        object::iter_kind::VALUES => value,
        object::iter_kind::KEYS => number(f64::from(i)),
        _ => abi::Cx::new(cx)
            .entry_array(number(f64::from(i)), value)
            .bits(),
    };
    object::new_iter_result(cx.rt(), value, false)
}

/// The value of a missing index below the `length` of the Array `a`, if no index key can fill it: `a` has a
/// dense store and no index key in its property storage, and no prototype has one. These are the tests of
/// `property::find_index`. (An Array keeps no index key in its property storage, so the test of the shape
/// is a second guard only.)
#[inline(always)]
fn hole(rt: &Runtime, a: u64) -> Option<u64> {
    let absent = elements::dict_of(a).is_none()
        && !shape::is_dictionary(shape::shape_of(a))
        && !shape::proto_index_keys(rt);
    absent.then_some(UNDEFINED)
}

/// The `length` of the object `o` if it is an own data property with an int32 of 0 or more: then
/// LengthOfArrayLike(`o`) runs no JS and gives this number.
#[inline(always)]
fn own_length(rt: &Runtime, o: u64) -> Option<u64> {
    let (v, attrs) = props::own_get_with(rt, o, rt.atom(Atom::Length), key::Probe::Bits)?;
    if attrs & object::attr::ACCESSOR != 0 || !is_int32(v) {
        return None;
    }
    u64::try_from(int32_of(v)).ok()
}

fn map_iterator_next(cx: &mut Cx, it: u64, _: u64, _: u64) -> u64 {
    iterator_next(cx, it, abi::ObjectClass::MapIterator)
}

fn set_iterator_next(cx: &mut Cx, it: u64, _: u64, _: u64) -> u64 {
    iterator_next(cx, it, abi::ObjectClass::SetIterator)
}

// ---- String (§22.1) ------------------------------------------------------------------------

/// Code unit `i` of the flat string `s`, `Some(None)` for an int32 `i` outside it. `None` says
/// nothing: `i` is no int32, or `s` is a rope or no string.
#[inline(always)]
fn unit(s: u64, i: u64) -> Option<Option<u16>> {
    // As a u32, a negative index is above every length.
    if !is_int32(i) {
        return None;
    }
    let i = int32_of(i) as u32;
    match string::seq_read(s, i) {
        SeqRead::Unit(u) => Some(Some(u)),
        SeqRead::Range => Some(None),
        SeqRead::Other => string::flat_unit_at(s, i as usize).map(Some),
        SeqRead::Rope | SeqRead::NotString => None,
    }
}

/// The string of the one code unit `u`: the atom of a Latin-1 unit, else a new string.
#[inline(always)]
fn char_string(cx: &Cx, u: u16) -> u64 {
    if let Ok(c) = u8::try_from(u) {
        let made = cx.rt().single_char(c);
        if made != UNDEFINED {
            return made;
        }
    }
    new_char_string(cx, u)
}

/// [`char_string`] of a unit above Latin-1, and at the first use of another one. GC point.
#[inline(never)]
fn new_char_string(cx: &Cx, u: u16) -> u64 {
    publish(cx);
    match u8::try_from(u) {
        Ok(c) => string::single_char(cx.rt(), c),
        Err(_) => string::new_string_utf16(cx.rt(), &[u]),
    }
}

/// CodePointAt (§11.1.4): the unit, or the code point of the surrogate pair that starts there;
/// undefined outside the string.
fn code_point_at(_: &mut Cx, s: u64, i: u64, _: u64) -> u64 {
    let first = match unit(s, i) {
        Some(Some(first)) => first,
        Some(None) => return UNDEFINED,
        None => return DECLINE,
    };
    if first & 0xFC00 != 0xD800 {
        return int32_bits(i32::from(first));
    }
    // `i` is below the length, so `i` + 1 is an int32; past the end there is no pair.
    match unit(s, int32_bits(int32_of(i) + 1)) {
        Some(Some(second)) if second & 0xFC00 == 0xDC00 => {
            let (high, low) = (i32::from(first) - 0xD800, i32::from(second) - 0xDC00);
            int32_bits(0x10000 + (high << 10) + low)
        }
        _ => int32_bits(i32::from(first)),
    }
}

fn char_at(cx: &mut Cx, s: u64, i: u64, _: u64) -> u64 {
    match unit(s, i) {
        Some(Some(u)) => char_string(cx, u),
        Some(None) => cx.rt().atom(crate::atoms::Atom::Empty),
        None => DECLINE,
    }
}

fn from_char_code(cx: &mut Cx, _: u64, u: u64, _: u64) -> u64 {
    if !is_int32(u) {
        return DECLINE;
    }
    // ToUint16.
    char_string(cx, int32_of(u) as u16)
}

/// toLowerCase and toUpperCase of ASCII text, as `Cx::string_ascii_case`: the 26 letters from
/// `FIRST` on change. The same string when it has none of them. The builtin takes other text.
#[inline(always)]
fn ascii_case<const FIRST: u8>(cx: &mut Cx, s: u64) -> u64 {
    let flat = match kinds::cell_kind(s) {
        1 => s,
        3..=5 => flat_form(cx, s),
        _ => return DECLINE,
    };
    let string::JsStr::Latin1(text) = string::view(cx, flat) else {
        return DECLINE;
    };
    // No early exit: a vector loop.
    let (all, any) = text.iter().fold((0, false), |(all, any), &b| {
        (all | b, any | (b.wrapping_sub(FIRST) < 26))
    });
    if !all.is_ascii() {
        return DECLINE;
    }
    if any {
        changed_case::<FIRST>(cx, flat)
    } else {
        s
    }
}

/// The flat form of the CONS, SLICED or THIN string `s`, which keeps it alive. A rope is flattened,
/// as the builtin does it: JS cannot see that. GC point.
#[inline(never)]
fn flat_form(cx: &mut Cx, s: u64) -> u64 {
    publish(cx);
    string::flatten(cx, s)
}

/// [`ascii_case`] of the flat text `s` that changes. GC point: `s` is the receiver or its flat
/// form, and the receiver is in a register of the caller's frame.
#[inline(never)]
fn changed_case<const FIRST: u8>(cx: &Cx, s: u64) -> u64 {
    publish(cx);
    let map = |b: u8| b ^ (u8::from(b.wrapping_sub(FIRST) < 26) << 5);
    let string::JsStr::Latin1(text) = string::view(cx, s) else {
        unreachable!("the caller read this text");
    };
    if let [one] = text {
        return string::single_char(cx.rt(), map(*one));
    }
    string::new_latin1_with(cx.rt(), text.len(), |out| {
        for (o, &b) in out.iter_mut().zip(text) {
            *o = map(b);
        }
    })
}

fn to_lower_case(cx: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    ascii_case::<b'A'>(cx, s)
}

fn to_upper_case(cx: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    ascii_case::<b'a'>(cx, s)
}

/// String ( value ) as a function: a string is its own result; the string of a number may be a
/// new cell (`conv::number_string`).
fn string_of(cx: &mut Cx, _: u64, v: u64, _: u64) -> u64 {
    if is_string(v) {
        return v;
    }
    let Some(d) = as_number(v) else {
        return DECLINE;
    };
    if let Some(s) = crate::atoms::cached_number_string(cx.rt(), d) {
        return s;
    }
    publish(cx);
    crate::conv::number_string(cx, d)
}

// ---- Array (§23.1) -------------------------------------------------------------------------

/// Array.isArray: a proxy asks its target, or throws once revoked.
fn is_array(_: &mut Cx, _: u64, v: u64, _: u64) -> u64 {
    if crate::proxy::is_proxy(v) {
        return DECLINE;
    }
    boolean(kinds::is_array(v))
}

/// The Array `a` if its last elements change by plain stores: a dense kind, no level (sealed,
/// frozen, not extensible), no prototype object. So `length` is writable and an element that
/// comes or goes is no structural change.
#[inline(always)]
fn plain_array(a: u64) -> bool {
    kinds::is_array(a)
        && !crate::shape::is_prototype_object(a)
        && crate::elements::integrity_of(a) == 0
        && crate::elements::kind_of(a) != crate::elements::kind::DICTIONARY
        && crate::property::is_extensible(a)
}

/// Array.prototype.push ( v ) on a plain Array: the one store of `natives::array_push`.
fn push(cx: &mut Cx, a: u64, v: u64, _: u64) -> u64 {
    if !kinds::is_array(a) {
        return DECLINE;
    }
    // Not a GC point: no kind change, inside the store.
    if let Some(n) = abi::dense::push_in_place(cx.rt(), a, v) {
        return int32_bits(n as i32);
    }
    if !plain_array(a) || crate::shape::push_walks(cx.rt(), a) {
        return DECLINE;
    }
    push_grows(cx, a, v, object::array_len_dense(a))
}

/// [`push`] at the index `n` when the store must grow (also the first store of an Array) or the
/// elements kind must change. GC point: `a` and `v` are the receiver and the argument, in
/// registers of the caller's frame.
#[inline(never)]
fn push_grows(cx: &Cx, a: u64, v: u64, n: u32) -> u64 {
    // At the dense limit the Array moves to DICTIONARY: the builtin's.
    let holey = crate::elements::is_holey(crate::elements::kind_of(a));
    if n >= object::arr::MAX_HOLEY && object::is_past_dense_limit(a, u64::from(n) + 1, holey) {
        return DECLINE;
    }
    publish(cx);
    // `array_set` refuses such an index only for a DICTIONARY or a FROZEN Array.
    let stored = object::array_set(cx.rt(), a, n, v);
    debug_assert!(stored);
    int32_bits(n as i32 + 1)
}

/// Array.prototype.pop of a dense Array whose last element is there, or that is empty (`length`
/// is writable, so Set(O, "length", 0) changes nothing). The builtin takes a hole (a prototype may
/// have the index) and every other receiver.
fn pop(cx: &mut Cx, a: u64, _: u64, _: u64) -> u64 {
    if !plain_array(a) {
        return DECLINE;
    }
    let n = object::array_len_dense(a);
    if n == 0 {
        return UNDEFINED;
    }
    let Some(v) = object::array_get(a, n - 1) else {
        return DECLINE;
    };
    debug_assert!(v != HOLE);
    // Not a GC point: a cut of a dense store.
    let cut = object::array_set_length(cx.rt(), a, n - 1);
    debug_assert!(cut);
    v
}

// ---- Object (§20.1.3) ----------------------------------------------------------------------

/// Object.prototype.hasOwnProperty ( key ) of an object that is no proxy and has no hook of its
/// own, with a string or symbol key or an int32 at or above 0. A GC point only for a key that is
/// no atom yet.
fn has_own_property(cx: &mut Cx, o: u64, k: u64, _: u64) -> u64 {
    let simple = is_string(k) || kinds::is_symbol(k) || (is_int32(k) && int32_of(k) >= 0);
    let kind = kinds::cell_kind(o);
    if !simple || !is_object(o) || crate::exotic::is_routed(kind) {
        return DECLINE;
    }
    let key = if string::is_atom(k) {
        k
    } else {
        publish(cx);
        // No JS and no throw: the key is no object.
        match crate::key::to_property_key(cx, k) {
            Ok(key) => key,
            Err(_) => unreachable!("a string, a symbol or a number is a key"),
        }
    };
    boolean(crate::property::has_own_property(cx, o, key))
}

// ---- Promise (§27.2) -----------------------------------------------------------------------

/// Promise.resolve ( x ) of this realm's %Promise% (`Cx::promise_resolve`,
/// PROMISE-RESOLVE-FAST). `x` is no object: a new fulfilled promise. `x` is a promise whose
/// `constructor` is %Promise%, known from the place of the last lookup: `x` itself. `x` is another
/// object that has no `then` (`Cx::has_no_then`): a new fulfilled promise. The builtin takes every
/// other object.
fn promise_resolve(cx: &mut Cx, c: u64, x: u64, _: u64) -> u64 {
    if c != crate::builtins::intrinsic(cx.rt(), crate::builtins::IntrinsicId::Promise)
        || !is_object(c)
    {
        return DECLINE;
    }
    // A promise with no `then` on its chain is still a promise: IsPromise(x) comes first.
    if is_object(x) {
        if object::slot_class(x) == Some(abi::ObjectClass::Promise.id()) {
            let cache = cx.rt().jobs.promise_cache();
            if !cache.is_plain(x) || !cache.constructor_holds() {
                return DECLINE;
            }
            call::fast_hit!(22);
            return x;
        }
        if !abi::Cx::new(cx).has_no_then(x) {
            return DECLINE;
        }
    }
    abi::Cx::new(cx).resolved_in_place(x).unwrap_or(DECLINE)
}

/// `p.then(f)` of a plain promise (`Cx::then_in_place`): the builtin looks the species up when its
/// place is not known, and takes a rejected promise with no handler (the embedder's hook runs).
fn promise_then1(cx: &mut Cx, p: u64, f: u64, _: u64) -> u64 {
    abi::Cx::new(cx)
        .then_in_place(p, f, UNDEFINED)
        .unwrap_or(DECLINE)
}

/// Promise.prototype.catch ( r ): Invoke(p, "then", undefined, r), when `then` of a plain promise
/// is the built-in one with no JS run (`jobs::PromiseCache::then_holds`).
fn promise_catch(cx: &mut Cx, p: u64, r: u64, _: u64) -> u64 {
    if !(cx.rt().jobs.promise_cache().then_holds() || find_then(cx, p)) {
        return DECLINE;
    }
    abi::Cx::new(cx)
        .then_in_place(p, UNDEFINED, r)
        .unwrap_or(DECLINE)
}

/// Finds the place of `then` for the next calls, and says if the built-in one is there. The cache
/// has none before the first promise that was resolved with a promise, which makes the key: a
/// program that only calls `catch` would never get one. Nothing that JS can see changes. GC point
/// (the key).
#[cold]
#[inline(never)]
fn find_then(cx: &Cx, p: u64) -> bool {
    let rt = cx.rt();
    if object::slot_class(p) != Some(abi::ObjectClass::Promise.id()) {
        return false;
    }
    if rt.jobs.then_key() == UNDEFINED {
        rt.jobs.set_then_key(crate::atoms::intern_str(rt, "then"));
    }
    let cache = rt.jobs.promise_cache();
    cache.fill(rt);
    cache.then_holds()
}

// ---- the charCodeAt arm (M15-P1 CHARCODE) --------------------------------------------------

/// `s.charCodeAt(i)`: the code unit. A test can turn it off on its thread
/// (`call::CHAR_CODE_ARM_OFF`); with feature `ic-stats` each way out has its count
/// (`abi::strings::char_code_stats`).
fn char_code_at(_: &mut Cx, s: u64, i: u64, _: u64) -> u64 {
    #[cfg(test)]
    if call::CHAR_CODE_ARM_OFF.get() {
        return DECLINE;
    }
    if !is_int32(i) {
        abi::strings::char_code_count!(Index);
        return DECLINE;
    }
    // As a u32, a negative index is at or above 2^31, above every length.
    let i = int32_of(i) as u32;
    let u = match string::seq_read(s, i) {
        SeqRead::Unit(u) => u,
        SeqRead::Other => match string::flat_unit_at(s, i as usize) {
            Some(u) => u,
            None => {
                abi::strings::char_code_count!(Index);
                return DECLINE;
            }
        },
        SeqRead::Rope => {
            abi::strings::char_code_count!(Rope);
            return DECLINE;
        }
        SeqRead::Range => {
            abi::strings::char_code_count!(Index);
            return DECLINE;
        }
        SeqRead::NotString => {
            abi::strings::char_code_count!(NotString);
            return DECLINE;
        }
    };
    #[cfg(test)]
    call::CHAR_CODE_ARM_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(9);
    abi::strings::char_code_count!(Arm);
    int32_bits(i32::from(u))
}

/// The forms, by name. The builtin table names them (`ep9_vm::internals::leaf`).
pub mod forms {
    use super::Leaf;
    pub use super::more::forms::*;
    pub use super::scalar::forms::*;

    pub const MATH_FLOOR: Leaf = Leaf::pure(1, super::floor);
    pub const MATH_CEIL: Leaf = Leaf::pure(1, super::ceil);
    pub const MATH_TRUNC: Leaf = Leaf::pure(1, super::trunc);
    pub const MATH_ROUND: Leaf = Leaf::pure(1, super::round);
    pub const MATH_ABS: Leaf = Leaf::pure(1, super::abs);
    pub const MATH_SQRT: Leaf = Leaf::pure(1, super::sqrt);
    pub const MATH_SIGN: Leaf = Leaf::pure(1, super::sign);
    pub const MATH_MAX: Leaf = Leaf::pure(2, super::max);
    pub const MATH_MIN: Leaf = Leaf::pure(2, super::min);
    pub const MATH_IMUL: Leaf = Leaf::pure(2, super::imul);
    pub const MATH_RANDOM: Leaf = Leaf::pure(0, super::random);
    pub const MAP_GET: Leaf = Leaf::pure(1, super::map_get);
    pub const MAP_HAS: Leaf = Leaf::pure(1, super::map_has);
    pub const SET_HAS: Leaf = Leaf::pure(1, super::set_has);
    pub const WEAK_MAP_GET: Leaf = Leaf::pure(1, super::weak_map_get);
    pub const WEAK_MAP_HAS: Leaf = Leaf::pure(1, super::weak_map_has);
    pub const WEAK_SET_HAS: Leaf = Leaf::pure(1, super::weak_set_has);
    pub const MAP_SET: Leaf = Leaf::pure(2, super::map_set);
    pub const MAP_DELETE: Leaf = Leaf::pure(1, super::map_delete);
    pub const MAP_CLEAR: Leaf = Leaf::pure(0, super::map_clear);
    pub const SET_CLEAR: Leaf = Leaf::pure(0, super::set_clear);
    pub const SET_ADD: Leaf = Leaf::pure(1, super::set_add);
    pub const SET_DELETE: Leaf = Leaf::pure(1, super::set_delete);
    pub const WEAK_MAP_SET: Leaf = Leaf::pure(2, super::weak_map_set);
    pub const WEAK_MAP_DELETE: Leaf = Leaf::pure(1, super::weak_map_delete);
    pub const WEAK_SET_ADD: Leaf = Leaf::pure(1, super::weak_set_add);
    pub const WEAK_SET_DELETE: Leaf = Leaf::pure(1, super::weak_set_delete);
    pub const NEW_MAP: Leaf = Leaf::new(super::new_map);
    pub const NEW_SET: Leaf = Leaf::new(super::new_set);
    pub const NEW_WEAK_MAP: Leaf = Leaf::new(super::new_weak_map);
    pub const NEW_WEAK_SET: Leaf = Leaf::new(super::new_weak_set);
    pub const MAP_SIZE: Leaf = Leaf::getter(super::map_size);
    pub const SET_SIZE: Leaf = Leaf::getter(super::set_size);
    pub const MAP_KEYS: Leaf = Leaf::gc(0, super::map_keys);
    pub const MAP_VALUES: Leaf = Leaf::gc(0, super::map_values);
    pub const MAP_ENTRIES: Leaf = Leaf::gc(0, super::map_entries);
    pub const SET_VALUES: Leaf = Leaf::gc(0, super::set_values);
    pub const SET_ENTRIES: Leaf = Leaf::gc(0, super::set_entries);
    pub const MAP_ITERATOR_NEXT: Leaf = Leaf::gc(0, super::map_iterator_next);
    pub const SET_ITERATOR_NEXT: Leaf = Leaf::gc(0, super::set_iterator_next);
    pub const STRING_CODE_POINT_AT: Leaf = Leaf::pure(1, super::code_point_at);
    pub const STRING_CHAR_AT: Leaf = Leaf::pure(1, super::char_at);
    pub const STRING_FROM_CHAR_CODE: Leaf = Leaf::pure(1, super::from_char_code);
    pub const STRING_TO_LOWER_CASE: Leaf = Leaf::pure(0, super::to_lower_case);
    pub const STRING_TO_UPPER_CASE: Leaf = Leaf::pure(0, super::to_upper_case);
    pub const STRING: Leaf = Leaf::pure(1, super::string_of);
    pub const ARRAY_IS_ARRAY: Leaf = Leaf::pure(1, super::is_array);
    pub const ARRAY_POP: Leaf = Leaf::pure(0, super::pop);
    pub const OBJECT_HAS_OWN_PROPERTY: Leaf = Leaf::pure(1, super::has_own_property);
    pub const PROMISE_RESOLVE: Leaf = Leaf::gc(1, super::promise_resolve);
    pub const PROMISE_THEN: Leaf = Leaf::gc(1, super::promise_then1);
    pub const PROMISE_CATCH: Leaf = Leaf::gc(1, super::promise_catch);
    pub const REGEXP_TEST: Leaf = Leaf::gc(1, crate::regexp::ready::test);
    pub const REGEXP_EXEC: Leaf = Leaf::gc(1, crate::regexp::ready::exec);
    pub const STRING_MATCH: Leaf = Leaf::gc(1, crate::regexp::ready::match_);
    pub const STRING_SEARCH: Leaf = Leaf::gc(1, crate::regexp::ready::search);
    pub const STRING_SPLIT: Leaf = Leaf::gc(1, crate::regexp::ready::split);
    pub const STRING_REPLACE: Leaf = Leaf::gc(2, crate::regexp::ready::replace);
    pub const STRING_MATCH_ALL: Leaf = Leaf::gc(1, crate::regexp::match_all::match_all);
    pub const REGEXP_ITERATOR_NEXT: Leaf = Leaf::gc(0, crate::regexp::match_all::next);
    /// The mark of `Function.prototype.apply` and `call`.
    pub const FUNCTION_FORWARD: Leaf = Leaf {
        f: None,
        key: super::FORWARD,
    };
    /// The mark of `Reflect.construct`.
    pub const REFLECT_CONSTRUCT: Leaf = Leaf {
        f: None,
        key: super::CONSTRUCT,
    };
}

/// The form and the key of the host function `f` if it is one of the VM's own functions with a
/// form (`FunctionInfo::host` asks for each host function): known by its pointer, under any name
/// and in any table. No function here is generic, so each has one address; a compare that failed
/// would only leave the call to the host call.
pub(crate) fn of_host_function(f: crate::host::HostFn) -> (Option<LeafFn>, u8) {
    let is = |g: crate::host::HostFn| core::ptr::fn_addr_eq(f, g);
    if is(abi::strings::char_code_at) {
        Leaf::pure(1, char_code_at).parts()
    } else if is(crate::natives::array_push) {
        Leaf::pure(1, push).parts()
    } else if is(crate::natives::iterator_next) {
        Leaf::gc(0, array_iterator_next).parts()
    } else if is(crate::natives::object_to_string) {
        Leaf::gc(0, more::object_to_string).parts()
    } else if is(crate::natives::string_iterator_next) {
        Leaf::gc(0, more::string_iterator_next).parts()
    } else if is(crate::natives::object_constructor) {
        Leaf::gc(1, scalar::object_of).parts()
    } else {
        (None, 0)
    }
}

// The forms of the String, Number, Math, Date and other functions (lane builtin-map).
mod more;
pub(crate) use more::{ANY, LIST, MOST_LISTED, ShortData, is_view_getter, with_list};
pub use more::{DateField, Short, ShortList};
// The forms of functions of one Number, BigInt, Symbol, Error or Date.
mod scalar;
// Math.max, Math.min, Math.hypot and String.fromCharCode of many values.
pub(crate) mod many;

const _: () = assert!(NULL != DECLINE && UNDEFINED != DECLINE && FALSE != DECLINE);
