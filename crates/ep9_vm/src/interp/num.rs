//! The number operators of T0 on x86-64: the fast bodies of the binary, unary and relational
//! operators (`ops.rs` has the forms of the other targets, with the same results and records).
//!
//! | Rule | Why |
//! |---|---|
//! | The tag `-2^49` is in one register ([`Tag`]). An int32 word is a word at or above it; the bits of a double are the word plus the tag; a double word is the bits minus the tag | A handler has 5 free registers (H15). With known constants LLVM keeps the tag, the tag less 1 and the offset in 3 of them, and then saves a register on entry |
//! | An int32 operand becomes a double by `ep9_value::int32_to_double` | `cvtsi2sd` waits for the last writer of its register, often in the handler before |
//! | A double result asks "is it an int32?" by `ep9_value::double_to_int32` | Two conversions inside the vector registers and one compare of bits, the same way for every double: no jump that depends on its low bits |
//! | A bit operator reads an int32 operand as it is | `x \| 0` with a double `x` converted the 0 to a double and back |
//! | The arm of an int32 pair comes first, the others are marked cold | Loops of int32 run through it with no jump taken: with the arm behind a jump they took up to 20% more time |
//! | An operand that is no number leaves at once | With the two tests of a pair joined, each one becomes a byte in a register |

use super::ops::{Rel, int32_mul, int32s};
use super::tag::Tag;
use super::{Flow, St};
use crate::conv::BinOp;
use crate::frame::{FALSE, TRUE};
use crate::interp::dsl::FSlot;
use crate::profile::{self, Rec};
use ep9_value::{Value, double_to_int32, int32_to_double, uint32_to_double};

/// The words of doubles that a handler makes without a computation.
const NAN: u64 = Value::double(f64::NAN).to_bits();
const MINUS_ZERO: u64 = Value::double(-0.0).to_bits();
const TWO_31: u64 = Value::double(2_147_483_648.0).to_bits();
const BELOW_INT32: u64 = Value::double(-2_147_483_649.0).to_bits();

/// The words of numbers, with the tag in a register.
#[derive(Clone, Copy)]
struct Num(u64);

impl Num {
    #[inline(always)]
    fn new() -> Num {
        Num(Tag::new().0)
    }

    /// Every int32 word is at or above the tag, and nothing else is.
    #[inline(always)]
    fn is_int32(self, v: u64) -> bool {
        v >= self.0
    }

    /// The double of a double word: `None` for a word that is no number. `v` is no int32 word.
    #[inline(always)]
    fn double(self, v: u64) -> Option<f64> {
        (v & self.0 != 0).then(|| f64::from_bits(v.wrapping_add(self.0)))
    }

    /// The double of an operand of a pair that is no int32 pair, if it is a number. Most often both are
    /// doubles, so that way has no jump and an int32 is converted aside. One operand after the
    /// other: a function that gives both makes LLVM join the ways of the pair in general registers,
    /// and a converted int32 then goes there and back.
    #[inline(always)]
    fn of_mixed_pair(self, v: u64) -> Option<f64> {
        if self.is_int32(v) {
            core::hint::cold_path();
            return Some(int32_to_double(v as i32));
        }
        self.double(v)
    }

    /// ToInt32 (§7.1.6) of the number in `v`. `None` (the cold path) for another value and for a
    /// double that `cvttsd2si` cannot make an int64: 2^63 and above, an infinity, a NaN (it gives
    /// `i64::MIN` for them, and for -2^63 too).
    #[inline(always)]
    fn low32(self, v: u64) -> Option<i32> {
        use core::arch::x86_64::{_mm_cvttsd_si64, _mm_set_sd};
        if self.is_int32(v) {
            return Some(v as i32);
        }
        let d = self.double(v)?;
        // SAFETY: `cvttsd2si` and `movsd` are SSE2, which every x86-64 CPU has.
        let n = unsafe { _mm_cvttsd_si64(_mm_set_sd(d)) };
        (n != i64::MIN).then_some(n as i32)
    }

    #[inline(always)]
    fn of_int32(self, i: i32) -> u64 {
        self.0.wrapping_add(u64::from(i as u32))
    }

    /// The word of a double that is no int32 and no NaN.
    #[inline(always)]
    fn of_plain(self, d: f64) -> u64 {
        debug_assert!(!d.is_nan() && double_to_int32(d).is_none());
        d.to_bits().wrapping_sub(self.0)
    }

    /// The word of a double that is no int32: a NaN gets its one form.
    #[inline(always)]
    fn of_double(self, d: f64) -> u64 {
        if d.is_nan() {
            core::hint::cold_path();
            return NAN;
        }
        self.of_plain(d)
    }

    /// The word of the number `d` (`ep9_value::number_bits`).
    #[inline(always)]
    fn of_number(self, d: f64) -> u64 {
        match double_to_int32(d) {
            Some(i) => self.of_int32(i),
            None => self.of_double(d),
        }
    }
}

