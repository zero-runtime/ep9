//! The BigInt operators on short operands (BIGINT-SMALL): the digits of the result in registers,
//! directly in the new cell, or in a buffer on the stack. The general operators (`ep9_bigint`)
//! keep their operands and results in vectors.
//!
//! ```text
//!  both fit an i128          +  -  *  /  %  **  &  |  ^  <<  >>      with i128 / u64 operations
//!  up to MOST_LINEAR digits  +  -  &  |  ^                           direct-to-cell or stack
//!  up to MOST digits         *  /  %  <<  >>                         Karatsuba / schoolbook / Knuth D
//!  anything else, and each case that throws                          None: the general operator
//! ```
//!
//! Each form gives the result of the general operator (the tests compare them). Results of these
//! sizes are below one interrupt budget unit (`ROOM < POLL_WORDS`, `ROOM_LINEAR < POLL_WORDS`) and
//! far below `MAX_BITS`; for linear ops whose operand lengths sum to `>= POLL_WORDS`, the caller
//! charges the exact operand budget first.

use core::cmp::Ordering;
use core::mem::MaybeUninit;

use ep9_bigint::{MAX_BITS, POLL_WORDS, View};

use super::{
    BinOp, UnaryOp, alloc_digits_with, alloc_one, alloc_short, alloc_short_slice, alloc_zero, view,
};
use crate::runtime::Runtime;
use crate::string;

/// The most digits of an operand for multiplication, division, shifts, and radix conversion.
pub(super) const MOST: usize = 31;
/// The most digits of a result of `MOST`-limb operations, and the size of its buffer.
const ROOM: usize = 2 * MOST + 1;
const _: () = assert!(ROOM < POLL_WORDS as usize);

/// The most digits of an operand for linear operations (`+`, `-`, `|`, `^`, `&`).
pub(super) const MOST_LINEAR: usize = 62;
/// The most digits of a result of `MOST_LINEAR`-limb linear operations (`63 < POLL_WORDS`).
const ROOM_LINEAR: usize = MOST_LINEAR + 1;
const _: () = assert!(ROOM_LINEAR < POLL_WORDS as usize);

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
    if high == 0 {
        if low != 0 {
            alloc_one(rt, neg, low)
        } else {
            alloc_zero(rt)
        }
    } else {
        alloc_short(rt, neg, 2, low, high)
    }
}

/// `a OP b` for linear operators (`+`, `-`, `|`, `^`, `&`) if the result fits an `i128`.
#[inline(always)]
fn on_i128_linear(op: BinOp, a: i128, b: i128) -> Option<i128> {
    match op {
        BinOp::Add => a.checked_add(b),
        BinOp::Sub => a.checked_sub(b),
        BinOp::BitOr => Some(a | b),
        BinOp::BitXor => Some(a ^ b),
        BinOp::BitAnd => Some(a & b),
        _ => None,
    }
}

