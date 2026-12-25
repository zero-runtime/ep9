//! The BigInt operators on short operands (BIGINT-SMALL): the digits of the result in registers or in a buffer
//! on the stack, then its cell. The general operators (`ep9_bigint`) keep their operands and results in
//! vectors.
//!
//! ```text
//!  both fit an i128      +  -  *  /  %  **  &  |  ^  <<  >>      with i128 operations
//!  up to MOST digits     +  -  *  &  |  ^  <<  >>                digit by digit
//!  anything else, and each case that throws                      None: the general operator
//! ```
//!
//! Each form gives the result of the general operator (the tests compare them). Two operands and a result of
//! these sizes are below one interrupt budget unit each, and no result is near the size limit.

use core::cmp::Ordering;

use ep9_bigint::{POLL_WORDS, View};

use super::{BinOp, UnaryOp, alloc_literal, alloc_short, view};
use crate::runtime::Runtime;
use crate::string;

/// The most digits of an operand.
const MOST: usize = 31;
/// The most digits of a result, and the size of its buffer.
const ROOM: usize = 2 * MOST + 1;
const _: () = assert!(ROOM < POLL_WORDS as usize);

type Buffer = [u64; ROOM];

/// The value of `v` if its size is below 2^127.
#[inline(always)]
fn narrow(v: View<'_>) -> Option<i128> {
    let m = match *v.digits {
        [] => 0,
        [a] => i128::from(a),
        [a, b] if b >> 63 == 0 => (i128::from(b) << 64) | i128::from(a),
        _ => return None,
    };
    Some(if v.neg { -m } else { m })
}

/// The BigInt of `n`. GC point.
#[inline]
pub(super) fn from_i128(rt: &Runtime, n: i128) -> u64 {
    magnitude(rt, n < 0, n.unsigned_abs())
}

/// The BigInt of the size `m` and the sign `neg` (no `-0`). GC point.
#[inline]
fn magnitude(rt: &Runtime, neg: bool, m: u128) -> u64 {
    let (low, high) = (m as u64, (m >> 64) as u64);
    let n = if high != 0 { 2 } else { u32::from(low != 0) };
    alloc_short(rt, neg, n, low, high)
}

/// `a OP b` if the result is an i128 and the operator does not throw.
#[inline(always)]
fn on_i128(op: BinOp, a: i128, b: i128) -> Option<i128> {
    let small = (i64::try_from(a), i64::try_from(b));
    match op {
        BinOp::Add => a.checked_add(b),
        BinOp::Sub => a.checked_sub(b),
        BinOp::Mul => match small {
            (Ok(a), Ok(b)) => Some(i128::from(a) * i128::from(b)),
            _ => a.checked_mul(b),
        },
        BinOp::Div => match small {
            (Ok(a), Ok(b)) if b != 0 && b != -1 => Some(i128::from(a / b)),
            _ => a.checked_div(b),
        },
        BinOp::Mod => match small {
            (Ok(a), Ok(b)) if b != 0 && b != -1 => Some(i128::from(a % b)),
            _ => a.checked_rem(b),
        },
        BinOp::Exp => a.checked_pow(u32::try_from(b).ok()?),
        BinOp::BitOr => Some(a | b),
        BinOp::BitXor => Some(a ^ b),
        BinOp::BitAnd => Some(a & b),
        BinOp::Shl => shifted(a, b),
        BinOp::Sar => shifted(a, -b),
        BinOp::Shr => None,
    }
}

/// `a << by`, or `a >> -by` rounded down; `None` if it does not fit.
#[inline(always)]
fn shifted(a: i128, by: i128) -> Option<i128> {
    if by <= 0 {
        return Some(a >> (-by).min(127));
    }
    // (one bit more for the sign)
    (by < 127 && a.unsigned_abs().leading_zeros() > by as u32 + 1).then(|| a << by)
}

/// `x OP y`, or `None` for the general operator. GC point: the two views are dead when it allocates.
#[inline]
pub(super) fn binary(rt: &Runtime, op: BinOp, x: View<'_>, y: View<'_>) -> Option<u64> {
    if let (Some(a), Some(b)) = (narrow(x), narrow(y))
        && let Some(n) = on_i128(op, a, b)
    {
        return Some(from_i128(rt, n));
    }
    wide(rt, op, x, y)
}

/// [`binary`] digit by digit.
#[inline(never)]
fn wide(rt: &Runtime, op: BinOp, x: View<'_>, y: View<'_>) -> Option<u64> {
    if x.digits.len() > MOST || y.digits.len() > MOST {
        return None;
    }
    let mut out = [0; ROOM];
    let neg = match op {
        BinOp::Add => sum(&mut out, x, y, y.neg),
        BinOp::Sub => sum(&mut out, x, y, !y.neg),
        BinOp::Mul if x.digits.len() * y.digits.len() <= 64 => product(&mut out, x, y),
        BinOp::BitOr => bitwise(&mut out, x, y, |a, b| a | b),
        BinOp::BitXor => bitwise(&mut out, x, y, |a, b| a ^ b),
        BinOp::BitAnd => bitwise(&mut out, x, y, |a, b| a & b),
        BinOp::Shl | BinOp::Sar => {
            let by = match *y.digits {
                [] => 0,
                [n] => usize::try_from(n).ok()?,
                _ => return None,
            };
            if (op == BinOp::Shl) != y.neg {
                left(&mut out, x, by)?
            } else {
                right(&mut out, x, by)
            }
        }
        _ => return None,
    };
    Some(finish(rt, neg, &out))
}

