//! The BigInt operators on short operands (BIGINT-SMALL): the digits of the result in registers or in a buffer
//! on the stack, then its cell. The general operators (`ep9_bigint`) keep their operands and results in
//! vectors.
//!
//! ```text
//!  one digit each        +  -  *  /  %  &  |  ^                  with u64 operations
//!  both fit an i128      +  -  *  /  %  **  &  |  ^  <<  >>      with i128 operations
//!  up to MOST digits     +  -  *  /  %  &  |  ^  <<  >>          digit by digit
//!  anything else, and each case that throws                      None: the general operator
//! ```
//!
//! Each form gives the result of the general operator (the tests compare them). Two operands and a result of
//! these sizes are below one interrupt budget unit each, and no result is near the size limit.

use core::cmp::Ordering;

use ep9_bigint::{MAX_BITS, POLL_WORDS, View};

use super::{BinOp, UnaryOp, alloc_literal, alloc_short, view};
use crate::runtime::Runtime;
use crate::string;

/// The most digits of an operand.
const MOST: usize = 31;
/// The most digits of a result, and the size of its buffer.
const ROOM: usize = 2 * MOST + 1;
const _: () = assert!(ROOM < POLL_WORDS as usize);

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
    // (two values below 2^63 are as fast below, and faster there on an Apple M1)
    if let ([a], [b]) = (x.digits, y.digits)
        && (a | b) >> 63 != 0
        && let Some(r) = one_digit(rt, op, (x.neg, *a), (y.neg, *b))
    {
        return Some(r);
    }
    if let (Some(a), Some(b)) = (narrow(x), narrow(y))
        && let Some(n) = on_i128(op, a, b)
    {
        return Some(from_i128(rt, n));
    }
    wide(rt, op, x, y)
}

/// [`binary`] of two values with one digit each (the sign and the size, which is not 0); `None` for the operators
/// that the other ways do. GC point.
#[inline(always)]
fn one_digit(rt: &Runtime, op: BinOp, x: (bool, u64), y: (bool, u64)) -> Option<u64> {
    let ((x_neg, a), (y_neg, b)) = (x, y);
    let (neg, low, high) = match op {
        BinOp::Add | BinOp::Sub => {
            let y_neg = y_neg != (op == BinOp::Sub);
            if x_neg == y_neg {
                let (d, carry) = a.overflowing_add(b);
                (x_neg, d, u64::from(carry))
            } else if a >= b {
                (x_neg, a - b, 0)
            } else {
                (y_neg, b - a, 0)
            }
        }
        BinOp::Mul => {
            let m = u128::from(a) * u128::from(b);
            (x_neg != y_neg, m as u64, (m >> 64) as u64)
        }
        BinOp::Div => (x_neg != y_neg, a.checked_div(b)?, 0),
        BinOp::Mod => (x_neg, a.checked_rem(b)?, 0),
        BinOp::BitAnd if !(x_neg | y_neg) => (false, a & b, 0),
        BinOp::BitOr if !(x_neg | y_neg) => (false, a | b, 0),
        BinOp::BitXor if !(x_neg | y_neg) => (false, a ^ b, 0),
        _ => return None,
    };
    let n = if high != 0 { 2 } else { u32::from(low != 0) };
    Some(alloc_short(rt, neg && n != 0, n, low, high))
}

