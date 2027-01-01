//! The short bodies of some steps of T1 code: the common case of an instruction whose T0 body is cold.
//!
//! ```text
//!  T1 text ──► interp::step_op::<Name>     the operands
//!                front::<Name>              the common case: the new accumulator, and back to the text
//!                  0: the T0 body           every other case, with nothing changed
//! ```
//!
//! | Step | The case here |
//! |---|---|
//! | `Add` | a string with a string or a number, at a site with the record of the pair |
//! | `ToString` | a number (the text has the string) |
//! | `CreateEmptyObjectLiteral` | the cell from the TLAB |
//! | `CreateEmptyArrayLiteral` | a site with its shape, the cell from the TLAB |
//! | `CreateClosure` | a function that is no generator and not async, the cell from the TLAB |
//! | `CreateFunctionContext`, `CreateBlockContext` | the cell from the TLAB |
//! | `StaInArrayLiteral` | the missing element of a new Array (`keyed_ic::literal_element`) |
//! | `CreateRegExpLiteral` | a pattern that this GC epoch has seen |
//! | `GetIterator` | an Array with the iterator of its realm |
//! | `ForInEnumerate` | an object whose shape has its keys in the cache (`property::ForInCache`) |
//! | `ForInNext` | an element of an Array, from the second key on |
//! | `GetKeyedProperty` | an element of an Array by a string: `a[k]` in a `for-in`; an element that is not there |
//!
//! The T0 handlers of these are cold on purpose: a handler with the case would save registers for each run
//! (H15). A step is a plain call, so it has room for it. The bodies of the closures, the contexts and `[]` are fast
//! ones in T0 too; here they have no call in them, so a step saves no register for them.
//!
//! No body here runs JS, pushes a frame or throws, so the tests after a cold body (`native::step_cold`: another
//! frame, an exception, the debugger) have nothing to find. A body that gives 0 has not changed a thing that a
//! script or the feedback can see.
//!
//! A cell from the TLAB (`Heap::alloc_in_tlab`) is no GC point: with no room, and under GC stress, the T0 body makes
//! it. Each body with another allocation is a GC point: it publishes the frame first (`Runtime::enter`), and each
//! Value it holds is in the frame or in a Rust local.

use ep9_value::Word0;

use crate::abi::ready;
use crate::builtins::BuiltinId;
use crate::frame::UNDEFINED;
use crate::interp::dsl::{FSlot, K, R};
use crate::interp::{Cx, St};
use crate::object::{self, is_string};
use crate::runtime::{Root, Runtime, val};
use crate::{
    call, closure_site, conv, key, keyed_ic, kinds, literal_site, natives, profile, property,
    regexp, string,
};

/// The in-object slots of a new `{}` (`object::new_object` under %Object.prototype%).
const PLAIN_SLOTS: u8 = 4;

