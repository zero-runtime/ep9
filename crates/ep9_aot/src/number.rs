//! The operators: the kinds of the result, and the hint that T0 writes.
//!
//! | # | Rule |
//! |---|---|
//! | N1 | Two int32 operands give the hint `int32`; with a result that may leave int32 also `int32-overflow`. Any other number gives `number` |
//! | N2 | A sum of whole numbers is small, but: with a [`FULL`] or [`WIDE`] operand it is [`WIDE`], and a value that the loop changes plus one that is no constant is marked [`GROWS`] |
//! | N3 | The back edge of a loop makes [`WIDE`] of [`GROWS`] (`walk.rs`): `sum += x` leaves int32 after enough passes, `i++` and `i * n` do not. `h = (h * 31 + x) \| 0` stays in int32, but its parts leave it: a bit operation on a number with [`GROWS`] and [`HOT`] gives [`FULL`] |
//! | N4 | A bit operation gives int32, so it ends a chain that grows. It is small again after a mask, a shift or a remainder by a small constant |
//! | N5 | `+` with a string on one side is a string, whatever the other side is |
//! | N6 | With an operand that may be anything there is no hint. The result of every operator but `+` is a number all the same, or a BigInt if one operand is one |
//! | N7 | But an operand that is not known is an int32 for a bit operation, for `x++` and beside an int32 in a compare: programs use them on numbers of that kind. The record gets the low confidence of [`NAMED`] |

use ep9_bytecode::Opcode;
use ep9_facts::{BinaryHint, CompareHint};

use crate::value::{
    ANY, BIGINT, BOOLEAN, CONSTANT, CUT, FRACTION, FULL, GROWS, HOT, INT, INT32, KINDS, LOOP,
    NAMED, NEG, NULLISH, NUMBER, STRING, SUM, VARIES, Val, WIDE,
};

/// A constant at or above this is not small (`2^28 = 268_435_456`, so sums of several small numbers stay in int32).
const SMALL: u32 = 1 << 28;

/// An operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operator {
    Add,
    Sub,
    Product,
    Quotient,
    Remainder,
    Power,
    Or,
    Xor,
    And,
    Left,
    Right,
    RightUnsigned,
}

impl Operator {
    /// The operator of a binary instruction, and true for the form with an immediate. `+` is no part of
    /// it alone: [`binary`] gets it as `plus`.
    pub fn of(op: Opcode) -> Option<(Operator, bool)> {
        use Opcode as O;
        Some(match op {
            O::Add => (Operator::Add, false),
            O::Sub => (Operator::Sub, false),
            O::AddSmi => (Operator::Add, true),
            O::SubSmi => (Operator::Sub, true),
            O::Mul => (Operator::Product, false),
            O::MulSmi => (Operator::Product, true),
            O::Div => (Operator::Quotient, false),
            O::DivSmi => (Operator::Quotient, true),
            O::Mod => (Operator::Remainder, false),
            O::ModSmi => (Operator::Remainder, true),
            O::Exp => (Operator::Power, false),
            O::ExpSmi => (Operator::Power, true),
            O::BitwiseOr => (Operator::Or, false),
            O::BitwiseOrSmi => (Operator::Or, true),
            O::BitwiseXor => (Operator::Xor, false),
            O::BitwiseXorSmi => (Operator::Xor, true),
            O::BitwiseAnd => (Operator::And, false),
            O::BitwiseAndSmi => (Operator::And, true),
            O::ShiftLeft => (Operator::Left, false),
            O::ShiftLeftSmi => (Operator::Left, true),
            O::ShiftRight => (Operator::Right, false),
            O::ShiftRightSmi => (Operator::Right, true),
            O::ShiftRightLogical => (Operator::RightUnsigned, false),
            O::ShiftRightLogicalSmi => (Operator::RightUnsigned, true),
            _ => return None,
        })
    }
}