/// [`binary`] digit by digit.
#[inline(never)]
fn wide(rt: &Runtime, op: BinOp, x: View<'_>, y: View<'_>) -> Option<u64> {
    let (m, n) = (x.digits.len(), y.digits.len());
    if m > MOST || n > MOST {
        return None;
    }
    // For the shifts: to the left, and by how much.
    let shift = if matches!(op, BinOp::Shl | BinOp::Sar) {
        let by = match *y.digits {
            [] => 0,
            [n] => usize::try_from(n).ok()?,
            _ => return None,
        };
        ((op == BinOp::Shl) != y.neg, by)
    } else {
        (false, 0)
    };
    // The digits that the operator writes.
    let room = match op {
        BinOp::Mul if m * n <= 64 => m + n,
        BinOp::Div | BinOp::Mod if n > 0 => m.max(n) + 1,
        BinOp::Shl | BinOp::Sar if shift.0 => m + 1 + shift.1 / 64,
        BinOp::Add
        | BinOp::Sub
        | BinOp::BitOr
        | BinOp::BitXor
        | BinOp::BitAnd
        | BinOp::Shl
        | BinOp::Sar => m.max(n) + 1,
        _ => return None,
    };
    if room > ROOM {
        return None;
    }
    // (most values have a few digits: no work for a long buffer)
    let (mut few, mut more, mut all);
    let out: &mut [u64] = if room <= 4 {
        few = [0; 4];
        &mut few[..room]
    } else if room <= 20 {
        more = [0; 20];
        &mut more[..room]
    } else {
        all = [0; ROOM];
        &mut all[..room]
    };
    let neg = match op {
        BinOp::Add => sum(out, x, y, y.neg),
        BinOp::Sub => sum(out, x, y, !y.neg),
        BinOp::Mul => product(out, x, y),
        BinOp::Div => {
            divide(x.digits, y.digits, Some(&mut *out), None);
            x.neg != y.neg
        }
        BinOp::Mod => {
            divide(x.digits, y.digits, None, Some(&mut *out));
            x.neg
        }
        BinOp::BitOr => bitwise(out, x, y, |a, b| a | b),
        BinOp::BitXor => bitwise(out, x, y, |a, b| a ^ b),
        BinOp::BitAnd => bitwise(out, x, y, |a, b| a & b),
        _ if shift.0 => left(out, x, shift.1),
        _ => right(out, x, shift.1),
    };
    Some(finish(rt, neg, out))
}

/// The BigInt of the digits `out` with no zero at the top. GC point.
fn finish(rt: &Runtime, neg: bool, out: &[u64]) -> u64 {
    let n = out.iter().rposition(|&d| d != 0).map_or(0, |i| i + 1);
    alloc_literal(rt, neg && n > 0, &out[..n])
}

