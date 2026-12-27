//! Math.max, Math.min, Math.hypot and String.fromCharCode of many values. Their forms in `leaf.rs` take the one or two
//! values of most calls; a call with more, or with the values in an Array, comes here.
//!
//! ```text
//! f(a, b, c, ...)       slow/call.rs host_entry        of_list
//! f(...array)           slow/call.rs spread_entry      of_array
//! f.apply(x, array)     slow/call.rs call_forwarder    of_array
//! ```
//!
//! A primitive value whose ToNumber does not throw is converted here ([`plain_double`]). Any other object, a Symbol, a
//! BigInt, a rope, a hole and too many values give the call back. The host call takes its steps from the first argument
//! on, so the form looks at each value before it starts ([`look`]): it does no work that the host call does again.

use super::scalar::{is_plain, plain_double};
use super::{DECLINE, LeafFn, extreme, is_int32, number, publish};
use crate::abi::dense;
use crate::conv::as_number;
use crate::frame::int32_of;
use crate::function_info::FunctionInfo;
use crate::interp::Cx;
use crate::object::{self, delems};
use crate::runtime::val;
use crate::{call, elements, kinds, string};
use ep9_heap::Slot;

#[derive(Clone, Copy)]
enum Many {
    Max,
    Min,
    Hypot,
    Units,
}

/// The most values of Math.hypot here, and of String.fromCharCode.
const MOST_SQUARES: usize = 16;
const MOST_UNITS: usize = 1 << 14;
/// Up to here the units of String.fromCharCode need no heap memory.
const FEW_UNITS: usize = 256;

/// The function of the form of `fi`, if it is one of this file. Known by the pointer of its form: no such form is
/// generic, so each has one address, and a compare that failed would only leave the call to the host call.
#[inline(always)]
fn of(fi: &FunctionInfo) -> Option<Many> {
    if fi.leaf_key != super::key(1) && fi.leaf_key != super::key(2) {
        return None;
    }
    let form = fi.leaf?;
    let is = |g: LeafFn| core::ptr::fn_addr_eq(form, g);
    if is(super::max) {
        Some(Many::Max)
    } else if is(super::min) {
        Some(Many::Min)
    } else if is(super::from_char_code) {
        Some(Many::Units)
    } else if is(super::more::hypot) {
        Some(Many::Hypot)
    } else {
        None
    }
}

/// True if [`of_list`] and [`of_array`] know the function.
#[inline(always)]
pub(crate) fn knows(fi: &FunctionInfo) -> bool {
    of(fi).is_some()
}

/// True if the function takes `n` values.
#[inline(always)]
fn takes(many: Many, n: usize) -> bool {
    match many {
        Many::Max | Many::Min => n != 0,
        Many::Hypot => n <= MOST_SQUARES,
        Many::Units => n <= MOST_UNITS,
    }
}

#[inline(always)]
fn is_number(v: u64) -> bool {
    val(v).is_number()
}

/// What the look at the values found.
#[derive(Clone, Copy)]
enum Look {
    Numbers,
    /// Numbers, and values that [`plain_double`] converts.
    Plain,
}

/// The look at `values`: a block of 8 Numbers is one test. `None`: one is no such value (or a hole).
#[inline(always)]
fn look(values: &[Slot]) -> Option<Look> {
    let mut found = Look::Numbers;
    for block in values.chunks(8) {
        if block.iter().fold(true, |all, v| all & is_number(v.bits())) {
            continue;
        }
        found = Look::Plain;
        if !block
            .iter()
            .map(Slot::bits)
            .all(|v| is_number(v) || is_plain(v))
        {
            return None;
        }
    }
    Some(found)
}

/// ToNumber of a value that [`look`] saw.
#[inline(always)]
fn double(cx: &Cx, v: u64) -> f64 {
    if let Some(x) = as_number(v) {
        return x;
    }
    let x = plain_double(cx, v);
    debug_assert!(x.is_some());
    x.unwrap_or(f64::NAN)
}

/// The answer for `values`, which [`takes`] and [`look`] know. GC point, after the last read of a value.
#[inline(never)]
fn of_values(cx: &mut Cx, many: Many, values: &[Slot], found: Look) -> u64 {
    let numbers = values.iter().map(Slot::bits);
    match (many, found) {
        (Many::Max, Look::Numbers) => numbers.reduce(extreme::<true>).unwrap_or(DECLINE),
        (Many::Min, Look::Numbers) => numbers.reduce(extreme::<false>).unwrap_or(DECLINE),
        (Many::Units, _) => text(cx, values, |cx, v| {
            let v = v.bits();
            if is_int32(v) {
                int32_of(v)
            } else {
                ep9_value::to_int32(double(cx, v))
            }
        }),
        _ => of_doubles(cx, many, values, |cx, v| double(cx, v.bits())),
    }
}

