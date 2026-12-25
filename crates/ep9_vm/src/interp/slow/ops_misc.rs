//! Operators, conversions and other value-only entries.

use ep9_bytecode::Constant;

use crate::bigint;
use crate::conv::{self, BinOp, CompareOp, Numeric, Res};
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED};
use crate::interp::Cx;
use crate::key::{self, Probe};
use crate::kinds::{cell_kind, is_array, is_bigint, is_cell_bits, is_object, is_string, is_symbol};
use crate::runtime::{Runtime, val};
use crate::{exotic, object, property, props, string};

use super::{enter, info, ret};

// ---- operators -----------------------------------------------------------------------------

#[cold]
#[inline(never)]
pub(crate) fn binary(cx: &mut Cx, fp: *mut u64, pc: *const u8, op: BinOp, l: u64, r: u64) -> u64 {
    enter(cx, fp, pc);
    if is_bigint(l) && is_bigint(r) {
        // ToPrimitive and ToNumeric give a BigInt as it is.
        return ret(bigint::binary(cx, op, l, r));
    }
    ret(conv::binary(cx, op, l, r))
}

/// Unary operators and conversions on the accumulator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnOp {
    Inc,
    Dec,
    Negate,
    BitNot,
    ToNumber,
    ToNumeric,
    ToName,
    ToString,
    ToObject,
}

#[cold]
#[inline(never)]
pub(crate) fn unary(cx: &mut Cx, fp: *mut u64, pc: *const u8, op: UnOp, v: u64) -> u64 {
    enter(cx, fp, pc);
    let r = (|| -> Res<u64> {
        // The numeric operators: ToNumeric, then the Number or the BigInt operation.
        let numeric = |cx: &mut Cx, n: fn(f64) -> f64, b: bigint::UnaryOp| -> Res<u64> {
            match conv::to_numeric(cx, v)? {
                Numeric::Number(d) => Ok(conv::num(n(d))),
                Numeric::BigInt(x) => bigint::unary(cx, b, x),
            }
        };
        Ok(match op {
            UnOp::Inc => numeric(cx, |d| d + 1.0, bigint::UnaryOp::Inc)?,
            UnOp::Dec => numeric(cx, |d| d - 1.0, bigint::UnaryOp::Dec)?,
            UnOp::Negate => numeric(cx, |d| -d, bigint::UnaryOp::Negate)?,
            UnOp::BitNot => numeric(
                cx,
                |d| f64::from(!ep9_value::to_int32(d)),
                bigint::UnaryOp::BitNot,
            )?,
            UnOp::ToNumber => conv::num(conv::to_number(cx, v)?),
            // ToNumeric keeps a BigInt (`x++` is ToNumeric, then Inc).
            UnOp::ToNumeric => conv::to_numeric(cx, v)?.bits(),
            UnOp::ToName => conv::to_property_key(cx, v)?,
            UnOp::ToString => conv::to_string(cx, v)?,
            // A wrapper object for a primitive (§7.1.18); TypeError for undefined and null.
            UnOp::ToObject if v == UNDEFINED || v == NULL => {
                return Err(crate::site_text::not_coercible(cx, v));
            }
            UnOp::ToObject => conv::to_object(cx, v)?,
        })
    })();
    ret(r)
}

/// Comparison operators: `l OP r`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CmpOp {
    Eq,
    Lt,
    Gt,
    Le,
    Ge,
    InstanceOf,
    In,
}

#[cold]
#[inline(never)]
pub(crate) fn compare(cx: &mut Cx, fp: *mut u64, pc: *const u8, op: CmpOp, l: u64, r: u64) -> u64 {
    let known = if matches!(op, CmpOp::In) {
        stored_has(cx.rt(), r, l)
    } else if is_cell_bits(l) || is_cell_bits(r) {
        strings(op, l, r)
    } else {
        order_of_plain(op, l, r)
    };
    if let Some(b) = known {
        return conv::boolean(b);
    }
    enter(cx, fp, pc);
    let b = match op {
        CmpOp::Eq => conv::loose_equals(cx, l, r),
        CmpOp::Lt => conv::compare(cx, CompareOp::Lt, l, r),
        CmpOp::Gt => conv::compare(cx, CompareOp::Gt, l, r),
        CmpOp::Le => conv::compare(cx, CompareOp::Le, l, r),
        CmpOp::Ge => conv::compare(cx, CompareOp::Ge, l, r),
        CmpOp::InstanceOf => property::instance_of(cx, l, r),
        // `#x in o` (a private name, symbol.rs) goes to the private path (C7).
        CmpOp::In if crate::symbol::is_private_key(l) => super::private::keyed_has(cx, r, l),
        CmpOp::In => property::has(cx, r, l),
    };
    ret(b.map(conv::boolean))
}