/// `a OP b` for non-linear operators (`/`, `%`, `**`, `<<`, `>>`) if the result fits an `i128`
/// and does not throw.
#[inline(always)]
fn on_i128(op: BinOp, a: i128, b: i128) -> Option<i128> {
    let small = (i64::try_from(a), i64::try_from(b));
    match op {
        BinOp::Div => match small {
            (Ok(a), Ok(b)) if b != 0 && b != -1 => Some(i128::from(a / b)),
            _ => a.checked_div(b),
        },
        BinOp::Mod => match small {
            (Ok(a), Ok(b)) if b != 0 && b != -1 => Some(i128::from(a % b)),
            _ => a.checked_rem(b),
        },
        BinOp::Exp => a.checked_pow(u32::try_from(b).ok()?),
        BinOp::Shl => shifted(a, b),
        BinOp::Sar => shifted(a, -b),
        _ => None,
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

/// Views an initialized prefix of a `MaybeUninit<u64>` slice as `&[u64]`.
///
/// # Safety
/// Every element of `slice` must have been initialized.
#[inline(always)]
unsafe fn assume_init_slice(slice: &[MaybeUninit<u64>]) -> &[u64] {
    // SAFETY: `MaybeUninit<u64>` is `#[repr(transparent)]` over `u64`, and the caller guarantees
    // all `slice.len()` elements are initialized.
    unsafe { core::slice::from_raw_parts(slice.as_ptr().cast::<u64>(), slice.len()) }
}

/// Views an initialized prefix of a `MaybeUninit<u64>` slice as `&mut [u64]`.
///
/// # Safety
/// Every element of `slice` must have been initialized.
#[inline(always)]
unsafe fn assume_init_slice_mut(slice: &mut [MaybeUninit<u64>]) -> &mut [u64] {
    // SAFETY: `MaybeUninit<u64>` is `#[repr(transparent)]` over `u64`, and the caller guarantees
    // all `slice.len()` elements are initialized.
    unsafe { core::slice::from_raw_parts_mut(slice.as_mut_ptr().cast::<u64>(), slice.len()) }
}

/// Direct-to-cell operation kind for [`binary_linear`].
enum LinearKind {
    BitXor,
    BitOr,
    BitAnd,
    SameSignAdd,
    CopyB,
}

/// Execution plan for [`binary_linear`], computed while operand views are live and executed after
/// those views are dropped (so no [`View`] crosses a GC allocation).
enum LinearPlan {
    Zero,
    I128(i128),
    Direct {
        kind: LinearKind,
        neg: bool,
        res_len: usize,
    },
    Stack,
}

/// Linear binary ops (`+`, `-`, `|`, `^`, `&`) on operands with at most [`MOST_LINEAR`] limbs.
/// Predicts the exact canonical result length before allocating so the hot paths write straight
/// into the new BIGINT cell with no intermediate stack buffer or copy. GC point.
#[inline(never)]
pub(super) fn binary_linear(rt: &Runtime, op: BinOp, a: u64, b: u64) -> u64 {
    let plan = {
        let (x, y) = (view(&a), view(&b));
        let (m, n) = (x.digits.len(), y.digits.len());
        debug_assert!(m <= MOST_LINEAR && n <= MOST_LINEAR);
        if m <= 2
            && n <= 2
            && let (Some(na), Some(nb)) = (narrow(x), narrow(y))
            && let Some(val) = on_i128_linear(op, na, nb)
        {
            LinearPlan::I128(val)
        } else {
            match op {
                BinOp::BitXor if !x.neg && !y.neg => {
                    let res_len = if m != n {
                        m.max(n)
                    } else {
                        let mut k = m;
                        while k > 0 && x.digits[k - 1] == y.digits[k - 1] {
                            k -= 1;
                        }
                        k
                    };
                    if res_len == 0 {
                        LinearPlan::Zero
                    } else {
                        LinearPlan::Direct {
                            kind: LinearKind::BitXor,
                            neg: false,
                            res_len,
                        }
                    }
                }
                BinOp::BitOr if !x.neg && !y.neg => {
                    let res_len = m.max(n);
                    if res_len == 0 {
                        LinearPlan::Zero
                    } else {
                        LinearPlan::Direct {
                            kind: LinearKind::BitOr,
                            neg: false,
                            res_len,
                        }
                    }
                }
                BinOp::BitAnd if !x.neg && !y.neg => {
                    let mut res_len = m.min(n);
                    while res_len > 0 && (x.digits[res_len - 1] & y.digits[res_len - 1]) == 0 {
                        res_len -= 1;
                    }
                    if res_len == 0 {
                        LinearPlan::Zero
                    } else {
                        LinearPlan::Direct {
                            kind: LinearKind::BitAnd,
                            neg: false,
                            res_len,
                        }
                    }
                }
                BinOp::Add | BinOp::Sub => {
                    let y_neg = y.neg != (op == BinOp::Sub);
                    if m == 0 && n == 0 {
                        LinearPlan::Zero
                    } else if m == 0 {
                        LinearPlan::Direct {
                            kind: LinearKind::CopyB,
                            neg: y_neg,
                            res_len: n,
                        }
                    } else if n == 0 {
                        LinearPlan::Stack
                    } else if x.neg == y_neg {
                        let predicted = if m == n {
                            let (top, ov) = x.digits[m - 1].overflowing_add(y.digits[m - 1]);
                            if ov {
                                Some(m + 1)
                            } else if top < u64::MAX {
                                Some(m)
                            } else {
                                None
                            }
                        } else {
                            let bm = m.max(n);
                            let big_top = if m > n {
                                x.digits[m - 1]
                            } else {
                                y.digits[n - 1]
                            };
                            (big_top < u64::MAX).then_some(bm)
                        };
                        match predicted {
                            Some(res_len) => LinearPlan::Direct {
                                kind: LinearKind::SameSignAdd,
                                neg: x.neg,
                                res_len,
                            },
                            None => LinearPlan::Stack,
                        }
                    } else {
                        LinearPlan::Stack
                    }
                }
                _ => LinearPlan::Stack,
            }
        }
    };
    match plan {
        LinearPlan::Zero => alloc_zero(rt),
        LinearPlan::I128(val) => from_i128(rt, val),
        LinearPlan::Stack => binary_linear_stack(rt, op, a, b),
        LinearPlan::Direct { kind, neg, res_len } => alloc_digits_with(rt, neg, res_len, |dst| {
            // (GC point before this: `a` and `b` are live in this frame; views are fresh)
            let (da, db) = (view(&a).digits, view(&b).digits);
            match kind {
                LinearKind::BitXor => {
                    let len = dst.len();
                    let common = da.len().min(db.len()).min(len);
                    for ((d, &u), &v) in dst[..common]
                        .iter_mut()
                        .zip(&da[..common])
                        .zip(&db[..common])
                    {
                        *d = u ^ v;
                    }
                    if len > common {
                        let tail = if da.len() >= db.len() { da } else { db };
                        dst[common..].copy_from_slice(&tail[common..len]);
                    }
                }
                LinearKind::BitOr => {
                    let len = dst.len();
                    let common = da.len().min(db.len());
                    for ((d, &u), &v) in dst[..common]
                        .iter_mut()
                        .zip(&da[..common])
                        .zip(&db[..common])
                    {
                        *d = u | v;
                    }
                    if len > common {
                        let tail = if da.len() >= db.len() { da } else { db };
                        dst[common..].copy_from_slice(&tail[common..len]);
                    }
                }
                LinearKind::BitAnd => {
                    let len = dst.len();
                    for ((d, &u), &v) in dst.iter_mut().zip(&da[..len]).zip(&db[..len]) {
                        *d = u & v;
                    }
                }
                LinearKind::SameSignAdd => {
                    let (big, low) = if da.len() >= db.len() {
                        (da, db)
                    } else {
                        (db, da)
                    };
                    let mut carry = false;
                    let (both, rest) = big.split_at(low.len());
                    let (dst_both, dst_tail) = dst.split_at_mut(low.len());
                    for ((d, &u), &v) in dst_both.iter_mut().zip(both).zip(low) {
                        (*d, carry) = u.carrying_add(v, carry);
                    }
                    let (dst_rest, dst_last) = dst_tail.split_at_mut(rest.len());
                    for (d, &u) in dst_rest.iter_mut().zip(rest) {
                        (*d, carry) = u.carrying_add(0, carry);
                    }
                    debug_assert_eq!(carry, !dst_last.is_empty());
                    if let Some(last) = dst_last.first_mut() {
                        *last = 1;
                    }
                }
                LinearKind::CopyB => {
                    dst.copy_from_slice(db);
                }
            }
        }),
    }
}

/// Stack-buffered fallback of [`binary_linear`] for opposite-sign addition/subtraction, top-limb
/// carry ambiguity, and signed two's-complement bitwise operations. GC point: operand views end
/// before allocating.
#[inline(never)]
fn binary_linear_stack(rt: &Runtime, op: BinOp, a: u64, b: u64) -> u64 {
    let mut out = [MaybeUninit::<u64>::uninit(); ROOM_LINEAR];
    let (neg, written) = {
        let (x, y) = (view(&a), view(&b));
        debug_assert!(x.digits.len() <= MOST_LINEAR && y.digits.len() <= MOST_LINEAR);
        match op {
            BinOp::Add => sum(&mut out, x, y, y.neg),
            BinOp::Sub => sum(&mut out, x, y, !y.neg),
            BinOp::BitOr | BinOp::BitXor | BinOp::BitAnd => bitwise(&mut out, op, x, y),
            _ => unreachable!(),
        }
    };
    // SAFETY: `sum` and `bitwise` initialize every element of `out[..written]`.
    let digits = unsafe { assume_init_slice(&out[..written]) };
    finish(rt, neg, digits)
}

/// `a * b` when both operands have at most [`MOST`] limbs. GC point: operand views end before
/// allocating.
#[inline(never)]
pub(super) fn binary_mul(rt: &Runtime, a: u64, b: u64) -> u64 {
    let short = {
        let (x, y) = (view(&a), view(&b));
        debug_assert!(x.digits.len() <= MOST && y.digits.len() <= MOST);
        x.digits.len() <= 2 && y.digits.len() <= 2
    };
    if short {
        return mul_short(rt, a, b);
    }
    wide_mul(rt, a, b)
}

/// [`binary_mul`] for operands where at least one side has `3..=MOST` limbs. GC point: operand
/// views end before allocating.
#[inline(never)]
fn wide_mul(rt: &Runtime, a: u64, b: u64) -> u64 {
    let mut out = [MaybeUninit::<u64>::uninit(); ROOM];
    let (neg, written) = {
        let (x, y) = (view(&a), view(&b));
        product(&mut out, x, y)
    };
    // SAFETY: `product` initializes every element of `out[..written]`.
    let digits = unsafe { assume_init_slice(&out[..written]) };
    finish(rt, neg, digits)
}

/// Non-linear, non-mul binary ops (`/`, `%`, `**`, `<<`, `>>`) on operands of at most [`MOST`]
/// limbs, or `None` for the general operator. GC point: operand views end before allocating.
#[inline(never)]
pub(super) fn binary_wide(rt: &Runtime, op: BinOp, a: u64, b: u64) -> Option<u64> {
    enum ShortRes {
        OneDigit(bool, u64),
        I128(i128),
        Wide,
    }
    let res = {
        let (x, y) = (view(&a), view(&b));
        debug_assert!(x.digits.len() <= MOST && y.digits.len() <= MOST);
        if x.digits.len() <= 2 && y.digits.len() <= 2 {
            if let ([da], [db]) = (x.digits, y.digits)
                && let Some((neg, r)) = one_digit_divmod(op, (x.neg, *da), (y.neg, *db))
            {
                ShortRes::OneDigit(neg, r)
            } else if let (Some(na), Some(nb)) = (narrow(x), narrow(y))
                && let Some(n) = on_i128(op, na, nb)
            {
                ShortRes::I128(n)
            } else {
                ShortRes::Wide
            }
        } else {
            ShortRes::Wide
        }
    };
    match res {
        ShortRes::OneDigit(neg, r) => Some(if r != 0 {
            alloc_one(rt, neg, r)
        } else {
            alloc_zero(rt)
        }),
        ShortRes::I128(n) => Some(from_i128(rt, n)),
        ShortRes::Wide => wide_zeroed(rt, op, a, b),
    }
}

/// 1-digit `/` and `%` (hardware 64-bit division even when bit 63 is set). Not a GC point.
#[inline(always)]
fn one_digit_divmod(op: BinOp, x: (bool, u64), y: (bool, u64)) -> Option<(bool, u64)> {
    let ((x_neg, a), (y_neg, b)) = (x, y);
    match op {
        BinOp::Div => Some((x_neg != y_neg, a.checked_div(b)?)),
        BinOp::Mod => Some((x_neg, a.checked_rem(b)?)),
        _ => None,
    }
}

/// `a * b` when both operands have at most 2 digits, computed directly in registers before
/// allocating. GC point: operand views end before allocating.
#[inline(always)]
fn mul_short(rt: &Runtime, a: u64, b: u64) -> u64 {
    enum ShortProd {
        Zero,
        One(bool, u64),
        Two(bool, u64, u64),
        Many(bool, usize, [u64; 4]),
    }
    let prod = {
        let (x, y) = (view(&a), view(&b));
        let neg = x.neg != y.neg;
        match (x.digits, y.digits) {
            ([], _) | (_, []) => ShortProd::Zero,
            ([a0], [b0]) => {
                let m = u128::from(*a0) * u128::from(*b0);
                let hi = (m >> 64) as u64;
                if hi == 0 {
                    ShortProd::One(neg, m as u64)
                } else {
                    ShortProd::Two(neg, m as u64, hi)
                }
            }
            (&[a0, a1], &[b0]) | (&[b0], &[a0, a1]) => {
                let p0 = u128::from(a0) * u128::from(b0);
                let r0 = p0 as u64;
                let p1 = u128::from(a1) * u128::from(b0) + (p0 >> 64);
                let r1 = p1 as u64;
                let r2 = (p1 >> 64) as u64;
                let n = 2 + usize::from(r2 != 0);
                ShortProd::Many(neg, n, [r0, r1, r2, 0])
            }
            (&[a0, a1], &[b0, b1]) => {
                let p0 = u128::from(a0) * u128::from(b0);
                let r0 = p0 as u64;
                let p1 = u128::from(a0) * u128::from(b1) + (p0 >> 64);
                let mid = u128::from(a1) * u128::from(b0) + u128::from(p1 as u64);
                let r1 = mid as u64;
                let carry = (mid >> 64) + (p1 >> 64);
                let p3 = u128::from(a1) * u128::from(b1) + carry;
                let r2 = p3 as u64;
                let r3 = (p3 >> 64) as u64;
                let n = 3 + usize::from(r3 != 0);
                ShortProd::Many(neg, n, [r0, r1, r2, r3])
            }
            _ => unreachable!(),
        }
    };
    match prod {
        ShortProd::Zero => alloc_zero(rt),
        ShortProd::One(neg, lo) => alloc_one(rt, neg, lo),
        ShortProd::Two(neg, lo, hi) => alloc_short(rt, neg, 2, lo, hi),
        ShortProd::Many(neg, n, r) => alloc_digits_with(rt, neg, n, |dst| {
            dst[0] = r[0];
            dst[1] = r[1];
            if n > 2 {
                dst[2] = r[2];
            }
            if n > 3 {
                dst[3] = r[3];
            }
        }),
    }
}

/// [`binary_wide`] for division, remainder, and shifts (which expect a zero-initialized output
/// buffer). GC point: operand views end before allocating.
#[inline(never)]
fn wide_zeroed(rt: &Runtime, op: BinOp, a: u64, b: u64) -> Option<u64> {
    let (mut few, mut more, mut all);
    let (neg, out): (bool, &[u64]) = {
        let (x, y) = (view(&a), view(&b));
        let (m, n) = (x.digits.len(), y.digits.len());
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
            BinOp::Div | BinOp::Mod if n > 0 => m.max(n) + 1,
            BinOp::Shl | BinOp::Sar if shift.0 => m + 1 + shift.1 / 64,
            BinOp::Shl | BinOp::Sar => m.max(n) + 1,
            _ => return None,
        };
        if room > ROOM {
            return None;
        }
        // (most values have a few digits: no work for a long buffer)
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
            BinOp::Div => {
                divide(x.digits, y.digits, Some(&mut *out), None);
                x.neg != y.neg
            }
            BinOp::Mod => {
                divide(x.digits, y.digits, None, Some(&mut *out));
                x.neg
            }
            _ if shift.0 => left(out, x, shift.1),
            _ => right(out, x, shift.1),
        };
        (neg, &*out)
    };
    Some(finish(rt, neg, out))
}