impl Operator {
    /// The result is an int32 for all operands.
    fn cuts(self) -> bool {
        matches!(
            self,
            Operator::Or | Operator::Xor | Operator::And | Operator::RightUnsigned
        )
    }
}

/// The kinds of an int32 constant.
pub(crate) fn constant(v: i32) -> Val {
    match u32::try_from(v) {
        Ok(k) if k < SMALL => Val::constant(INT, k),
        Ok(_) => Val::of(FULL),
        Err(_) if v.unsigned_abs() < SMALL => Val::of(INT | NEG),
        Err(_) => Val::of(FULL | NEG),
    }
}

/// The kinds of a Number constant.
pub(crate) fn number(v: f64) -> Val {
    if v.fract() != 0.0 || !v.is_finite() || (v == 0.0 && v.is_sign_negative()) {
        let neg = if v.is_sign_negative() || v.is_nan() {
            NEG
        } else {
            0
        };
        return Val::of(FRACTION | neg);
    }
    match v as i64 {
        i if i64::from(i as i32) == i => constant(i as i32),
        i if i < 0 => Val::of(WIDE | NEG),
        _ => Val::of(WIDE),
    }
}

/// The kinds of `v` as an operand, if each of them is in `kinds`.
fn only(v: Val, kinds: u32) -> bool {
    v.objs().is_empty() && v.has(KINDS) && v.bits & (KINDS | ANY) & !kinds == 0
}

/// `l op r`: the result and the hint. `k` is the value of the right operand, if it is a constant.
pub(crate) fn binary(
    op: Operator,
    plus: bool,
    l: Val,
    r: Val,
    k: Option<i32>,
) -> (Val, Option<BinaryHint>) {
    binary_with(op, plus, l, r, k, false)
}

/// Like [`binary`], with `exact_half` true when `op == Operator::Quotient`, `k == Some(2)`, and `l` is a
/// provably even small integer (e.g. `x * (x + 1)`).
pub(crate) fn binary_with(
    op: Operator,
    plus: bool,
    l: Val,
    r: Val,
    k: Option<i32>,
    exact_half: bool,
) -> (Val, Option<BinaryHint>) {
    if l.is_none() || r.is_none() {
        return (Val::NONE, None);
    }
    let (l, r) = (l.used(), r.used());
    let marks = (l.bits | r.bits) & NAMED;
    if only(l, NUMBER) && only(r, NUMBER) {
        let bits = result(op, l.bits, r.bits, k, exact_half);
        let ints = (l.bits | r.bits) & NUMBER & !INT32 == 0;
        let hint = match (ints, bits & (WIDE | FRACTION) != 0) {
            (true, false) => BinaryHint::INT32,
            (true, true) => BinaryHint::INT32 | BinaryHint::INT32_OVERFLOW,
            (false, _) => BinaryHint::INT32 | BinaryHint::NUMBER,
        };
        let mut v = Val::of(bits | marks);
        if matches!(op, Operator::Add | Operator::Sub | Operator::Product) {
            // Rule V6: the value of a cell and another number.
            let cell = |v: Val| if v.from & CONSTANT == 0 { v.from } else { 0 };
            v.from = if cell(l) != 0 { cell(l) } else { cell(r) };
            if k.is_none() && l.has(VARIES) && r.has(VARIES) {
                v.bits |= SUM;
            }
        } else if op.cuts() && l.has(SUM) && r.from & CONSTANT != 0 {
            v.from = l.from;
            v.bits |= SUM | CUT;
        }
        return (v, Some(hint));
    }
    if plus && (l.has(STRING) || r.has(STRING)) {
        // Rule N5. An `Any` side with a string is a guess.
        let string = only(l, STRING) || only(r, STRING);
        let mut hint = BinaryHint::INT32 | BinaryHint::STRING;
        if (l.bits | r.bits) & NUMBER != 0 {
            hint |= BinaryHint::NUMBER;
        }
        let v = if string {
            Val::of(STRING | marks & NAMED)
        } else {
            Val::of(STRING | ANY)
        };
        return (v, string.then_some(hint));
    }
    if only(l, BIGINT) && only(r, BIGINT) {
        return (
            Val::of(BIGINT | marks),
            Some(BinaryHint::INT32 | BinaryHint::BIGINT),
        );
    }
    let oddball = NUMBER | BOOLEAN | NULLISH;
    if only(l, oddball) && only(r, oddball) {
        let number = |v: Val| if v.has(NUMBER) { v.bits } else { INT };
        let bits = result(op, number(l), number(r), k, false);
        return (
            Val::of(bits | marks),
            Some(BinaryHint::INT32 | BinaryHint::ODDBALL),
        );
    }
    // Rule N6.
    if plus {
        return (Val::of(ANY), None);
    }
    if l.has(BIGINT) || r.has(BIGINT) {
        return (Val::of(BIGINT), None);
    }
    // An operand that no line of the program gives counts as any number.
    let number = |v: Val| {
        if v.has(NUMBER) && !v.has(ANY) {
            v.bits
        } else {
            FRACTION | NEG
        }
    };
    let bits = result(op, number(l), number(r), k, false);
    // Rule N7.
    let open = |v: Val| only(v, INT32) || unknown(v);
    let guess = !matches!(
        op,
        Operator::Add | Operator::Sub | Operator::Product | Operator::Quotient
    ) && op != Operator::Power
        && op != Operator::Remainder
        && open(l)
        && open(r);
    let v = Val::of(bits | VARIES);
    if guess {
        return (v.with(NAMED), Some(BinaryHint::INT32));
    }
    (v, None)
}