/// `k in o` (§13.10.1) from the property storage, as `property::stored_get` reads a value, or for the index of
/// an element of a dense Array. `None` if the storage does not tell, and for a key that is neither an atom nor a
/// symbol (or is a private name). Not a GC point.
#[inline(always)]
fn stored_has(rt: &Runtime, o: u64, k: u64) -> Option<bool> {
    if !is_object(o) {
        return None;
    }
    // (a negative index is above each length)
    let there = |i: u32| (is_array(o) && object::array_get(o, i).is_some()).then_some(true);
    if let Some(i) = val(k).as_int32() {
        return there(i as u32);
    }
    if !(is_string(k) && string::is_atom(k) || is_symbol(k) && !crate::symbol::is_private_key(k)) {
        return None;
    }
    // ("1" in the Array itself; the storage of the names has no index)
    if is_array(o)
        && let Some(i) = key::array_index_of(k)
    {
        return there(i);
    }
    let mut at = o;
    loop {
        let kind = cell_kind(at);
        if exotic::is_hooked(kind) {
            return None;
        }
        match props::own_value_or_proto(rt, at, k, Probe::Bits) {
            Ok(_) => return Some(true),
            Err(_) if property::may_be_exotic(rt, kind, at, k) => return None,
            Err(NULL) => return Some(false),
            Err(p) => at = p,
        }
    }
}

/// `l OP r` for two BigInts and a relational operator, and for two strings: `==` (IsLooselyEqual step 1,
/// §7.2.14) of any two, and the relational operators of two flat ones by their code-unit order (IsLessThan steps 1-3,
/// §7.2.13: ToPrimitive of a string is the string itself). So no user code runs, and nothing
/// throws or allocates. `None` for the other operators, for `<` and the like with a rope, and
/// for operands that are not both strings: the general path takes them.
#[inline(always)]
fn strings(op: CmpOp, l: u64, r: u64) -> Option<bool> {
    let order = match op {
        CmpOp::Eq => return (is_string(l) && is_string(r)).then(|| string::equals(l, r)),
        // Two BigInts (step 3 of IsLessThan: BigInt::lessThan).
        CmpOp::Lt | CmpOp::Gt | CmpOp::Le | CmpOp::Ge if is_bigint(l) && is_bigint(r) => {
            bigint::compare(l, r)
        }
        CmpOp::Lt | CmpOp::Gt | CmpOp::Le | CmpOp::Ge => string::compare_flat(l, r)?,
        CmpOp::InstanceOf | CmpOp::In => return None,
    };
    Some(match op {
        CmpOp::Lt => order.is_lt(),
        CmpOp::Gt => order.is_gt(),
        CmpOp::Le => order.is_le(),
        _ => order.is_ge(),
    })
}

/// `l OP r` for a relational operator and two values that are a number, a boolean, `null` or
/// `undefined`, as in `count > 0` for a count that is not there: ToNumber of each (§7.1.4) is a
/// constant, so no user code runs and nothing throws or allocates. `None` for the other operators and
/// operands: the general path takes them.
#[inline(always)]
fn order_of_plain(op: CmpOp, l: u64, r: u64) -> Option<bool> {
    let number = |v: u64| match v {
        UNDEFINED => Some(f64::NAN),
        NULL | FALSE => Some(0.0),
        TRUE => Some(1.0),
        v => val(v).as_number(),
    };
    if matches!(op, CmpOp::Eq | CmpOp::InstanceOf | CmpOp::In) {
        return None;
    }
    let (l, r) = (number(l)?, number(r)?);
    // An unordered pair (NaN) is false for each of the four.
    Some(match op {
        CmpOp::Lt => l < r,
        CmpOp::Gt => l > r,
        CmpOp::Le => l <= r,
        _ => l >= r,
    })
}

// ---- misc ----------------------------------------------------------------------------------

/// `SwitchOnSmi(table, base)` with an int32 accumulator: the jump target, or the next
/// instruction if the value is outside the table.
#[cold]
#[inline(never)]
pub(crate) fn switch_target(
    fp: *mut u64,
    pc: *const u8,
    next: *const u8,
    k: u32,
    base: i32,
    v: i32,
) -> *const u8 {
    let fi = info(fp);
    let Constant::JumpTable(t) = fi.constant_entry(k) else {
        return next;
    };
    let i = i64::from(v) - i64::from(base);
    if i < 0 || i >= t.len() as i64 {
        return next;
    }
    pc.wrapping_add(t[i as usize] as usize)
}

/// `TypeOf`: the type string of `v`.
#[cold]
#[inline(never)]
pub(crate) fn type_of(cx: &Cx, v: u64) -> u64 {
    cx.rt().atom(conv::type_of(v))
}

/// ToBoolean for values that the fast path does not handle.
#[cold]
#[inline(never)]
pub(crate) fn to_boolean(v: u64) -> bool {
    conv::to_boolean(crate::interp::ops::to_bool_stats::slow(v))
}

/// `TestEqualStrict` for values that the fast path does not handle.
#[cold]
#[inline(never)]
pub(crate) fn strict_equals(l: u64, r: u64) -> bool {
    conv::strict_equals(l, r)
}