/// The BigInt of the digits `out` with no zero at the top. GC point.
fn finish(rt: &Runtime, neg: bool, out: &Buffer) -> u64 {
    let n = out.iter().rposition(|&d| d != 0).map_or(0, |i| i + 1);
    alloc_literal(rt, neg && n > 0, &out[..n])
}

/// The order of two sizes.
fn order(a: &[u64], b: &[u64]) -> Ordering {
    let top = a.len().cmp(&b.len());
    top.then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

/// The size of `x` plus the one of `y` with the sign `y_neg`: into `out`, and the sign.
fn sum(out: &mut Buffer, x: View<'_>, y: View<'_>, y_neg: bool) -> bool {
    let (mut big, mut low, mut neg) = (x.digits, y.digits, x.neg);
    if order(big, low).is_lt() {
        (big, low, neg) = (low, big, y_neg);
    }
    let same = x.neg == y_neg;
    let mut carry = false;
    for (i, &a) in big.iter().enumerate() {
        let b = low.get(i).copied().unwrap_or(0);
        // At most one of the two steps carries.
        let (d, c) = if same {
            a.overflowing_add(b)
        } else {
            a.overflowing_sub(b)
        };
        let k = u64::from(carry);
        let (d, e) = if same {
            d.overflowing_add(k)
        } else {
            d.overflowing_sub(k)
        };
        out[i] = d;
        carry = c | e;
    }
    // (a difference of the bigger size and the other one has no borrow left)
    out[big.len()] = u64::from(carry);
    neg
}

/// The size of `x` times `y`, digit by digit.
fn product(out: &mut Buffer, x: View<'_>, y: View<'_>) -> bool {
    for (i, &a) in x.digits.iter().enumerate() {
        let mut carry = 0u64;
        for (j, &b) in y.digits.iter().enumerate() {
            let t = u128::from(a) * u128::from(b) + u128::from(out[i + j]) + u128::from(carry);
            out[i + j] = t as u64;
            carry = (t >> 64) as u64;
        }
        out[i + y.digits.len()] = carry;
    }
    x.neg != y.neg
}

/// The digits of a value in two's complement, the lowest first; past the top the sign.
struct Twos<'a> {
    of: View<'a>,
    at: usize,
    carry: bool,
}