/// No line of the program tells what the value is.
fn unknown(v: Val) -> bool {
    v.has(ANY) && v.objs().is_empty() && v.bits & KINDS & !(INT32 | NULLISH) == 0
}

/// The number bits of the result of an operator on numbers (rules N2 and N4).
fn result(op: Operator, l: u32, r: u32, k: Option<i32>, exact_half: bool) -> u32 {
    let all = l | r;
    let fraction = all & FRACTION != 0;
    let past = |bits: u32| bits & (FULL | WIDE) != 0 || bits & HOT != 0 && bits & GROWS != 0;
    let wide = past(all);
    let small = |k: i32| k.unsigned_abs() < SMALL;
    let kind = match op {
        Operator::Add | Operator::Sub | Operator::Product => {
            // `0 * -1` is -0, which is no int32.
            if fraction || op == Operator::Product && k.is_some_and(|k| k < 0) {
                FRACTION
            } else if all & (FULL | WIDE) != 0 {
                WIDE
            } else {
                INT
            }
        }
        Operator::Quotient => {
            if exact_half && k == Some(2) && l & (FULL | WIDE | FRACTION) == 0 {
                INT
            } else {
                FRACTION
            }
        }
        Operator::Power => {
            if fraction {
                FRACTION
            } else {
                INT
            }
        }
        Operator::Remainder => {
            // A negative dividend can yield `-0` (`(-2k) % 2 === -0`), and `% 0` yields `NaN`.
            if fraction || l & NEG != 0 || k == Some(0) {
                FRACTION
            } else if k.map_or(!past(r), small) {
                INT
            } else {
                FULL
            }
        }
        Operator::Or | Operator::Xor => {
            if wide {
                FULL
            } else {
                INT
            }
        }
        Operator::And => {
            if k.map_or(!past(l) || !past(r), |k| k >= 0 && small(k)) {
                INT
            } else {
                FULL
            }
        }
        Operator::Left => match k {
            Some(0..=8) if !wide && !fraction => INT,
            _ => FULL,
        },
        Operator::Right => match k {
            Some(8..=31) => INT,
            _ if wide => FULL,
            _ => INT,
        },
        Operator::RightUnsigned => match k {
            Some(8..=31) => INT,
            Some(1..=7) => {
                if wide {
                    FULL
                } else {
                    INT
                }
            }
            _ if wide => WIDE,
            _ => INT,
        },
    };
    let neg = match op {
        Operator::Add | Operator::Quotient => all & NEG,
        Operator::Sub => NEG,
        Operator::Product => {
            if all & NEG != 0 || k.is_some_and(|k| k < 0) {
                NEG
            } else {
                0
            }
        }
        Operator::Remainder => l & NEG,
        Operator::Power => {
            if l & NEG != 0 || fraction {
                NEG
            } else {
                0
            }
        }
        Operator::Or | Operator::Xor => {
            if wide || fraction || all & NEG != 0 {
                NEG
            } else {
                0
            }
        }
        Operator::And => {
            if k.is_some_and(|k| k >= 0)
                || (!past(l) && l & (FRACTION | NEG) == 0)
                || (!past(r) && r & (FRACTION | NEG) == 0)
            {
                0
            } else {
                NEG
            }
        }
        Operator::Left => {
            if k == Some(0) && !wide && !fraction && l & NEG == 0 {
                0
            } else {
                NEG
            }
        }
        Operator::Right => {
            if l & (NEG | WIDE | FRACTION) != 0 {
                NEG
            } else {
                0
            }
        }
        Operator::RightUnsigned => 0,
    };
    let mut bits = kind | neg | all & VARIES;
    if matches!(op, Operator::Add | Operator::Sub | Operator::Product) {
        bits |= all & (LOOP | GROWS | SUM | HOT);
        let changes = l & LOOP != 0 && r & VARIES != 0 || r & LOOP != 0 && l & VARIES != 0;
        let times = op == Operator::Product && all & LOOP != 0 && k != Some(1);
        if changes || times {
            bits |= GROWS;
        }
    }
    bits
}