/// Picks the first block for an opcode with a body in [`front`].
macro_rules! if_front {
    (Add { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ToString { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateEmptyObjectLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (StaInArrayLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateRegExpLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (GetIterator { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ForInEnumerate { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (ForInNext { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateClosure { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateFunctionContext { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateBlockContext { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    (CreateEmptyArrayLiteral { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    ($other:ident { $($y:tt)* } else { $($n:tt)* }) => { $($n)* };
}
pub(crate) use if_front;

/// Picks the first block for an opcode with a test in [`split`]: its short body and its T0 fast body are in a
/// function apart (`interp::step_op`), which the step goes to with a jump. The bodies save registers on entry, and
/// the operands that have no case there (`a[k]` of a typed array) are common too: they do not pay for that.
macro_rules! if_split {
    (GetKeyedProperty { $($y:tt)* } else { $($n:tt)* }) => { $($y)* };
    ($other:ident { $($y:tt)* } else { $($n:tt)* }) => { $($n)* };
}
pub(crate) use if_split;

/// The tests of [`if_split`], by the name of the opcode: true if the short body or the T0 fast body can have a case
/// for the operands. With false the step runs the cold body.
#[allow(non_snake_case)]
pub(crate) mod split {
    use super::*;

    #[inline(always)]
    pub(crate) fn GetKeyedProperty(st: &St<'_>, object: R, _: FSlot) -> bool {
        // (`keyed_ic::fast_get` answers a symbol key alone.)
        kinds::is_array(st.reg(object)) || kinds::is_symbol(st.acc)
    }
}

/// The bodies, by the name of the opcode: the operands of its `op!`, and the new accumulator or 0.
#[allow(non_snake_case)]
pub(crate) mod front {
    use super::*;

    #[inline(always)]
    pub(crate) fn Add(st: &mut St<'_>, lhs: R, s: FSlot) -> u64 {
        let (l, r) = (st.reg(lhs), st.acc);
        if !(is_string(l) || is_string(r)) {
            return 0;
        }
        let bits = profile::text_pair_bits(l, r);
        if bits == 0 || profile::adds_bit(st, s, bits) {
            return 0;
        }
        if is_string(l)
            && is_string(r)
            && let Some(c) = string::concat_in_tlab(st.rt(), l, r)
        {
            return c;
        }
        join(st.cx, st.fp, st.pc, l, r)
    }

    #[inline(always)]
    pub(crate) fn ToString(st: &mut St<'_>) -> u64 {
        let v = st.acc;
        if is_string(v) {
            return v;
        }
        let Some(d) = conv::as_number(v) else {
            return 0;
        };
        st.rt().enter(st.fp, st.pc);
        conv::number_string(st.cx, d)
    }

    #[inline(always)]
    pub(crate) fn CreateEmptyObjectLiteral(st: &mut St<'_>) -> u64 {
        let rt = st.rt();
        rt.enter(st.fp, st.pc);
        empty_object(rt)
    }

    #[inline(always)]
    pub(crate) fn CreateEmptyArrayLiteral(st: &mut St<'_>, s: FSlot) -> u64 {
        literal_site::empty_array_in_tlab(st.rt(), st.info(), s)
    }

    #[inline(always)]
    pub(crate) fn CreateClosure(st: &mut St<'_>, function: K, s: FSlot, _: u8) -> u64 {
        let f = closure_site::closure_in_tlab(st.rt(), st.fp, function.0);
        profile::record_closure(st, s, f);
        f
    }

    #[inline(always)]
    pub(crate) fn CreateFunctionContext(st: &mut St<'_>, scope: K, slots: u32) -> u64 {
        closure_site::context_in_tlab(st.rt(), st.fp, scope.0, slots, false)
    }

    #[inline(always)]
    pub(crate) fn CreateBlockContext(st: &mut St<'_>, scope: K) -> u64 {
        closure_site::context_in_tlab(st.rt(), st.fp, scope.0, 0, true)
    }

    #[inline(always)]
    pub(crate) fn StaInArrayLiteral(st: &mut St<'_>, array: R, index: R, s: FSlot) -> u64 {
        let (a, i, v) = (st.reg(array), st.reg(index), st.acc);
        if keyed_ic::literal_element(st.cx, (st.pc, st.fp), a, i, v, s) {
            v
        } else {
            0
        }
    }

    #[inline(always)]
    pub(crate) fn CreateRegExpLiteral(st: &mut St<'_>, pattern: K, _: FSlot, flags: u16) -> u64 {
        let rt = st.rt();
        rt.enter(st.fp, st.pc);
        let source = st.constant(pattern);
        regexp::results::literal_again(rt, st.cx.realm, source, flags).unwrap_or(0)
    }

    #[inline(always)]
    pub(crate) fn GetIterator(st: &mut St<'_>, object: R, _: FSlot, _: FSlot) -> u64 {
        let v = st.reg(object);
        if !kinds::is_array(v) {
            return 0;
        }
        array_iterator(st.cx, st.fp, st.pc, v)
    }

    #[inline(always)]
    pub(crate) fn ForInEnumerate(st: &mut St<'_>, receiver: R) -> u64 {
        property::for_in_cached(st.rt(), st.reg(receiver)).unwrap_or(0)
    }

    // (`slow::for_in_next`. The first key records the shape of the receiver.)
    #[inline(always)]
    pub(crate) fn ForInNext(st: &mut St<'_>, receiver: R, index: R, cache: R, _: FSlot) -> u64 {
        let (o, keys) = (st.reg(receiver), st.reg(cache.plus(1)));
        let i = val(st.reg(index)).as_int32().unwrap_or(0);
        if i <= 0 || !kinds::is_array(o) || !kinds::is_array(keys) {
            return 0;
        }
        match object::array_get(keys, i as u32) {
            Some(k) if array_element(o, k).is_some() => k,
            _ => 0,
        }
    }

    #[inline(always)]
    pub(crate) fn GetKeyedProperty(st: &mut St<'_>, object: R, s: FSlot) -> u64 {
        let (o, k) = (st.reg(object), st.acc);
        if !kinds::is_array(o) {
            return 0;
        }
        let v = if is_string(k) {
            array_element(o, k)
        } else {
            keyed_ic::missing_element(st.rt(), o, k).then_some(UNDEFINED)
        };
        let Some(v) = v else {
            return 0;
        };
        profile::record_keyed_cold(st, s, o, k);
        v
    }
}

/// The element of the Array `o` that `k` names, if `k` is an array index as a string and the element is there.
#[inline(always)]
fn array_element(o: u64, k: u64) -> Option<u64> {
    object::array_get(o, key::array_index_of(k)?)
}

/// A new `{}` with the cell from the TLAB; 0: there is no room. The first one makes the shape: a GC point.
#[inline(always)]
fn empty_object(rt: &Runtime) -> u64 {
    const SIZE: usize = object::obj::FIXED + 8 * PLAIN_SLOTS as usize;
    let proto = rt.root(Root::ObjectPrototype);
    let shape = ready::of(rt).root_shape(rt, proto, kinds::OBJECT, PLAIN_SLOTS);
    let word0 = Word0::pack(
        rt.heap.shape_id_of(object::cell(shape)),
        ep9_heap::gc_state::WHITE,
        kinds::OBJECT.get(),
        u16::from(PLAIN_SLOTS),
    );
    // SAFETY: an OBJECT cell with 4 in-object slots has this size, and `shape` is a live shape of that form. Each
    // slot is `undefined`.
    let o = unsafe { rt.heap.alloc_in_tlab(SIZE, word0) };
    o.map_or(0, |o| o.to_value().to_bits())
}

/// `l + r` for 2 strings or a string and a number: ToString of the number, then the join. 0 when the result is
/// too long (the T0 body throws). GC point.
#[inline(never)]
fn join(cx: &mut Cx, fp: *mut u64, pc: *const u8, l: u64, r: u64) -> u64 {
    cx.rt().enter(fp, pc);
    let text = |cx: &mut Cx, v: u64| match conv::as_number(v) {
        Some(d) => conv::number_string(cx, d),
        None => v,
    };
    let l = text(cx, l);
    let r = text(cx, r);
    debug_assert!(is_string(l) && is_string(r) && l != UNDEFINED);
    string::concat(cx.rt(), l, r).unwrap_or(0)
}

/// `interp::slow::get_iterator` of the Array `o` whose `@@iterator` is %Array.prototype.values% of the realm:
/// that native makes an Array Iterator and runs no JS. 0 for another `@@iterator`. GC point.
#[inline(never)]
fn array_iterator(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64) -> u64 {
    let rt = cx.rt();
    if !call::human_fast_paths(rt) {
        return 0;
    }
    let kept = ready::of(rt);
    let values = BuiltinId::new(natives::VM_BLOCK, natives::vm::ARRAY_VALUES);
    let Some(method) = kept.iterator_above(rt, o) else {
        return 0;
    };
    if kept.builtin(rt, ready::Builtin::ArrayValues, values) != Some(method) {
        return 0;
    }
    rt.enter(fp, pc);
    natives::new_array_iterator(rt, o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{config, isolate};

    /// The ShapeId, the kind and the flags of the cell `v`.
    fn head(v: u64) -> (u32, u8, u16) {
        // SAFETY: `v` is a live cell: no GC runs between its allocation and this read.
        let h = unsafe { object::cell(v).header() };
        (h.shape_id().get(), h.kind(), h.flags())
    }

    #[test]
    fn t1_step_joins_are_the_joins_of_t0() {
        let mut iso = isolate(config(crate::Dispatch::DEFAULT, false));
        iso.with_cx(|cx| {
            let rt = cx.rt();
            let texts: Vec<u64> = [0usize, 1, 2, 3, 7, 8, 9, 12, 13, 14, 40]
                .into_iter()
                .flat_map(|n| {
                    let bytes: Vec<u8> = (0..n).map(|i| b'a' + (i % 26) as u8).collect();
                    let units: Vec<u16> = (0..n).map(|i| 0x2020 + i as u16).collect();
                    [
                        string::new_string_latin1(rt, &bytes),
                        string::new_string_utf16(rt, &units),
                    ]
                })
                .collect();
            let mut made = 0;
            for &a in &texts {
                for &b in &texts {
                    let want = string::concat(rt, a, b).expect("a short text");
                    let got = string::concat_in_tlab(rt, a, b).expect("flat parts and room");
                    assert_eq!(head(got), head(want));
                    assert_eq!(string::to_rust_string(got), string::to_rust_string(want));
                    made += 1;
                }
            }
            assert_eq!(made, 22 * 22);
            // A short result with a part that is no SEQ string goes to the T0 body.
            let rope = string::concat(rt, texts[14], texts[14]).expect("a rope");
            assert!(string::concat_in_tlab(rt, rope, texts[2]).is_some());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn t1_step_empty_object_is_the_one_of_t0() {
        let mut iso = isolate(config(crate::Dispatch::DEFAULT, false));
        iso.with_cx(|cx| {
            let rt = cx.rt();
            let want = object::new_plain_object(rt);
            for _ in 0..3 {
                let got = empty_object(rt);
                assert_ne!(got, 0, "there is room");
                assert_eq!(head(got), head(want));
                assert_eq!(object::proto_of(got), object::proto_of(want));
                for at in (8..object::obj::FIXED + 8 * PLAIN_SLOTS as usize).step_by(8) {
                    let word = |o: u64| object::rd(object::cell(o), at);
                    assert_eq!(word(got), word(want), "the word at {at}");
                }
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn t1_step_bodies_leave_a_stressed_heap_to_t0() {
        let mut iso = isolate(config(crate::Dispatch::DEFAULT, true));
        iso.with_cx(|cx| {
            let rt = cx.rt();
            assert_eq!(empty_object(rt), 0);
            Ok(())
        })
        .unwrap();
    }
}