/// [`of_values`], where `double` gives the double of a value.
#[inline(always)]
fn of_doubles(cx: &mut Cx, many: Many, values: &[Slot], double: impl Fn(&Cx, &Slot) -> f64) -> u64 {
    match many {
        Many::Max => number(values.iter().fold(f64::NEG_INFINITY, |r, v| {
            let x = double(cx, v);
            if x > r {
                x
            } else if x < r {
                r
            } else {
                // (a NaN stays; +0 is above -0)
                let last = x.is_nan() || (x == r && x.is_sign_positive());
                if last { x } else { r }
            }
        })),
        Many::Min => number(values.iter().fold(f64::INFINITY, |r, v| {
            let x = double(cx, v);
            if x < r {
                x
            } else if x > r {
                r
            } else {
                let last = x.is_nan() || (x == r && x.is_sign_negative());
                if last { x } else { r }
            }
        })),
        Many::Hypot => {
            let mut to = [0.0; MOST_SQUARES];
            let to = &mut to[..values.len()];
            for (to, v) in to.iter_mut().zip(values) {
                *to = double(cx, v);
            }
            number(ep9_math::hypot_js(to))
        }
        Many::Units => text(cx, values, |cx, v| ep9_value::to_int32(double(cx, v))),
    }
}

/// [`of_values`] of the words of a store of raw doubles with no hole.
#[inline(never)]
fn of_raw_doubles(cx: &mut Cx, many: Many, words: &[Slot]) -> u64 {
    of_doubles(cx, many, words, |_, w| f64::from_bits(w.bits()))
}

/// The text of the units ToUint16(`unit(value)`).
#[inline(always)]
fn text(cx: &mut Cx, values: &[Slot], unit: impl Fn(&Cx, &Slot) -> i32) -> u64 {
    let (mut few, mut more) = ([0; FEW_UNITS], Vec::new());
    let units = match few.get_mut(..values.len()) {
        Some(units) => units,
        None => {
            more.resize(values.len(), 0);
            &mut more[..]
        }
    };
    for (to, v) in units.iter_mut().zip(values) {
        *to = unit(cx, v) as u16;
    }
    publish(cx);
    string::new_string_utf16(cx.rt(), units)
}

/// The place of a call: the live top frame, published with its call instruction, and the instruction after it.
type Place = (*mut u64, *const u8);

/// The answer that `answer` gives for a call of `n` values. `None`: no room for its frame.
#[inline(always)]
fn given(cx: &mut Cx, place: Place, n: u32, answer: impl FnOnce(&mut Cx) -> u64) -> Option<u64> {
    if !call::leaf_call_fits(cx, place.0, n) {
        return None;
    }
    (cx.out_fp, cx.out_pc) = place;
    let v = answer(cx);
    (cx.out_fp, cx.out_pc) = place;
    #[cfg(test)]
    call::LEAF_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(39);
    Some(v)
}

/// The answer of the function `fi` for `args` (the address of the first argument, and their count). `None`: nothing
/// is done, and the host call takes the call. GC point.
///
/// # Safety
/// `place` is a [`Place`]; `args` are valid Values in ascending order, which its frame keeps alive.
#[inline(never)]
pub(crate) unsafe fn of_list(
    cx: &mut Cx,
    place: Place,
    fi: &FunctionInfo,
    args: (*const u64, u32),
) -> Option<u64> {
    let (many, n) = (of(fi)?, args.1 as usize);
    if !takes(many, n) {
        return None;
    }
    // SAFETY: caller contract (a [`Slot`] is the word of a Value); no JS runs while the form reads them.
    let values = unsafe { core::slice::from_raw_parts(args.0.cast::<Slot>(), n) };
    let found = look(values)?;
    given(cx, place, args.1, |cx| of_values(cx, many, values, found))
}

/// [`of_list`] of the elements of `list`, if it is an Array with an element at each index below its length (so no
/// getter runs, and no prototype is read).
///
/// # Safety
/// `place` is a [`Place`], whose frame keeps `list` alive.
#[inline(never)]
pub(crate) unsafe fn of_array(
    cx: &mut Cx,
    place: Place,
    fi: &FunctionInfo,
    list: u64,
) -> Option<u64> {
    let many = of(fi)?;
    if !kinds::is_array(list) {
        return None;
    }
    let n = object::array_len(list);
    if n as usize > MOST_UNITS || !takes(many, n as usize) {
        return None;
    }
    let packed = |kind| elements::kind_of(list) == kind;
    let (words, doubles) = dense::words_of(list)?;
    if doubles {
        if !packed(elements::kind::PACKED_DOUBLE) && words.iter().any(|w| w.bits() == delems::HOLE)
        {
            return None;
        }
        return given(cx, place, n, |cx| of_raw_doubles(cx, many, words));
    }
    let found = if packed(elements::kind::PACKED_INT32) {
        Look::Numbers
    } else {
        look(words)?
    };
    given(cx, place, n, |cx| of_values(cx, many, words, found))
}