impl<'a> Twos<'a> {
    fn new(of: View<'a>) -> Twos<'a> {
        Twos {
            at: 0,
            carry: of.neg,
            of,
        }
    }

    fn digit(&mut self) -> u64 {
        let d = self.of.digits.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        if !self.of.neg {
            return d;
        }
        let (d, carry) = (!d).overflowing_add(u64::from(self.carry));
        self.carry = carry;
        d
    }
}

/// `f` of the digits of `x` and `y` in two's complement.
#[inline(always)]
fn bitwise(out: &mut Buffer, x: View<'_>, y: View<'_>, f: impl Fn(u64, u64) -> u64) -> bool {
    let sign = |neg: bool| if neg { u64::MAX } else { 0 };
    let neg = f(sign(x.neg), sign(y.neg)) != 0;
    let n = x.digits.len().max(y.digits.len()) + 1;
    let (mut a, mut b) = (Twos::new(x), Twos::new(y));
    let mut carry = neg;
    for d in &mut out[..n] {
        *d = f(a.digit(), b.digit());
        if neg {
            // Back to the size: the complement plus 1.
            (*d, carry) = (!*d).overflowing_add(u64::from(carry));
        }
    }
    neg
}

/// `x << by`; `None` with no room.
fn left(out: &mut Buffer, x: View<'_>, by: usize) -> Option<bool> {
    let (words, bits) = (by / 64, by % 64);
    if words + x.digits.len() + 1 > ROOM {
        return None;
    }
    for (i, &d) in x.digits.iter().enumerate() {
        out[words + i] |= d << bits;
        // (two shifts: 64 is no shift count)
        out[words + i + 1] = (d >> 1) >> (63 - bits);
    }
    Some(x.neg)
}

/// `x >> by`, rounded down.
fn right(out: &mut Buffer, x: View<'_>, by: usize) -> bool {
    let (words, bits) = (by / 64, by % 64);
    let rest = x.digits.get(words..).unwrap_or(&[]);
    for (i, &d) in rest.iter().enumerate() {
        let next = rest.get(i + 1).copied().unwrap_or(0);
        out[i] = (d >> bits) | ((next << 1) << (63 - bits));
    }
    // A negative value that lost a bit: one more.
    let lost = x.digits.iter().take(words).any(|&d| d != 0)
        || rest.first().is_some_and(|&d| d & ((1 << bits) - 1) != 0);
    if x.neg && lost {
        for d in out.iter_mut() {
            let carry;
            (*d, carry) = d.overflowing_add(1);
            if !carry {
                break;
            }
        }
    }
    x.neg
}

/// `OP x`, or `None` for the general operator. GC point: the view is dead when it allocates.
#[inline]
pub(super) fn unary(rt: &Runtime, op: UnaryOp, x: View<'_>) -> Option<u64> {
    // (the size of `a` is below 2^127: only `Inc` can go past the end)
    let short = narrow(x).and_then(|a| match op {
        UnaryOp::Inc => a.checked_add(1),
        UnaryOp::Dec => Some(a - 1),
        UnaryOp::Negate => Some(-a),
        UnaryOp::BitNot => Some(!a),
    });
    if let Some(n) = short {
        return Some(from_i128(rt, n));
    }
    if x.digits.len() > MOST {
        return None;
    }
    let mut out = [0; ROOM];
    let neg = match op {
        UnaryOp::Inc => sum(&mut out, x, View::new(false, &[1]), false),
        UnaryOp::Dec => sum(&mut out, x, View::new(false, &[1]), true),
        UnaryOp::Negate => {
            out[..x.digits.len()].copy_from_slice(x.digits);
            !x.neg
        }
        // -x - 1
        UnaryOp::BitNot => !sum(&mut out, x, View::new(false, &[1]), false),
    };
    Some(finish(rt, neg, &out))
}

/// BigInt.asIntN (`signed`) or BigInt.asUintN of `x` for a width of up to 127 bits: the low bits of its
/// two's complement. GC point, as [`unary`].
#[inline]
pub(super) fn as_n(rt: &Runtime, x: View<'_>, bits: u64, signed: bool) -> Option<u64> {
    if bits > 127 || x.digits.len() > MOST {
        return None;
    }
    if bits == 0 {
        return Some(from_i128(rt, 0));
    }
    let digit = |i: usize| u128::from(x.digits.get(i).copied().unwrap_or(0));
    let low = digit(0) | (digit(1) << 64);
    let low = if x.neg { low.wrapping_neg() } else { low };
    let past = 128 - bits as u32;
    let top = low << past;
    Some(from_i128(
        rt,
        if signed {
            (top as i128) >> past
        } else {
            (top >> past) as i128
        },
    ))
}

/// The text of `b` in `radix` if it has up to 2 digits. GC point.
pub(super) fn to_string(rt: &Runtime, b: u64, radix: u32) -> Option<u64> {
    let x = view(&b);
    let mut m = match *x.digits {
        [] => 0,
        [a] => u128::from(a),
        [a, b] => (u128::from(b) << 64) | u128::from(a),
        _ => return None,
    };
    // The most digits: 128 in base 2, and the sign.
    let mut text = [0u8; 129];
    let mut at = text.len();
    let mut put = |d: u32| {
        at -= 1;
        text[at] = char::from_digit(d, radix).map_or(b'0', |c| c as u8);
    };
    // The parts that fit a u64, each with all its digits but the first one.
    let (width, part) = CHUNKS[radix as usize];
    while m >> 64 != 0 {
        let mut low = (m % u128::from(part)) as u64;
        m /= u128::from(part);
        for _ in 0..width {
            put((low % u64::from(radix)) as u32);
            low /= u64::from(radix);
        }
    }
    let mut low = m as u64;
    loop {
        put((low % u64::from(radix)) as u32);
        low /= u64::from(radix);
        if low == 0 {
            break;
        }
    }
    if x.neg {
        at -= 1;
        text[at] = b'-';
    }
    Some(string::new_string_latin1(rt, &text[at..]))
}

/// For each radix the most digits that fit a u64, and the radix to that power.
const CHUNKS: [(u32, u64); 37] = {
    let mut chunks = [(0, 0); 37];
    let mut radix = 2;
    while radix < chunks.len() {
        let (mut n, mut power) = (0, 1u64);
        while let Some(next) = power.checked_mul(radix as u64) {
            (n, power) = (n + 1, next);
        }
        chunks[radix] = (n, power);
        radix += 1;
    }
    chunks
};

/// StringToBigInt (§7.1.14) of a flat text of 1 to 38 decimal digits and nothing else. GC point.
pub(super) fn parse(rt: &Runtime, s: u64) -> Option<u64> {
    if !string::is_flat(s) {
        return None;
    }
    let value = string::with_text(s, |t| {
        let string::JsStr::Latin1(text) = t else {
            return None;
        };
        if text.is_empty() || text.len() > 38 || !text.iter().all(u8::is_ascii_digit) {
            return None;
        }
        // 19 decimal digits fit a u64.
        let part = |text: &[u8]| text.iter().fold(0u64, |n, &c| n * 10 + u64::from(c - b'0'));
        let (high, low) = text.split_at(text.len().saturating_sub(19));
        Some(u128::from(part(high)) * 10u128.pow(19) + u128::from(part(low)))
    })?;
    Some(magnitude(rt, false, value))
}