/// The order of two sizes.
fn order(a: &[u64], b: &[u64]) -> Ordering {
    let top = a.len().cmp(&b.len());
    top.then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

/// The size of `x` plus the one of `y` with the sign `y_neg`: into `out`, and the sign. `out` has one digit more than
/// the longer one.
fn sum(out: &mut [u64], x: View<'_>, y: View<'_>, y_neg: bool) -> bool {
    let (mut big, mut low, mut neg) = (x.digits, y.digits, x.neg);
    if order(big, low).is_lt() {
        (big, low, neg) = (low, big, y_neg);
    }
    // At most one of the two steps of a digit carries.
    if x.neg == y_neg {
        steps(out, big, low, u64::overflowing_add);
    } else {
        // (a difference of the bigger size and the other one has no borrow left)
        steps(out, big, low, u64::overflowing_sub);
    }
    neg
}

/// `f` of each digit of `big` and the one of `low` (not longer), then of the result and the carry; the last carry is
/// the digit behind them.
#[inline(always)]
fn steps(out: &mut [u64], big: &[u64], low: &[u64], f: impl Fn(u64, u64) -> (u64, bool)) {
    let mut carry = false;
    let (both, rest) = big.split_at(low.len());
    let (out, last) = out.split_at_mut(big.len());
    let (out_both, out_rest) = out.split_at_mut(low.len());
    for ((d, &a), &b) in out_both.iter_mut().zip(both).zip(low) {
        let (r, c) = f(a, b);
        let (r, e) = f(r, u64::from(carry));
        *d = r;
        carry = c | e;
    }
    for (d, &a) in out_rest.iter_mut().zip(rest) {
        (*d, carry) = f(a, u64::from(carry));
    }
    last[0] = u64::from(carry);
}

/// The size of `x` times `y`, digit by digit. `out` has the digits of both, all 0.
fn product(out: &mut [u64], x: View<'_>, y: View<'_>) -> bool {
    for (i, &a) in x.digits.iter().enumerate() {
        let mut carry = 0u64;
        let (row, rest) = out[i..].split_at_mut(y.digits.len());
        for (d, &b) in row.iter_mut().zip(y.digits) {
            let t = u128::from(a) * u128::from(b) + u128::from(*d) + u128::from(carry);
            *d = t as u64;
            carry = (t >> 64) as u64;
        }
        rest[0] = carry;
    }
    x.neg != y.neg
}

/// A divisor of one digit with its reciprocal, for `(high, low) / d` with two multiplications (Moeller and Granlund,
/// "Improved division by invariant integers", algorithm 4).
#[derive(Clone, Copy)]
struct Divisor {
    /// The divisor times `2^shift`: its top bit is set.
    d: u64,
    shift: u32,
    /// `(2^128 - 1) / d - 2^64`.
    v: u64,
}

impl Divisor {
    /// `by` is not 0.
    const fn new(by: u64) -> Divisor {
        let shift = by.leading_zeros();
        let d = by << shift;
        Divisor {
            d,
            shift,
            v: (u128::MAX / d as u128) as u64,
        }
    }

    /// The quotient and the rest of `high * 2^64 + low` by `self.d`; `high < self.d`.
    #[inline(always)]
    fn divide(self, high: u64, low: u64) -> (u64, u64) {
        debug_assert!(high < self.d);
        let q = (u128::from(self.v) * u128::from(high))
            .wrapping_add(u128::from(high) << 64 | u128::from(low));
        let mut q1 = ((q >> 64) as u64).wrapping_add(1);
        let mut r = low.wrapping_sub(q1.wrapping_mul(self.d));
        if r > q as u64 {
            q1 = q1.wrapping_sub(1);
            r = r.wrapping_add(self.d);
        }
        if r >= self.d {
            q1 = q1.wrapping_add(1);
            r -= self.d;
        }
        (q1, r)
    }

    /// `digits` divided by the divisor in place, and the rest.
    #[inline(always)]
    fn divide_all(self, digits: &mut [u64]) -> u64 {
        // The value times 2^shift by `d` has the same quotient, and the rest times 2^shift.
        let s = self.shift;
        // (two shifts: 64 is no shift count)
        let above = |x: u64| (x >> 1) >> (63 - s);
        let mut rest = digits.last().map_or(0, |&top| above(top));
        for i in (0..digits.len()).rev() {
            let below = if i > 0 { above(digits[i - 1]) } else { 0 };
            (digits[i], rest) = self.divide(rest, digits[i] << s | below);
        }
        rest >> s
    }
}

/// The quotient and the rest of the sizes `x` and `y` (not 0), each if there is a buffer for it: digits that are 0 and
/// room for those of the longer one. Long division (Knuth, The Art of Computer Programming 2, 4.3.1, algorithm D).
fn divide(x: &[u64], y: &[u64], quotient: Option<&mut [u64]>, rest: Option<&mut [u64]>) {
    let put = |to: Option<&mut [u64]>, from: &[u64]| {
        if let Some(to) = to {
            to[..from.len()].copy_from_slice(from);
        }
    };
    if order(x, y).is_lt() {
        return put(rest, x);
    }
    let mut u = [0; MOST + 1];
    let (m, n) = (x.len(), y.len());
    if let &[y] = y {
        u[..m].copy_from_slice(x);
        let r = Divisor::new(y).divide_all(&mut u[..m]);
        put(quotient, &u[..m]);
        return put(rest, &[r]);
    }
    // D1. Both times 2^shift: the top bit of the divisor is set.
    let top = Divisor::new(y[n - 1]);
    let s = top.shift;
    let shifted = |to: &mut [u64], from: &[u64]| {
        let mut below = 0;
        for (to, &d) in to.iter_mut().zip(from.iter().chain(&[0])) {
            *to = d << s | (below >> 1) >> (63 - s);
            below = d;
        }
    };
    let mut v = [0; MOST];
    let (u, v) = (&mut u[..=m], &mut v[..n]);
    shifted(u, x);
    shifted(v, y);
    // (the top digit now has the bits of the one below it)
    let top = Divisor::new(v[n - 1]);
    let next = v[n - 2];
    let mut q = [0; MOST];
    for j in (0..=m - n).rev() {
        // D3. The digit of the quotient, at most 2 too big, by the top digits.
        let (high, low, below) = (u[j + n], u[j + n - 1], u[j + n - 2]);
        let (mut digit, mut r, mut fits) = if high >= top.d {
            // (it is equal)
            let (r, over) = low.overflowing_add(top.d);
            (u64::MAX, r, !over)
        } else {
            let (digit, r) = top.divide(high, low);
            (digit, r, true)
        };
        while fits
            && u128::from(digit) * u128::from(next) > (u128::from(r) << 64 | u128::from(below))
        {
            digit -= 1;
            let over;
            (r, over) = r.overflowing_add(top.d);
            fits = !over;
        }
        // D4. Minus the digit times the divisor.
        let part = &mut u[j..=j + n];
        let mut borrow = 0u64;
        for (d, &v) in part.iter_mut().zip(&*v) {
            let t = u128::from(digit) * u128::from(v) + u128::from(borrow);
            let (r, under) = d.overflowing_sub(t as u64);
            *d = r;
            borrow = (t >> 64) as u64 + u64::from(under);
        }
        let (r, under) = part[n].overflowing_sub(borrow);
        part[n] = r;
        if under {
            // D6. It was one too big.
            digit -= 1;
            let mut carry = false;
            for (d, &v) in part.iter_mut().zip(&*v) {
                let (r, c) = d.overflowing_add(v);
                let (r, e) = r.overflowing_add(u64::from(carry));
                *d = r;
                carry = c | e;
            }
            part[n] = part[n].wrapping_add(u64::from(carry));
        }
        q[j] = digit;
    }
    put(quotient, &q[..=m - n]);
    // D8. The rest without the shift.
    for i in 0..n {
        u[i] = u[i] >> s | (u[i + 1] << 1) << (63 - s);
    }
    put(rest, &u[..n]);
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
fn bitwise(out: &mut [u64], x: View<'_>, y: View<'_>, f: impl Fn(u64, u64) -> u64) -> bool {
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

/// `x << by`. `out` has the room for it, all 0.
fn left(out: &mut [u64], x: View<'_>, by: usize) -> bool {
    let (words, bits) = (by / 64, by % 64);
    let mut below = 0;
    for (to, &d) in out[words..].iter_mut().zip(x.digits.iter().chain(&[0])) {
        // (two shifts: 64 is no shift count)
        *to = d << bits | (below >> 1) >> (63 - bits);
        below = d;
    }
    x.neg
}

/// `x >> by`, rounded down.
fn right(out: &mut [u64], x: View<'_>, by: usize) -> bool {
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
    let mut out = [0; MOST + 1];
    let out = &mut out[..=x.digits.len()];
    let neg = match op {
        UnaryOp::Inc => sum(out, x, View::new(false, &[1]), false),
        UnaryOp::Dec => sum(out, x, View::new(false, &[1]), true),
        UnaryOp::Negate => {
            out[..x.digits.len()].copy_from_slice(x.digits);
            !x.neg
        }
        // -x - 1
        UnaryOp::BitNot => !sum(out, x, View::new(false, &[1]), false),
    };
    Some(finish(rt, neg, out))
}

/// The largest width of [`as_n`].
pub(super) const WIDEST: u64 = 127;

/// True if BigInt.asIntN (`signed`) or BigInt.asUintN of `x` with this width is `x`. (Not for `-2^(bits - 1)`, and not
/// for a literal above the size limit, whose result is an error.)
#[inline]
pub(super) fn keeps_all(x: View<'_>, bits: u64, signed: bool) -> bool {
    let size = x.bit_len();
    if size > MAX_BITS {
        return false;
    }
    if signed {
        size < bits
    } else {
        !x.neg && size <= bits
    }
}

/// BigInt.asIntN (`signed`) or BigInt.asUintN of `x` for a width of up to [`WIDEST`] bits: the low bits of its
/// two's complement. GC point, as [`unary`].
#[inline]
pub(super) fn as_n(rt: &Runtime, x: View<'_>, bits: u64, signed: bool) -> Option<u64> {
    if bits > WIDEST || x.digits.len() > MOST {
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

/// The text of `b` in `radix` if it has up to 2 digits, or up to [`MOST`] and the radix is 16. GC point.
pub(super) fn to_string(rt: &Runtime, b: u64, radix: u32) -> Option<u64> {
    let x = view(&b);
    let mut m = match *x.digits {
        [] => [0, 0],
        [a] => [a, 0],
        [a, b] => [a, b],
        _ => return (radix == 16 && x.digits.len() <= MOST).then(|| hex(rt, b)),
    };
    // The most digits: 128 in base 2, and the sign.
    let mut text = [0u8; 129];
    let mut at = text.len();
    let mut put = |d: u64| {
        at -= 1;
        text[at] = DIGITS[d as usize];
    };
    // The parts that fit a u64, each with all its digits but the first one.
    let width = CHUNKS[radix as usize].0;
    while m[1] != 0 {
        let part = if radix == 10 {
            TEN
        } else {
            PARTS[radix as usize]
        };
        digits_of(part.divide_all(&mut m), radix, width, &mut put);
    }
    digits_of(m[0], radix, 1, &mut put);
    if x.neg {
        at -= 1;
        text[at] = b'-';
    }
    Some(string::new_string_latin1(rt, &text[at..]))
}

const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// The largest power of each radix that fits a u64 (0 and 1 are no radix), as a divisor.
static PARTS: [Divisor; 37] = {
    let mut parts = [Divisor::new(1); 37];
    let mut radix = 2;
    while radix < parts.len() {
        parts[radix] = Divisor::new(CHUNKS[radix].1);
        radix += 1;
    }
    parts
};
const TEN: Divisor = Divisor::new(CHUNKS[10].1);

/// Gives `put` the digits of `n` in `radix` from the last one on, at least `width` of them.
#[inline(always)]
fn digits_of(n: u64, radix: u32, width: u32, put: &mut impl FnMut(u64)) {
    // (a loop for each kind of radix: a division by a constant is a multiplication)
    let r = u64::from(radix);
    if radix == 10 {
        each_digit(n, width, |n| (n / 10, n % 10), put);
    } else if radix.is_power_of_two() {
        let bits = radix.trailing_zeros();
        each_digit(n, width, |n| (n >> bits, n & (r - 1)), put);
    } else {
        each_digit(n, width, |n| (n / r, n % r), put);
    }
}

/// [`digits_of`], where `step` gives the rest of the number and its last digit.
#[inline(always)]
fn each_digit(n: u64, width: u32, step: impl Fn(u64) -> (u64, u64), put: &mut impl FnMut(u64)) {
    let (mut n, mut count) = (n, 0);
    while n != 0 || count < width {
        let digit;
        (n, digit) = step(n);
        put(digit);
        count += 1;
    }
}

/// The text of `b` (not 0) in base 16. GC point.
fn hex(rt: &Runtime, b: u64) -> u64 {
    let x = view(&b);
    let top = x.digits[x.digits.len() - 1];
    let first = 16 - top.leading_zeros() as usize / 4;
    let length = usize::from(x.neg) + first + 16 * (x.digits.len() - 1);
    string::new_latin1_with(rt, length, |out| {
        // (GC point before this: `b` is in this frame, and the view is a new one)
        let x = view(&b);
        let out = if x.neg {
            out[0] = b'-';
            &mut out[1..]
        } else {
            out
        };
        let (head, rest) = out.split_at_mut(first);
        let word = |to: &mut [u8], d: u64| {
            for (i, c) in to.iter_mut().rev().enumerate() {
                *c = DIGITS[(d >> (4 * i)) as usize & 15];
            }
        };
        let mut digits = x.digits.iter().rev();
        word(head, *digits.next().expect("a digit"));
        for (to, &d) in rest.as_chunks_mut::<16>().0.iter_mut().zip(digits) {
            word(to, d);
        }
    })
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

/// The most decimal digits that [`parse`] takes: their value has at most [`MOST`] digits.
const MOST_DECIMAL: usize = 19 * MOST;

/// StringToBigInt (§7.1.14) of a flat text of 1 to [`MOST_DECIMAL`] decimal digits and nothing else. GC point.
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
        let (high, low) = text.split_at(text.len().saturating_sub(19));
        Some(u128::from(decimal(high)) * u128::from(CHUNKS[10].1) + u128::from(decimal(low)))
    });
    match value {
        Some(value) => Some(magnitude(rt, false, value)),
        None => parse_long(rt, s),
    }
}

/// The value of up to 19 decimal digits: it fits a u64.
#[inline(always)]
fn decimal(text: &[u8]) -> u64 {
    text.iter().fold(0u64, |n, &c| n * 10 + u64::from(c - b'0'))
}

/// [`parse`] of more than 38 digits. GC point.
#[inline(never)]
fn parse_long(rt: &Runtime, s: u64) -> Option<u64> {
    let mut out = [0; MOST];
    let n = string::with_text(s, |t| {
        let string::JsStr::Latin1(text) = t else {
            return None;
        };
        if !(39..=MOST_DECIMAL).contains(&text.len()) || !text.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let (first, rest) = text.split_at(text.len() % 19);
        out[0] = decimal(first);
        let mut n = 1;
        for next in rest.as_chunks::<19>().0 {
            let mut carry = decimal(next);
            for d in &mut out[..n] {
                let t = u128::from(*d) * u128::from(CHUNKS[10].1) + u128::from(carry);
                *d = t as u64;
                carry = (t >> 64) as u64;
            }
            if carry != 0 {
                out[n] = carry;
                n += 1;
            }
        }
        Some(n)
    })?;
    Some(finish(rt, false, &out[..n]))
}
