//! Leaf forms of functions of one value: Number, BigInt, Symbol, Error and Date (the rules are those of
//! `leaf.rs`).
//!
//! ```text
//! Number ( value )                a Number, a BigInt, a plain Date, what `plain_double` converts  1 argument
//! Symbol.prototype.toString       a Symbol with a flat description                                0
//! Symbol.for, Symbol.keyFor       a string that is an atom; a Symbol                              1
//! BigInt.asIntN, BigInt.asUintN   an int32 and a BigInt: `bigint::short_as_n`                     2
//! Error.isError                   any value                                                       1
//! Object ( value )                every value                                                     1
//! Date.prototype.setTime          a Number                                                        1
//! Date.prototype[@@toPrimitive]   the hint "number" of a plain Date                               1
//! ```

use super::{DECLINE, boolean, is_int32, number, publish};
use crate::abi;
use crate::conv::as_number;
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED, int32_of};
use crate::interp::Cx;
use crate::kinds::{self, is_string};
use crate::string::{self, JsStr};
use crate::{bigint, numconv, object, symbol};

/// Number ( value ) as a function (§21.1.1.1): ToNumber of a value that runs no JS.
fn number_of(cx: &mut Cx, _: u64, v: u64, _: u64) -> u64 {
    if as_number(v).is_some() {
        return v;
    }
    number_of_other(cx, v)
}

/// [`number_of`] of a value that is no Number. Out of line: a Number needs no stack frame then.
#[inline(never)]
fn number_of_other(cx: &mut Cx, v: u64) -> u64 {
    match plain_double(cx, v) {
        Some(x) => number(x),
        None if kinds::is_bigint(v) => number(bigint::to_f64(v)),
        None if kinds::is_object(v) => {
            abi::date_value::of_plain_date(cx.rt(), v).unwrap_or(DECLINE)
        }
        None => DECLINE,
    }
}

/// ToNumber (§7.1.4) of a primitive value that is no Number, where it does not throw: undefined, null, a boolean and a
/// flat text (a rope is made flat by the builtin). `None` for any other value and for a hole. Not a GC point.
#[inline(always)]
pub(super) fn plain_double(cx: &Cx, v: u64) -> Option<f64> {
    match v {
        NULL | FALSE => Some(0.0),
        TRUE => Some(1.0),
        UNDEFINED => Some(f64::NAN),
        _ if string::is_flat(v) => Some(numconv::string_to_number_text(string::view(cx, v))),
        _ => None,
    }
}

/// True if [`plain_double`] converts `v`. Not a GC point.
#[inline(always)]
pub(super) fn is_plain(v: u64) -> bool {
    matches!(v, NULL | FALSE | TRUE | UNDEFINED) || string::is_flat(v)
}

/// SymbolDescriptiveString (§20.4.3.3.1) of a Symbol whose description is flat.
fn symbol_to_string(cx: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    if !kinds::is_symbol(s) {
        return DECLINE;
    }
    publish(cx);
    symbol::flat_descriptive_string(cx, s).unwrap_or(DECLINE)
}

/// Symbol.for ( key ) of a string. GC point.
fn symbol_for(cx: &mut Cx, _: u64, key: u64, _: u64) -> u64 {
    if !is_string(key) {
        return DECLINE;
    }
    publish(cx);
    symbol::symbol_for(cx, key)
}

fn symbol_key_for(_: &mut Cx, _: u64, s: u64, _: u64) -> u64 {
    if kinds::is_symbol(s) {
        symbol::key_for(s)
    } else {
        DECLINE
    }
}

#[inline(always)]
fn as_n(cx: &mut Cx, bits: u64, b: u64, signed: bool) -> u64 {
    if !is_int32(bits) || int32_of(bits) < 0 || !kinds::is_bigint(b) {
        return DECLINE;
    }
    publish(cx);
    bigint::short_as_n(cx.rt(), b, int32_of(bits) as u64, signed).unwrap_or(DECLINE)
}

fn as_int_n(cx: &mut Cx, _: u64, bits: u64, b: u64) -> u64 {
    as_n(cx, bits, b, true)
}

fn as_uint_n(cx: &mut Cx, _: u64, bits: u64, b: u64) -> u64 {
    as_n(cx, bits, b, false)
}

fn is_error(_: &mut Cx, _: u64, v: u64, _: u64) -> u64 {
    boolean(kinds::is_error(v))
}

/// Date.prototype.setTime ( time ) of a Number (§21.4.4.27).
fn set_time(cx: &mut Cx, d: u64, t: u64, _: u64) -> u64 {
    if object::slot_class(d) != Some(abi::ObjectClass::Date.id()) {
        return DECLINE;
    }
    let Some(x) = as_number(t) else {
        return DECLINE;
    };
    // TimeClip: the cast cuts the fraction, and gives `+0` for `-0`. (NaN is not below the limit.)
    let v = number(if x.abs() <= 8.64e15 {
        (x as i64) as f64
    } else {
        f64::NAN
    });
    object::slot_set(cx.rt(), d, 0, v);
    v
}

/// Date.prototype [ %Symbol.toPrimitive% ] ( "number" ) of a Date with nothing changed (`abi/date_value.rs`).
fn date_to_primitive(cx: &mut Cx, d: u64, hint: u64, _: u64) -> u64 {
    if !is_string(hint) || !string::is_flat(hint) {
        return DECLINE;
    }
    let is_number = matches!(string::view(cx, hint), JsStr::Latin1(b"number"));
    if !is_number || !kinds::is_object(d) {
        return DECLINE;
    }
    abi::date_value::of_plain_date(cx.rt(), d).unwrap_or(DECLINE)
}

/// Object ( value ) as a function (§20.1.1.1): ToObject, or a new object for undefined and null. GC point.
pub(super) fn object_of(cx: &mut Cx, _: u64, v: u64, _: u64) -> u64 {
    if kinds::is_object(v) {
        return v;
    }
    if v == UNDEFINED || v == NULL {
        return abi::Cx::new(cx).new_object().bits();
    }
    match crate::property::primitive_proto(cx.rt(), v) {
        Some(proto) => crate::wrapper::new_wrapper(cx.rt(), proto, v),
        None => DECLINE,
    }
}

/// The forms of this file, by name (`leaf::forms`).
pub mod forms {
    use super::super::Leaf;

    pub const NUMBER: Leaf = Leaf::pure(1, super::number_of);
    pub const SYMBOL_TO_STRING: Leaf = Leaf::pure(0, super::symbol_to_string);
    pub const SYMBOL_FOR: Leaf = Leaf::pure(1, super::symbol_for);
    pub const SYMBOL_KEY_FOR: Leaf = Leaf::pure(1, super::symbol_key_for);
    pub const BIGINT_AS_INT_N: Leaf = Leaf::pure(2, super::as_int_n);
    pub const BIGINT_AS_UINT_N: Leaf = Leaf::pure(2, super::as_uint_n);
    pub const ERROR_IS_ERROR: Leaf = Leaf::pure(1, super::is_error);
    pub const DATE_SET_TIME: Leaf = Leaf::pure(1, super::set_time);
    pub const DATE_TO_PRIMITIVE: Leaf = Leaf::pure(1, super::date_to_primitive);
}