/// The right operand of a binary operator: a word, or the constant of a `*Smi` opcode.
#[derive(Clone, Copy)]
enum Right {
    Word(u64),
    Int(i32),
}

impl Right {
    /// True if `l` and the right operand are int32s. One test for a pair of words: the AND of two
    /// words is at or above the tag exactly when both are.
    #[inline(always)]
    fn both_int32(self, k: Num, l: u64) -> bool {
        match self {
            Right::Word(r) => k.is_int32(l & r),
            Right::Int(_) => k.is_int32(l),
        }
    }

    /// The int32 of the right operand, which is one.
    #[inline(always)]
    fn int32(self) -> i32 {
        match self {
            Right::Word(r) => r as i32,
            Right::Int(i) => i,
        }
    }

    /// The right operand as a double, for a pair that is no int32 pair ([`Num::of_mixed_pair`]).
    #[inline(always)]
    fn of_mixed_pair(self, k: Num) -> Option<f64> {
        match self {
            Right::Word(r) => k.of_mixed_pair(r),
            Right::Int(i) => Some(int32_to_double(i)),
        }
    }

    #[inline(always)]
    fn low32(self, k: Num) -> Option<i32> {
        match self {
            Right::Word(r) => k.low32(r),
            Right::Int(i) => Some(i),
        }
    }
}

/// The fast body of the binary operators. The records are those of `ops.rs`: none for an int32 pair
/// with an int32 result, `INT32_OVERFLOW` for an int32 pair with another result, `NUMBER_PAIR` for
/// any other pair of numbers.
#[inline(always)]
pub(super) fn binop_fast(st: &mut St<'_>, s: FSlot, op: BinOp, l: u64, r: u64) -> Flow {
    binop(st, s, op, l, Right::Word(r))
}

/// [`binop_fast`] with the constant of a `*Smi` opcode on the right.
#[inline(always)]
pub(super) fn binop_smi_fast(st: &mut St<'_>, s: FSlot, op: BinOp, l: u64, r: i32) -> Flow {
    binop(st, s, op, l, Right::Int(r))
}

#[inline(always)]
fn binop(st: &mut St<'_>, s: FSlot, op: BinOp, l: u64, r: Right) -> Flow {
    let k = Num::new();
    if r.both_int32(k, l) {
        let (a, b) = (l as i32, r.int32());
        if matches!(op, BinOp::Div) {
            let d = int32_to_double(a) / int32_to_double(b);
            if let Some(i) = double_to_int32(d) {
                st.acc = k.of_int32(i);
                return Flow::Next;
            }
            st.acc = k.of_double(d);
            return Flow::Record(Rec::new(s, profile::INT32_OVERFLOW));
        }
        let exact = match op {
            BinOp::Add => a.checked_add(b),
            BinOp::Sub => a.checked_sub(b),
            BinOp::Mul => int32_mul(a, b),
            // Same sign as the dividend in Rust and JS; a >= 0 avoids -0 and overflow.
            BinOp::Mod => (a >= 0 && b != 0).then(|| a % b),
            BinOp::Div | BinOp::Exp => None,
            _ => Some(int32_bits_op(op, a, b)),
        };
        if let Some(i) = exact {
            if matches!(op, BinOp::Shr) && i < 0 {
                st.acc = k.of_plain(uint32_to_double(i as u32));
                return Flow::Record(Rec::new(s, profile::INT32_OVERFLOW));
            }
            st.acc = k.of_int32(i);
            return Flow::Next;
        }
        if matches!(op, BinOp::Mod | BinOp::Exp) {
            return Flow::Cold;
        }
        // The exact result rounded once: the JS result (§6.1.6.1.4, §6.1.6.1.7, §6.1.6.1.8). It is
        // outside int32, or it is the -0 of a product.
        core::hint::cold_path();
        let d = double_op(op, int32_to_double(a), int32_to_double(b));
        st.acc = k.of_plain(d);
        return Flow::Record(Rec::new(s, profile::INT32_OVERFLOW));
    }
    // Not rare; but so an int32 pair runs straight through its handler, with no jump taken. (The
    // hint is lost if the test above makes an `Option` first.)
    core::hint::cold_path();
    if matches!(op, BinOp::Mod | BinOp::Exp) {
        return Flow::Cold;
    }
    if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) {
        let Some(x) = k.of_mixed_pair(l) else {
            return Flow::Cold;
        };
        let Some(y) = r.of_mixed_pair(k) else {
            return Flow::Cold;
        };
        st.acc = k.of_number(double_op(op, x, y));
        return Flow::Record(Rec::new(s, profile::NUMBER_PAIR));
    }
    let Some(a) = k.low32(l) else {
        return Flow::Cold;
    };
    let Some(b) = r.low32(k) else {
        return Flow::Cold;
    };
    let i = int32_bits_op(op, a, b);
    st.acc = if matches!(op, BinOp::Shr) && i < 0 {
        k.of_plain(uint32_to_double(i as u32))
    } else {
        k.of_int32(i)
    };
    Flow::Record(Rec::new(s, profile::NUMBER_PAIR))
}