/// `v + 1`, `v - 1`, `-v`, `~v` and the conversions to a number.
pub(crate) fn unary(op: Opcode, v: Val) -> (Val, Option<BinaryHint>) {
    if v.is_none() {
        return (Val::NONE, None);
    }
    if op == Opcode::BitwiseNot {
        return binary(Operator::Xor, false, v, constant(-1), None);
    }
    let mut v = v.used();
    if v.from & CONSTANT != 0 {
        v.from = 0;
    }
    let marks = v.bits & NAMED;
    if only(v, NUMBER) {
        let hint = if v.bits & NUMBER & !INT32 == 0 {
            BinaryHint::INT32
        } else {
            BinaryHint::INT32 | BinaryHint::NUMBER
        };
        if op == Opcode::Negate {
            v = v.with(NEG);
        }
        return (v, Some(hint));
    }
    if only(v, BIGINT) {
        return (v, Some(BinaryHint::INT32 | BinaryHint::BIGINT));
    }
    if only(v, STRING) {
        return (
            Val::of(FRACTION | INT | NEG | VARIES | marks),
            Some(BinaryHint::INT32 | BinaryHint::STRING),
        );
    }
    if only(v, NUMBER | BOOLEAN | NULLISH) {
        let neg = if op == Opcode::Negate {
            NEG
        } else {
            v.bits & NEG
        };
        return (
            Val::of(v.bits & NUMBER | INT | neg | VARIES | marks),
            Some(BinaryHint::INT32 | BinaryHint::ODDBALL),
        );
    }
    if v.has(BIGINT) {
        return (Val::of(BIGINT), None);
    }
    let out = Val::of(v.bits & NUMBER | FRACTION | NEG | VARIES);
    if unknown(v) && matches!(op, Opcode::Inc | Opcode::Dec) {
        return (out.with(NAMED), Some(BinaryHint::INT32));
    }
    (out, None)
}