/// The BigInt of the digits `out` with no zero at the top. GC point.
fn finish(rt: &Runtime, neg: bool, out: &[u64]) -> u64 {
    let n = out.iter().rposition(|&d| d != 0).map_or(0, |i| i + 1);
    alloc_short_slice(rt, neg && n > 0, &out[..n])
}

/// The order of two sizes.
fn order(a: &[u64], b: &[u64]) -> Ordering {
    let top = a.len().cmp(&b.len());
    top.then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

/// The size of `x` plus the one of `y` with the sign `y_neg`: into `out`, returning `(neg, written)`.
/// `out` has room for at least `x.digits.len().max(y.digits.len()) + 1` digits; every element in
/// `out[..written]` is initialized.
fn sum(out: &mut [MaybeUninit<u64>], x: View<'_>, y: View<'_>, y_neg: bool) -> (bool, usize) {
    if x.neg == y_neg {
        let (big, low) = if x.digits.len() >= y.digits.len() {
            (x.digits, y.digits)
        } else {
            (y.digits, x.digits)
        };
        (x.neg, add_limbs(out, big, low))
    } else {
        let (big, low, neg) = if order(x.digits, y.digits).is_lt() {
            (y.digits, x.digits, y_neg)
        } else {
            (x.digits, y.digits, x.neg)
        };
        (neg, sub_limbs(out, big, low))
    }
}

/// Writes `big + low` (`big.len() >= low.len()`) into `out`, returning the number of initialized
/// digits (`big.len()` or `big.len() + 1`).
#[inline(always)]
fn add_limbs(out: &mut [MaybeUninit<u64>], big: &[u64], low: &[u64]) -> usize {
    debug_assert!(big.len() >= low.len() && out.len() > big.len());
    let mut carry = false;
    let (both, rest) = big.split_at(low.len());
    let (out_both, out_tail) = out.split_at_mut(low.len());
    for ((d, &a), &b) in out_both.iter_mut().zip(both).zip(low) {
        let r;
        (r, carry) = a.carrying_add(b, carry);
        d.write(r);
    }
    let (out_rest, out_last) = out_tail.split_at_mut(rest.len());
    for (d, &a) in out_rest.iter_mut().zip(rest) {
        let r;
        (r, carry) = a.carrying_add(0, carry);
        d.write(r);
    }
    if carry {
        out_last[0].write(1);
        big.len() + 1
    } else {
        big.len()
    }
}

/// Writes `big - low` (`big >= low`) into `out`, returning `big.len()` initialized digits.
#[inline(always)]
fn sub_limbs(out: &mut [MaybeUninit<u64>], big: &[u64], low: &[u64]) -> usize {
    debug_assert!(big.len() >= low.len() && out.len() >= big.len());
    let mut borrow = false;
    let (both, rest) = big.split_at(low.len());
    let (out_both, out_tail) = out.split_at_mut(low.len());
    for ((d, &a), &b) in out_both.iter_mut().zip(both).zip(low) {
        let r;
        (r, borrow) = a.borrowing_sub(b, borrow);
        d.write(r);
    }
    for (d, &a) in out_tail[..rest.len()].iter_mut().zip(rest) {
        let r;
        (r, borrow) = a.borrowing_sub(0, borrow);
        d.write(r);
    }
    debug_assert!(!borrow);
    big.len()
}

/// The size of `x` times `y`, digit by digit. `out` has room for at least `x.digits.len() + y.digits.len()`
/// digits. Returns `(neg, written)` with every element of `out[..written]` initialized.
fn product(out: &mut [MaybeUninit<u64>], x: View<'_>, y: View<'_>) -> (bool, usize) {
    let (xs, ys) = if x.digits.len() <= y.digits.len() {
        (x.digits, y.digits)
    } else {
        (y.digits, x.digits)
    };
    if xs.is_empty() {
        return (false, 0);
    }
    let total = xs.len() + ys.len();
    debug_assert!(out.len() >= total);
    let k = ys.len().div_ceil(2);
    if xs.len() > k && k >= 6 {
        mul_karatsuba(&mut out[..total], xs, ys);
    } else {
        mul_schoolbook(&mut out[..total], xs, ys);
    }
    (x.neg != y.neg, total)
}

/// 2-row register-blocked schoolbook multiplication of `xs` and `ys` (`1 <= xs.len() <= ys.len()`,
/// `out.len() == xs.len() + ys.len()`). Initializes every element of `out`.
fn mul_schoolbook(out: &mut [MaybeUninit<u64>], xs: &[u64], ys: &[u64]) {
    let (m, n) = (xs.len(), ys.len());
    debug_assert!(m >= 1 && n >= 1 && out.len() == m + n);
    if m == 1 {
        let a0 = xs[0];
        let mut carry = 0u64;
        for (d, &b) in out[..n].iter_mut().zip(ys) {
            let t = u128::from(a0) * u128::from(b) + u128::from(carry);
            d.write(t as u64);
            carry = (t >> 64) as u64;
        }
        out[n].write(carry);
        return;
    }
    // First 2 rows (`xs[0]`, `xs[1]`) in one pass over `ys` with zero loads from `out` and two
    // independent carry chains (`carry0`, `carry1`), initializing `out[..n + 2]`.
    let (a0, a1) = (xs[0], xs[1]);
    let b0 = ys[0];
    let t0 = u128::from(a0) * u128::from(b0);
    out[0].write(t0 as u64);
    let mut carry0 = (t0 >> 64) as u64;
    let t1 = u128::from(a1) * u128::from(b0);
    let mut prev1 = t1 as u64;
    let mut carry1 = (t1 >> 64) as u64;
    let mut carry_mid = false;
    for (d, &b) in out[1..n].iter_mut().zip(&ys[1..]) {
        let t0 = u128::from(a0) * u128::from(b) + u128::from(carry0);
        carry0 = (t0 >> 64) as u64;
        let sum;
        (sum, carry_mid) = (t0 as u64).carrying_add(prev1, carry_mid);
        d.write(sum);
        let t1 = u128::from(a1) * u128::from(b) + u128::from(carry1);
        prev1 = t1 as u64;
        carry1 = (t1 >> 64) as u64;
    }
    let tail = u128::from(carry0) + u128::from(prev1) + u128::from(carry_mid);
    out[n].write(tail as u64);
    // `carry1 <= u64::MAX - 1` by induction (`(B - 1)^2 + (B - 2) < (B - 1) * B`) and
    // `tail >> 64 <= 1`, so `carry1 + (tail >> 64)` never overflows `u64`.
    out[n + 1].write(carry1 + (tail >> 64) as u64);
    // Remaining pairs of rows: load `ys[j]` and `out[i + j]` once per 2 rows with independent
    // `carry0` and `carry1`, initializing `out[i + n]` and `out[i + n + 1]`.
    let mut i = 2;
    while i + 2 <= m {
        let (a0, a1) = (xs[i], xs[i + 1]);
        // SAFETY: `out[..i + n]` is initialized (the initial 2 rows wrote `out[..n + 2]`, and
        // each prior 2-row pass at `p` initialized `out[p + n]` and `out[p + n + 1]`).
        let row = unsafe { assume_init_slice_mut(&mut out[i..i + n]) };
        let b0 = ys[0];
        let t0 = u128::from(a0) * u128::from(b0) + u128::from(row[0]);
        row[0] = t0 as u64;
        let mut carry0 = (t0 >> 64) as u64;
        let t1 = u128::from(a1) * u128::from(b0);
        let mut prev1 = t1 as u64;
        let mut carry1 = (t1 >> 64) as u64;
        let mut carry_mid = false;
        for (d, &b) in row[1..].iter_mut().zip(&ys[1..]) {
            let t0 = u128::from(a0) * u128::from(b) + u128::from(*d) + u128::from(carry0);
            carry0 = (t0 >> 64) as u64;
            let sum;
            (sum, carry_mid) = (t0 as u64).carrying_add(prev1, carry_mid);
            *d = sum;
            let t1 = u128::from(a1) * u128::from(b) + u128::from(carry1);
            prev1 = t1 as u64;
            carry1 = (t1 >> 64) as u64;
        }
        let tail = u128::from(carry0) + u128::from(prev1) + u128::from(carry_mid);
        out[i + n].write(tail as u64);
        out[i + n + 1].write(carry1 + (tail >> 64) as u64);
        i += 2;
    }
    // Odd last row, if any.
    if i < m {
        let a = xs[i];
        let mut carry = 0u64;
        // SAFETY: as above, `out[..i + n]` is initialized.
        let row = unsafe { assume_init_slice_mut(&mut out[i..i + n]) };
        for (d, &b) in row.iter_mut().zip(ys) {
            let t = u128::from(a) * u128::from(b) + u128::from(*d) + u128::from(carry);
            *d = t as u64;
            carry = (t >> 64) as u64;
        }
        out[i + n].write(carry);
    }
}

/// Computes `dst = lo + hi` (`dst.len() == lo.len() >= hi.len()`) and returns the carry-out bit.
#[inline(always)]
fn add_into_k(dst: &mut [u64], lo: &[u64], hi: &[u64]) -> bool {
    debug_assert!(dst.len() == lo.len() && hi.len() <= lo.len());
    let mut carry = false;
    let (lo_both, lo_rest) = lo.split_at(hi.len());
    let (dst_both, dst_rest) = dst.split_at_mut(hi.len());
    for ((d, &a), &b) in dst_both.iter_mut().zip(lo_both).zip(hi) {
        (*d, carry) = a.carrying_add(b, carry);
    }
    for (d, &a) in dst_rest.iter_mut().zip(lo_rest) {
        (*d, carry) = a.carrying_add(0, carry);
    }
    carry
}

/// 1-level Karatsuba multiplication for `xs.len() <= ys.len() <= MOST` with
/// `k = ys.len().div_ceil(2) >= 6` and `xs.len() > k`. Initializes every element of `out`.
#[inline(never)]
fn mul_karatsuba(out: &mut [MaybeUninit<u64>], xs: &[u64], ys: &[u64]) {
    const MAX_K: usize = MOST.div_ceil(2);
    let (m, n) = (xs.len(), ys.len());
    let total = m + n;
    let k = n.div_ceil(2);
    debug_assert!(m <= n && n <= MOST && m > k && (6..=MAX_K).contains(&k) && out.len() == total);

    let (x0, x1) = xs.split_at(k);
    let (y0, y1) = ys.split_at(k);

    // 1. z0 = x0 * y0 directly into out[..2 * k].
    mul_schoolbook(&mut out[..2 * k], x0, y0);
    // 2. z2 = x1 * y1 directly into out[2 * k..total] (`x1.len() <= y1.len()` since `m <= n`).
    mul_schoolbook(&mut out[2 * k..total], x1, y1);
    // SAFETY: both `out[..2 * k]` and `out[2 * k..total]` were completely initialized above.
    let out = unsafe { assume_init_slice_mut(out) };

    // 3. sx = x0 + x1 (`k` limbs + 1-bit `cx`), sy = y0 + y1 (`k` limbs + 1-bit `cy`).
    let mut sx_buf = [0u64; MAX_K];
    let mut sy_buf = [0u64; MAX_K];
    let sx = &mut sx_buf[..k];
    let sy = &mut sy_buf[..k];
    let cx = add_into_k(sx, x0, x1);
    let cy = add_into_k(sy, y0, y1);

    // 4. (z1[..2 * k], z1_hi) = (x0 + x1) * (y0 + y1).
    let mut z1_buf = [MaybeUninit::<u64>::uninit(); 2 * MAX_K];
    mul_schoolbook(&mut z1_buf[..2 * k], sx, sy);
    // SAFETY: `mul_schoolbook` initialized all `2 * k` elements of `z1_buf[..2 * k]`.
    let z1 = unsafe { assume_init_slice_mut(&mut z1_buf[..2 * k]) };
    let mut z1_hi = 0u64;
    if cx {
        let mut carry = false;
        for (d, &s) in z1[k..2 * k].iter_mut().zip(&*sy) {
            (*d, carry) = d.carrying_add(s, carry);
        }
        z1_hi += u64::from(carry);
    }
    if cy {
        let mut carry = false;
        for (d, &s) in z1[k..2 * k].iter_mut().zip(&*sx) {
            (*d, carry) = d.carrying_add(s, carry);
        }
        z1_hi += u64::from(carry);
    }
    if cx && cy {
        z1_hi += 1;
    }

    // 5. Subtract z0 (`out[..2 * k]`) and z2 (`out[2 * k..total]`) from (z1, z1_hi).
    {
        let mut borrow = false;
        for (d, &v) in z1.iter_mut().zip(&out[..2 * k]) {
            (*d, borrow) = d.borrowing_sub(v, borrow);
        }
        let (h, b) = z1_hi.borrowing_sub(0, borrow);
        debug_assert!(!b);
        z1_hi = h;
    }
    {
        let z2 = &out[2 * k..total];
        let mut borrow = false;
        let (z1_lo, z1_rest) = z1.split_at_mut(z2.len());
        for (d, &v) in z1_lo.iter_mut().zip(z2) {
            (*d, borrow) = d.borrowing_sub(v, borrow);
        }
        for d in z1_rest.iter_mut() {
            (*d, borrow) = d.borrowing_sub(0, borrow);
        }
        let (h, b) = z1_hi.borrowing_sub(0, borrow);
        debug_assert!(!b);
        z1_hi = h;
    }

    // 6. Add (z1[..2 * k], z1_hi) into out[k..total]. Note that when `m == k + 1` and
    // `n == 2 * k - 1`, `total - k == 2 * k` (`mid_hi` is empty) and `z1_hi` is guaranteed 0.
    let mut carry = false;
    let (mid_lo, mid_hi) = out[k..total].split_at_mut(2 * k);
    for (d, &v) in mid_lo.iter_mut().zip(z1.iter()) {
        (*d, carry) = d.carrying_add(v, carry);
    }
    if let Some((first, rest)) = mid_hi.split_first_mut() {
        (*first, carry) = first.carrying_add(z1_hi, carry);
        for d in rest.iter_mut() {
            (*d, carry) = d.carrying_add(0, carry);
        }
    } else {
        debug_assert_eq!(z1_hi, 0);
    }
    debug_assert!(!carry);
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

/// `x | y`, `x ^ y`, or `x & y` into `out`, returning `(neg, written)` with `out[..written]`
/// initialized. `out` has room for at least `x.digits.len().max(y.digits.len()) + 1` digits.
#[inline(always)]
fn bitwise(out: &mut [MaybeUninit<u64>], op: BinOp, x: View<'_>, y: View<'_>) -> (bool, usize) {
    if !x.neg && !y.neg {
        return match op {
            BinOp::BitAnd => {
                let n = x.digits.len().min(y.digits.len());
                for ((d, &a), &b) in out[..n].iter_mut().zip(x.digits).zip(y.digits) {
                    d.write(a & b);
                }
                (false, n)
            }
            BinOp::BitOr => {
                let (big, low) = if x.digits.len() >= y.digits.len() {
                    (x.digits, y.digits)
                } else {
                    (y.digits, x.digits)
                };
                let (out_low, out_rest) = out[..big.len()].split_at_mut(low.len());
                for ((d, &a), &b) in out_low.iter_mut().zip(big).zip(low) {
                    d.write(a | b);
                }
                for (d, &a) in out_rest.iter_mut().zip(&big[low.len()..]) {
                    d.write(a);
                }
                (false, big.len())
            }
            BinOp::BitXor => {
                let (big, low) = if x.digits.len() >= y.digits.len() {
                    (x.digits, y.digits)
                } else {
                    (y.digits, x.digits)
                };
                let (out_low, out_rest) = out[..big.len()].split_at_mut(low.len());
                for ((d, &a), &b) in out_low.iter_mut().zip(big).zip(low) {
                    d.write(a ^ b);
                }
                for (d, &a) in out_rest.iter_mut().zip(&big[low.len()..]) {
                    d.write(a);
                }
                (false, big.len())
            }
            _ => unreachable!(),
        };
    }
    match op {
        BinOp::BitOr => bitwise_signed(out, x, y, |a, b| a | b),
        BinOp::BitXor => bitwise_signed(out, x, y, |a, b| a ^ b),
        BinOp::BitAnd => bitwise_signed(out, x, y, |a, b| a & b),
        _ => unreachable!(),
    }
}

/// `f` of the digits of `x` and `y` in two's complement (when at least one operand is negative).
#[inline(always)]
fn bitwise_signed(
    out: &mut [MaybeUninit<u64>],
    x: View<'_>,
    y: View<'_>,
    f: impl Fn(u64, u64) -> u64,
) -> (bool, usize) {
    let sign = |neg: bool| if neg { u64::MAX } else { 0 };
    let neg = f(sign(x.neg), sign(y.neg)) != 0;
    let n = x.digits.len().max(y.digits.len()) + 1;
    let (mut a, mut b) = (Twos::new(x), Twos::new(y));
    let mut carry = neg;
    for d in &mut out[..n] {
        let mut v = f(a.digit(), b.digit());
        if neg {
            // Back to the size: the complement plus 1.
            (v, carry) = (!v).overflowing_add(u64::from(carry));
        }
        d.write(v);
    }
    (neg, n)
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

/// `OP a`, or `None` for the general operator. GC point: operand view ends before allocating.
#[inline]
pub(super) fn unary(rt: &Runtime, op: UnaryOp, a: u64) -> Option<u64> {
    enum UnaryRes {
        I128(i128),
        Stack(bool, usize),
    }
    let mut out = [MaybeUninit::<u64>::uninit(); MOST + 1];
    let res = {
        let x = view(&a);
        // (the size of `a` is below 2^127: only `Inc` can go past the end)
        let short = narrow(x).and_then(|v| match op {
            UnaryOp::Inc => v.checked_add(1),
            UnaryOp::Dec => Some(v - 1),
            UnaryOp::Negate => Some(-v),
            UnaryOp::BitNot => Some(!v),
        });
        if let Some(n) = short {
            UnaryRes::I128(n)
        } else {
            if x.digits.len() > MOST {
                return None;
            }
            let (neg, written) = match op {
                UnaryOp::Inc => sum(&mut out, x, View::new(false, &[1]), false),
                UnaryOp::Dec => sum(&mut out, x, View::new(false, &[1]), true),
                UnaryOp::Negate => {
                    for (d, &v) in out.iter_mut().zip(x.digits) {
                        d.write(v);
                    }
                    (!x.neg, x.digits.len())
                }
                // -x - 1
                UnaryOp::BitNot => {
                    let (neg, written) = sum(&mut out, x, View::new(false, &[1]), false);
                    (!neg, written)
                }
            };
            UnaryRes::Stack(neg, written)
        }
    };
    match res {
        UnaryRes::I128(n) => Some(from_i128(rt, n)),
        UnaryRes::Stack(neg, written) => {
            // SAFETY: each arm initialized every element of `out[..written]`.
            let digits = unsafe { assume_init_slice(&out[..written]) };
            Some(finish(rt, neg, digits))
        }
    }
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

/// The text of `b` in `radix` if it has up to 2 digits, or up to [`MOST`] in radix 10 or 16.
/// GC point: operand view ends before allocating.
pub(super) fn to_string(rt: &Runtime, b: u64, radix: u32) -> Option<u64> {
    enum StrPlan {
        Zero,
        SingleDigit(u8),
        OneDec(bool, u64),
        DecSmall,
        Hex,
        TwoLimb(bool, [u64; 2]),
    }
    let plan = {
        let x = view(&b);
        if x.digits.is_empty() {
            StrPlan::Zero
        } else if radix == 10 && x.digits.len() <= MOST {
            if let &[a] = x.digits {
                if !x.neg && a < 10 {
                    StrPlan::SingleDigit(b'0' + a as u8)
                } else {
                    StrPlan::OneDec(x.neg, a)
                }
            } else {
                StrPlan::DecSmall
            }
        } else if radix == 16 && x.digits.len() <= MOST {
            StrPlan::Hex
        } else {
            let m = match *x.digits {
                [a] => [a, 0],
                [a, hi] => [a, hi],
                _ => return None,
            };
            StrPlan::TwoLimb(x.neg, m)
        }
    };
    match plan {
        StrPlan::Zero => Some(string::single_char(rt, b'0')),
        StrPlan::SingleDigit(ch) => Some(string::single_char(rt, ch)),
        StrPlan::OneDec(neg, a) => {
            let mut text = [0u8; 21];
            let mut at = text.len();
            write_u64_dec_top(&mut text, &mut at, a);
            if neg {
                at -= 1;
                text[at] = b'-';
            }
            Some(string::new_string_latin1(rt, &text[at..]))
        }
        StrPlan::DecSmall => Some(to_string_dec_small(rt, b)),
        StrPlan::Hex => Some(hex(rt, b)),
        StrPlan::TwoLimb(neg, mut m) => {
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
                let part = PARTS[radix as usize];
                digits_of(part.divide_all(&mut m), radix, width, &mut put);
            }
            digits_of(m[0], radix, 1, &mut put);
            if neg {
                at -= 1;
                text[at] = b'-';
            }
            Some(string::new_string_latin1(rt, &text[at..]))
        }
    }
}

/// The two ASCII decimal digits of each number below 100.
static PAIRS: [[u8; 2]; 100] = {
    let mut t = [[0u8; 2]; 100];
    let mut i = 0;
    while i < 100 {
        t[i] = [b'0' + (i / 10) as u8, b'0' + (i % 10) as u8];
        i += 1;
    }
    t
};

/// `10^19`: the largest power of 10 that fits a `u64` (its top bit is already set: `10^19 > 2^63`).
const TEN19: u64 = 10_000_000_000_000_000_000;
/// `(2^128 - 1) / 10^19 - 2^64`, for Moeller & Granlund algorithm 4 division by `10^19`.
const TEN19_V: u64 = (u128::MAX / TEN19 as u128) as u64;

/// Divides `digits` in place by `10^19` and returns the remainder (`< 10^19`).
#[inline(always)]
fn div_rem_ten19(digits: &mut [u64]) -> u64 {
    let mut rem = 0u64;
    for d in digits.iter_mut().rev() {
        let low = *d;
        let q = (u128::from(TEN19_V) * u128::from(rem))
            .wrapping_add((u128::from(rem) << 64) | u128::from(low));
        let mut q1 = ((q >> 64) as u64).wrapping_add(1);
        let mut r = low.wrapping_sub(q1.wrapping_mul(TEN19));
        if r > q as u64 {
            q1 = q1.wrapping_sub(1);
            r = r.wrapping_add(TEN19);
        }
        if r >= TEN19 {
            q1 = q1.wrapping_add(1);
            r -= TEN19;
        }
        *d = q1;
        rem = r;
    }
    rem
}

/// Formats `v < 10^8` as 8 zero-padded ASCII decimal digits.
#[inline(always)]
fn eight_digits(v: u32) -> [u8; 8] {
    let top4 = v / 10_000;
    let bot4 = v % 10_000;
    let p0 = PAIRS[(top4 / 100) as usize];
    let p1 = PAIRS[(top4 % 100) as usize];
    let p2 = PAIRS[(bot4 / 100) as usize];
    let p3 = PAIRS[(bot4 % 100) as usize];
    [p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]]
}

/// Writes `v < 10^19` as 19 zero-padded ASCII decimal digits into `dst`.
#[inline(always)]
fn write_u64_dec_19(dst: &mut [u8; 19], v: u64) {
    debug_assert!(v < TEN19);
    let lo = (v % 100_000_000) as u32;
    let q1 = v / 100_000_000;
    let mid = (q1 % 100_000_000) as u32;
    let hi = (q1 / 100_000_000) as u32;
    dst[0] = b'0' + (hi / 100) as u8;
    dst[1..3].copy_from_slice(&PAIRS[(hi % 100) as usize]);
    dst[3..11].copy_from_slice(&eight_digits(mid));
    dst[11..19].copy_from_slice(&eight_digits(lo));
}

/// Writes the decimal digits of `v` (no leading zeros, `"0"` for 0) immediately before `*at` in
/// `buf`, updating `*at` to the index of the first digit written.
#[inline(always)]
fn write_u64_dec_top(buf: &mut [u8], at: &mut usize, mut v: u64) {
    let mut pos = *at;
    while v > u64::from(u32::MAX) {
        let low = (v % 100_000_000) as u32;
        v /= 100_000_000;
        pos -= 8;
        buf[pos..pos + 8].copy_from_slice(&eight_digits(low));
    }
    let mut v = v as u32;
    while v >= 100 {
        pos -= 2;
        let p = (v % 100) as usize;
        v /= 100;
        buf[pos..pos + 2].copy_from_slice(&PAIRS[p]);
    }
    if v >= 10 {
        pos -= 2;
        buf[pos..pos + 2].copy_from_slice(&PAIRS[v as usize]);
    } else {
        pos -= 1;
        buf[pos] = b'0' + v as u8;
    }
    *at = pos;
}

/// Decimal `toString` for `b` with `2..=MOST` limbs. GC point: operand view ends before
/// allocating.
fn to_string_dec_small(rt: &Runtime, b: u64) -> u64 {
    let mut limbs = [0u64; MOST];
    let (neg, mut len) = {
        let x = view(&b);
        let len = x.digits.len();
        limbs[..len].copy_from_slice(x.digits);
        (x.neg, len)
    };
    // Max 31 limbs = 1984 bits <= 598 decimal digits + 1 sign byte = 599 <= 608.
    let mut text = [0u8; 608];
    let mut at = text.len();
    while len > 1 {
        let rem = div_rem_ten19(&mut limbs[..len]);
        while len > 0 && limbs[len - 1] == 0 {
            len -= 1;
        }
        at -= 19;
        let chunk =
            <&mut [u8; 19]>::try_from(&mut text[at..at + 19]).expect("19-byte decimal chunk");
        write_u64_dec_19(chunk, rem);
    }
    if len == 1 && limbs[0] != 0 {
        write_u64_dec_top(&mut text, &mut at, limbs[0]);
    } else {
        while at + 1 < text.len() && text[at] == b'0' {
            at += 1;
        }
    }
    if neg {
        at -= 1;
        text[at] = b'-';
    }
    string::new_string_latin1(rt, &text[at..])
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

/// Gives `put` the digits of `n` in `radix` from the last one on, at least `width` of them.
#[inline(always)]
fn digits_of(n: u64, radix: u32, width: u32, put: &mut impl FnMut(u64)) {
    let r = u64::from(radix);
    if radix.is_power_of_two() {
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

/// Result of [`parse`] before allocating the BIGINT cell (so no string view crosses a GC point).
enum Parsed {
    One(u64),
    Two(u128),
    Many(usize),
}

/// StringToBigInt (§7.1.14) of a flat text of 1 to [`MOST_DECIMAL`] decimal digits and nothing else. GC point.
pub(super) fn parse(rt: &Runtime, s: u64) -> Option<u64> {
    if !string::is_flat(s) {
        return None;
    }
    let mut out = [MaybeUninit::<u64>::uninit(); MOST];
    let parsed = string::with_text(s, |t| {
        let string::JsStr::Latin1(text) = t else {
            return None;
        };
        let len = text.len();
        if len == 0 {
            return None;
        }
        if len <= 19 {
            return parse_decimal_chunk(text).map(Parsed::One);
        }
        if len <= 38 {
            let (high, low) = text.split_at(len - 19);
            let hi = parse_decimal_chunk(high)?;
            let lo = parse_decimal_chunk(low)?;
            return Some(Parsed::Two(
                u128::from(hi) * u128::from(TEN19) + u128::from(lo),
            ));
        }
        if len > MOST_DECIMAL {
            return None;
        }
        parse_many(text, &mut out).map(Parsed::Many)
    })?;
    Some(match parsed {
        Parsed::One(0) => alloc_zero(rt),
        Parsed::One(v) => alloc_one(rt, false, v),
        Parsed::Two(v) => magnitude(rt, false, v),
        Parsed::Many(n) => {
            // SAFETY: `parse_many` initialized every element of `out[..n]`.
            let digits = unsafe { assume_init_slice(&out[..n]) };
            finish(rt, false, digits)
        }
    })
}

/// Validates and parses 8 ASCII decimal digits with SWAR (no cross-lane carry or borrow).
#[inline(always)]
fn parse_8_digits(chunk: &[u8; 8]) -> Option<u64> {
    let v = u64::from_le_bytes(*chunk);
    let a = v.wrapping_add(0x4646_4646_4646_4646);
    let s = (v | 0x8080_8080_8080_8080).wrapping_sub(0x3030_3030_3030_3030);
    if ((v | a | !s) & 0x8080_8080_8080_8080) != 0 {
        return None;
    }
    let d = v - 0x3030_3030_3030_3030;
    let d = (d * 10 + (d >> 8)) & 0x00FF_00FF_00FF_00FF;
    let d = (d * 100 + (d >> 16)) & 0x0000_FFFF_0000_FFFF;
    let d = (d * 10_000 + (d >> 32)) & 0x0000_0000_FFFF_FFFF;
    Some(d)
}

/// Validates and parses up to 19 ASCII decimal digits in a single pass.
#[inline(always)]
fn parse_decimal_chunk(mut chunk: &[u8]) -> Option<u64> {
    debug_assert!(chunk.len() <= 19);
    let mut acc = 0u64;
    while let Some((head, tail)) = chunk.split_first_chunk::<8>() {
        let d = parse_8_digits(head)?;
        acc = acc * 100_000_000 + d;
        chunk = tail;
    }
    for &b in chunk {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        acc = acc * 10 + u64::from(d);
    }
    Some(acc)
}

/// Parses `39..=MOST_DECIMAL` ASCII decimal digits into `out`, returning the number of initialized
/// limbs (`1..=MOST`), or `None` if any byte is not an ASCII digit.
fn parse_many(text: &[u8], out: &mut [MaybeUninit<u64>; MOST]) -> Option<usize> {
    let rem = text.len() % 19;
    let first_len = if rem == 0 { 19 } else { rem };
    let (first, rest) = text.split_at(first_len);
    out[0].write(parse_decimal_chunk(first)?);
    let mut n = 1usize;
    let (chunks, tail) = rest.as_chunks::<19>();
    debug_assert!(tail.is_empty());
    for next in chunks {
        let mut carry = parse_decimal_chunk(next)?;
        // SAFETY: `out[..n]` is initialized (`out[0]` above, and `out[n]` below before `n += 1`).
        let limbs = unsafe { assume_init_slice_mut(&mut out[..n]) };
        for d in limbs {
            let t = u128::from(*d) * u128::from(TEN19) + u128::from(carry);
            *d = t as u64;
            carry = (t >> 64) as u64;
        }
        if carry != 0 {
            out[n].write(carry);
            n += 1;
        }
    }
    Some(n)
}