/// `+`, `-`, `*` and `/` of doubles.
#[inline(always)]
fn double_op(op: BinOp, x: f64, y: f64) -> f64 {
    match op {
        BinOp::Add => x + y,
        BinOp::Sub => x - y,
        BinOp::Mul => x * y,
        _ => x / y,
    }
}

/// The bit operators and shifts of two int32s (§6.1.6.1.9 to §6.1.6.1.19). `>>>` gives the bits of
/// its uint32.
#[inline(always)]
fn int32_bits_op(op: BinOp, a: i32, b: i32) -> i32 {
    match op {
        BinOp::BitOr => a | b,
        BinOp::BitXor => a ^ b,
        BinOp::BitAnd => a & b,
        BinOp::Shl => a.wrapping_shl(b as u32 & 31),
        BinOp::Sar => a >> (b as u32 & 31),
        _ => ((a as u32) >> (b as u32 & 31)) as i32,
    }
}

/// `++`.
#[inline(always)]
pub(super) fn inc_fast(st: &mut St<'_>, s: FSlot) -> Flow {
    step_fast(st, s, 1)
}

/// `--`.
#[inline(always)]
pub(super) fn dec_fast(st: &mut St<'_>, s: FSlot) -> Flow {
    step_fast(st, s, -1)
}

/// `++` (`by` is 1) and `--` (-1).
#[inline(always)]
fn step_fast(st: &mut St<'_>, s: FSlot, by: i32) -> Flow {
    let (k, v) = (Num::new(), st.acc);
    if k.is_int32(v) {
        if let Some(n) = (v as i32).checked_add(by) {
            st.acc = k.of_int32(n);
            return Flow::Next;
        }
        core::hint::cold_path();
        st.acc = if by > 0 { TWO_31 } else { BELOW_INT32 };
        return Flow::Record(Rec::new(s, profile::INT32_OVERFLOW));
    }
    core::hint::cold_path();
    match k.double(v) {
        Some(x) => {
            st.acc = k.of_number(x + f64::from(by));
            Flow::Record(Rec::new(s, profile::NUMBER_OPERAND))
        }
        None => Flow::Cold,
    }
}

/// Unary `-`.
#[inline(always)]
pub(super) fn negate_fast(st: &mut St<'_>, s: FSlot) -> Flow {
    let (k, v) = (Num::new(), st.acc);
    if k.is_int32(v) {
        let i = v as i32;
        // 0 gives -0 and -2^31 gives 2^31, both doubles. Every other int32 stays an int32.
        st.acc = if i & i32::MAX != 0 {
            k.of_int32(i.wrapping_neg())
        } else if i == 0 {
            MINUS_ZERO
        } else {
            TWO_31
        };
        return Flow::Next;
    }
    core::hint::cold_path();
    match k.double(v) {
        Some(x) => {
            st.acc = k.of_number(-x);
            Flow::Record(Rec::new(s, profile::NUMBER_OPERAND))
        }
        None => Flow::Cold,
    }
}

/// `~`.
#[inline(always)]
pub(super) fn bitwise_not_fast(st: &mut St<'_>, s: FSlot) -> Flow {
    let (k, v) = (Num::new(), st.acc);
    if k.is_int32(v) {
        st.acc = k.of_int32(!(v as i32));
        return Flow::Next;
    }
    core::hint::cold_path();
    match k.low32(v) {
        Some(i) => {
            st.acc = k.of_int32(!i);
            Flow::Record(Rec::new(s, profile::NUMBER_OPERAND))
        }
        None => Flow::Cold,
    }
}

/// The relational operators: an int32 pair is implicit; another number pair records
/// `CompareHint::NUMBER`.
#[inline(always)]
pub(super) fn relational_fast(st: &mut St<'_>, s: FSlot, l: u64, r: u64, op: Rel) -> Flow {
    let of = |b: bool| if b { TRUE } else { FALSE };
    // The test of `dsl::int_branch`, which runs before this body, in the same form: so one test
    // answers for both. With the tag in a register LLVM makes a second one.
    if int32s(l, r) {
        st.acc = of(op.int(l as i32, r as i32));
        return Flow::Next;
    }
    core::hint::cold_path();
    let k = Num::new();
    let Some(x) = k.of_mixed_pair(l) else {
        return Flow::Cold;
    };
    let Some(y) = k.of_mixed_pair(r) else {
        return Flow::Cold;
    };
    st.acc = of(op.num(x, y));
    Flow::Record(Rec::new(s, profile::NUMBER_COMPARE))
}