/// The hint of a compare.
pub(crate) fn compare(l: Val, r: Val) -> Option<CompareHint> {
    let (l, r) = (l.used(), r.used());
    let int = CompareHint::INT32;
    let both = |kinds: u32| only(l, kinds) && only(r, kinds);
    if both(INT32) {
        return Some(int);
    }
    if both(NUMBER) {
        return Some(int | CompareHint::NUMBER);
    }
    if both(STRING) {
        return Some(int | CompareHint::ATOM | CompareHint::STRING);
    }
    if both(BOOLEAN) {
        return Some(int | CompareHint::BOOLEAN);
    }
    if both(BIGINT) {
        return Some(int | CompareHint::BIGINT);
    }
    if l.only_objs() && r.only_objs() {
        return Some(int | CompareHint::RECEIVER);
    }
    // Rule N7.
    let guess = only(l, INT32) && unknown(r) || only(r, INT32) && unknown(l);
    guess.then_some(int)
}

/// The value at the back edge of a loop, as the head of the loop sees it (rules N3 and V4).
pub(crate) fn at_head(v: Val) -> Val {
    let counts = v.has(LOOP) && !v.has(GROWS);
    let grown = if v.has(GROWS) && v.has(NUMBER) {
        v.with(WIDE)
    } else {
        v
    };
    let v = grown.without(LOOP | GROWS | SUM | CUT);
    if v.has(NUMBER) && !counts {
        v.with(HOT)
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OVERFLOW: BinaryHint = BinaryHint::INT32_OVERFLOW;

    fn bin(op: Operator, l: u32, r: u32, k: Option<i32>) -> (u32, Option<BinaryHint>) {
        let (v, h) = binary(op, false, Val::of(l), Val::of(r), k);
        (v.bits, h)
    }

    #[test]
    fn a_counter_stays_small_and_a_sum_over_a_loop_does_not() {
        let i = INT | LOOP | VARIES;
        // i + 1
        let (next, hint) = bin(Operator::Add, i, INT, Some(1));
        assert_eq!(hint, Some(BinaryHint::INT32));
        assert!(!at_head(Val::of(next)).has(WIDE));
        // sum + i
        let (next, _) = bin(Operator::Add, i, INT | VARIES, None);
        assert!(at_head(Val::of(next)).has(WIDE));
        // h * 31
        let (next, _) = bin(Operator::Product, i, INT, Some(31));
        assert!(at_head(Val::of(next)).has(WIDE));
        // i * n is an index, small in this pass.
        let (at, hint) = bin(Operator::Product, i, INT | VARIES, None);
        assert_eq!((at & NUMBER, hint), (INT, Some(BinaryHint::INT32)));
    }

    #[test]
    fn a_product_with_a_negative_constant_may_be_minus_zero() {
        let (v, hint) = bin(Operator::Product, INT | VARIES, INT, Some(-1));
        assert_eq!(v & NUMBER, FRACTION);
        assert_eq!(hint, Some(BinaryHint::INT32 | BinaryHint::INT32_OVERFLOW));
    }

    #[test]
    fn a_remainder_of_a_negative_number_may_be_minus_zero() {
        let (v, hint) = bin(Operator::Remainder, INT | NEG | VARIES, INT, Some(2));
        assert_eq!(v & NUMBER, FRACTION);
        assert_eq!(hint, Some(BinaryHint::INT32 | OVERFLOW));
        // Non-negative dividend stays int32.
        let (v, hint) = bin(Operator::Remainder, INT | VARIES, INT, Some(2));
        assert_eq!((v & NUMBER, hint), (INT, Some(BinaryHint::INT32)));
    }

    #[test]
    fn a_hash_leaves_int32_in_its_parts_and_a_counter_does_not() {
        let i = INT | LOOP | VARIES;
        // The first pass knows only that the loop writes h: (h * 31 + x) | 0.
        let (h, _) = bin(Operator::Product, i, INT, Some(31));
        let (h, _) = bin(Operator::Add, h, INT | VARIES, None);
        let (h, _) = bin(Operator::Or, h, INT, Some(0));
        let head = at_head(Val::of(h)).with(LOOP);
        assert!(head.has(HOT) && !head.has(FULL | WIDE));
        // The next one: the parts are past int32.
        let (h, _) = bin(Operator::Product, head.bits, INT, Some(31));
        assert_eq!(bin(Operator::Or, h, INT, Some(0)).0 & NUMBER, FULL);
        // i++: (i * n) | 0 is small.
        let next = bin(Operator::Add, i, INT, Some(1)).0;
        assert!(!at_head(Val::of(next)).has(HOT));
    }

    #[test]
    fn a_bit_operation_ends_a_chain_that_grows() {
        let h = WIDE | VARIES;
        let (h, hint) = bin(Operator::Or, h, INT, Some(0));
        assert_eq!(h & (NUMBER | VARIES), FULL | VARIES);
        assert_eq!(hint, Some(BinaryHint::INT32 | BinaryHint::NUMBER));
        // (h * 31): two int32 operands with a result that may be past int32.
        let (_, hint) = bin(Operator::Product, h, INT, Some(31));
        assert_eq!(hint, Some(BinaryHint::INT32 | OVERFLOW));
        assert_eq!(bin(Operator::And, h, INT, Some(255)).0, INT | VARIES);
        assert_eq!(
            bin(Operator::Right, h, INT, Some(8)).0 & (NUMBER | VARIES),
            INT | VARIES
        );
        assert_eq!(bin(Operator::And, h, FULL, Some(i32::MAX)).0, FULL | VARIES);
    }

    #[test]
    fn a_quotient_of_ints_has_the_overflow_bit() {
        let (v, hint) = bin(Operator::Quotient, INT, INT, Some(2));
        assert_eq!((v, hint), (FRACTION, Some(BinaryHint::INT32 | OVERFLOW)));
        let (v, hint) = binary_with(
            Operator::Quotient,
            false,
            Val::of(INT),
            Val::of(INT),
            Some(2),
            true,
        );
        assert_eq!((v.bits, hint), (INT, Some(BinaryHint::INT32)));
    }

    #[test]
    fn plus_with_a_string_is_a_string_and_an_unknown_side_gives_no_hint() {
        let plus = |l, r| binary(Operator::Add, true, Val::of(l), Val::of(r), None);
        assert_eq!(plus(STRING, INT).0.bits, STRING);
        assert!(plus(STRING, ANY).1.is_some());
        assert_eq!(plus(ANY, INT).1, None);
        assert_eq!(plus(0, INT), (Val::NONE, None));
        // Every other operator gives a number.
        assert!(bin(Operator::Product, ANY, INT, None).0 & NUMBER != 0);
    }

    #[test]
    fn a_number_constant_has_its_range() {
        assert_eq!(number(5.0).index(), Some(5));
        assert_eq!(number(0.5), Val::of(FRACTION));
        assert_eq!(number(-0.0), Val::of(FRACTION | NEG));
        assert_eq!(number(3e9), Val::of(WIDE));
        assert_eq!(number(f64::NAN), Val::of(FRACTION | NEG));
        assert_eq!(number(1103515245.0), Val::of(FULL));
        assert_eq!(number(100_000_000.0).index(), Some(100_000_000));
    }

    #[test]
    fn compares() {
        let c = |l, r| compare(Val::of(l), Val::of(r));
        assert_eq!(c(INT, INT | UNDEFINED_), Some(CompareHint::INT32));
        assert_eq!(c(INT, WIDE), Some(CompareHint::INT32 | CompareHint::NUMBER));
        assert_eq!(c(INT, STRING), None);
        assert_eq!(c(ANY, STRING), None);
        assert_eq!(c(ANY, ANY), None);
        // Rule N7.
        assert_eq!(c(ANY, INT), Some(CompareHint::INT32));
    }
    use crate::value::UNDEFINED as UNDEFINED_;
}
