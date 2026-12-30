// Copyright 2011 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-interpreter.cc (RawMatch, MatchInternal,
// InterpreterRegisters, CheckSpecialClassRanges, BackRefMatchesNoCase, Load2Characters,
// Load4Characters, CheckBitInTable, IndexIsInBounds) and src/regexp/regexp-macro-assembler.cc
// (CaseInsensitiveCompareNonUnicode, CaseInsensitiveCompareUnicode) at
// 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The RX1 interpreter (port step 5): it runs the bytecode of a [`Code`] on a subject (V8
//! `IrregexpInterpreter::MatchInternal` and `RawMatch`).
//!
//! ```text
//! decode (decode.rs, once per code): the bytes -> a list of steps with their operands in place
//! registers: all -1; backtrack stack: empty; position = start;
//!   current character = the unit before the start ('\n' at 0)
//! poll once, then loop: one match on the step at pc
//!   the handler does the bytecode: pc moves to the next step or to a jump target
//!   Succeed -> Match (registers 0 .. 2 * (captures + 1) hold the spans)
//!   Fail -> NoMatch; a push past the stack cap -> StackOverflow; poll true -> Interrupted
//! ```
//!
//! [`run`] is generic over the subject unit ([`Char`]): one copy for one-byte code on Latin-1
//! subjects, one for two-byte code on UTF-16 subjects, as V8's `RawMatch<Char>`.
//!
//! The poll rule (RX0's rule: an interrupt ends an exec within one interval): one poll at the
//! entry; one tick per `Backtrack` (where V8 checks interrupts) and per jump to a lower
//! offset (a loop that never backtracks); a poll every [`POLL_INTERVAL`] ticks. A `SkipUntil*`
//! scan polls once per [`SCAN_POLL_UNITS`] units it reads. No backtrack budget: JavaScript has
//! no backtrack limit, so V8's `backtrack_limit` is not ported.
//!
//! Registers and positions are `i32`, as V8's. The subject is shorter than `i32::MAX` units;
//! position sums use wrapping (V8's release) or `i64` arithmetic, so a debug build never
//! panics on an overflow that a release build would pass. The code must have passed
//! [`verify()`]: then the decode reads whole bytecodes and each register exists. A fact the
//! check cannot see (the stack balance, the place an unchecked load reads) stays a code
//! generator fact; a slice read out of range panics (V8 `SBXCHECK`), it never reads memory
//! outside the subject.
//!
//! A program that runs often gets another form, with threaded dispatch: `fused`.

pub(crate) mod decode;
pub(crate) mod fused;
pub mod native;
pub(crate) mod skip;
pub(crate) mod stack;
pub(crate) mod verify;

pub use stack::{BacktrackStack, KEEP_BYTES, MAX_ENTRIES};
pub use verify::{Bad, verify};

use crate::bytecode::{BIT_TABLE_BYTES, Code, StandardCharacterSet};
use crate::memory::with_arena;
use crate::simd::scan::UnitSet;
use crate::special_case::{self, Mode};
use decode::{Case, Masked, Masked3, Op, Ops, Scan, Until};
use skip::Sets;

/// The ticks (backtracks and jumps to a lower offset) between two polls: the value of
/// RX0's `POLL_INTERVAL`.
pub const POLL_INTERVAL: u32 = 1024;

/// The units a `SkipUntil*` scan reads between two polls.
pub const SCAN_POLL_UNITS: u32 = 65_536;

/// How a run (or an exec of [`crate::Regex`]) ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// A match: the spans are in the capture registers.
    Match,
    /// No match from the start on.
    NoMatch,
    /// The poll returned true (the VM has an interrupt). The registers are unspecified.
    Interrupted,
    /// The backtrack stack reached its cap (V8 throws `isolate->StackOverflow()`, a
    /// `RangeError: Maximum call stack size exceeded`).
    StackOverflow,
    /// The code for this subject form could not be made ([`crate::Regex`] only; [`run`]
    /// never returns it): V8's `RegExpTooBig` at the first exec of the form, a SyntaxError
    /// "Regular expression too large".
    TooLarge,
}

/// The caps of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most backtrack stack entries ([`MAX_ENTRIES`] by default).
    pub stack_entries: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            stack_entries: MAX_ENTRIES,
        }
    }
}

mod private {
    use crate::bytecode::BIT_TABLE_BYTES;
    use crate::simd::scan;

    pub trait Sealed: Sized {
        fn find_char(hay: &[Self], ch: u32) -> Option<usize>;
        fn find_char_and(hay: &[Self], ch: u32, mask: u32) -> Option<usize>;
        fn find_char_or_char(hay: &[Self], ch1: u32, ch2: u32) -> Option<usize>;
        fn find_bit_in_table(hay: &[Self], table: &[u8; BIT_TABLE_BYTES]) -> Option<usize>;
        fn find_gt_or_not_bit_in_table(
            hay: &[Self],
            limit: u32,
            table: &[u8; BIT_TABLE_BYTES],
        ) -> Option<usize>;
        fn find_pair(hay: &[Self], gap: usize, a: Self, b: Self) -> Option<usize>;
        fn find_in_set(hay: &[Self], set: &scan::UnitSet) -> Option<usize>;
        fn find_in_sets(
            at_a: &[Self],
            at_b: &[Self],
            a: &scan::UnitSet,
            b: &scan::UnitSet,
        ) -> Option<usize>;
    }

    impl Sealed for u8 {
        #[inline(always)]
        fn find_char(hay: &[u8], ch: u32) -> Option<usize> {
            scan::find_char_u8(hay, ch)
        }
        #[inline(always)]
        fn find_char_and(hay: &[u8], ch: u32, mask: u32) -> Option<usize> {
            scan::find_char_and_u8(hay, ch, mask)
        }
        #[inline(always)]
        fn find_char_or_char(hay: &[u8], ch1: u32, ch2: u32) -> Option<usize> {
            scan::find_char_or_char_u8(hay, ch1, ch2)
        }
        #[inline(always)]
        fn find_bit_in_table(hay: &[u8], table: &[u8; BIT_TABLE_BYTES]) -> Option<usize> {
            scan::find_bit_in_table_u8(hay, table)
        }
        #[inline(always)]
        fn find_gt_or_not_bit_in_table(
            hay: &[u8],
            limit: u32,
            table: &[u8; BIT_TABLE_BYTES],
        ) -> Option<usize> {
            scan::find_gt_or_not_bit_in_table_u8(hay, limit, table)
        }
        #[inline(always)]
        fn find_pair(hay: &[u8], gap: usize, a: u8, b: u8) -> Option<usize> {
            scan::find_pair_u8(hay, gap, a, b)
        }
        #[inline(always)]
        fn find_in_set(hay: &[u8], set: &scan::UnitSet) -> Option<usize> {
            scan::find_in_set_u8(hay, set)
        }
        #[inline(always)]
        fn find_in_sets(
            at_a: &[u8],
            at_b: &[u8],
            a: &scan::UnitSet,
            b: &scan::UnitSet,
        ) -> Option<usize> {
            scan::find_in_sets_u8(at_a, at_b, a, b)
        }
    }

    impl Sealed for u16 {
        #[inline(always)]
        fn find_char(hay: &[u16], ch: u32) -> Option<usize> {
            scan::find_char_u16(hay, ch)
        }
        #[inline(always)]
        fn find_char_and(hay: &[u16], ch: u32, mask: u32) -> Option<usize> {
            scan::find_char_and_u16(hay, ch, mask)
        }
        #[inline(always)]
        fn find_char_or_char(hay: &[u16], ch1: u32, ch2: u32) -> Option<usize> {
            scan::find_char_or_char_u16(hay, ch1, ch2)
        }
        #[inline(always)]
        fn find_bit_in_table(hay: &[u16], table: &[u8; BIT_TABLE_BYTES]) -> Option<usize> {
            scan::find_bit_in_table_u16(hay, table)
        }
        #[inline(always)]
        fn find_gt_or_not_bit_in_table(
            hay: &[u16],
            limit: u32,
            table: &[u8; BIT_TABLE_BYTES],
        ) -> Option<usize> {
            scan::find_gt_or_not_bit_in_table_u16(hay, limit, table)
        }
        #[inline(always)]
        fn find_pair(hay: &[u16], gap: usize, a: u16, b: u16) -> Option<usize> {
            scan::find_pair_u16(hay, gap, a, b)
        }
        #[inline(always)]
        fn find_in_set(hay: &[u16], set: &scan::UnitSet) -> Option<usize> {
            scan::find_in_set_u16(hay, set)
        }
        #[inline(always)]
        fn find_in_sets(
            at_a: &[u16],
            at_b: &[u16],
            a: &scan::UnitSet,
            b: &scan::UnitSet,
        ) -> Option<usize> {
            scan::find_in_sets_u16(at_a, at_b, a, b)
        }
    }
}

/// A subject unit: `u8` (Latin-1, one-byte code) or `u16` (UTF-16, two-byte code).
pub trait Char: Copy + Eq + private::Sealed + 'static {
    /// True for `u8`.
    const ONE_BYTE: bool;
    /// V8 `BitsPerChar<Char>()`.
    const BITS: u32;
    /// The unit value.
    fn value(self) -> u32;
    /// Two units as one word, the first one lowest (V8 `Load2Characters`).
    fn word2(units: &[Self; 2]) -> u32;
    /// Four units as one word (one-byte only, V8 `Load4Characters`).
    fn word4(units: &[Self; 4]) -> u32;
}

impl Char for u8 {
    const ONE_BYTE: bool = true;
    const BITS: u32 = 8;
    #[inline(always)]
    fn value(self) -> u32 {
        u32::from(self)
    }
    #[inline(always)]
    fn word2(units: &[u8; 2]) -> u32 {
        u32::from(u16::from_le_bytes(*units))
    }
    #[inline(always)]
    fn word4(units: &[u8; 4]) -> u32 {
        u32::from_le_bytes(*units)
    }
}

impl Char for u16 {
    const ONE_BYTE: bool = false;
    const BITS: u32 = 16;
    #[inline(always)]
    fn value(self) -> u32 {
        u32::from(self)
    }
    #[inline(always)]
    fn word2(units: &[u16; 2]) -> u32 {
        u32::from(units[0]) | (u32::from(units[1]) << 16)
    }
    fn word4(_: &[u16; 4]) -> u32 {
        unreachable!("4 characters only one-byte")
    }
}

/// True when the reader `$rd` reads operands of type `$ty` (the size and the sign).
macro_rules! reads {
    (rd_u8, $ty:expr) => {
        matches!(
            $ty,
            OperandType::StackCheckFlag | OperandType::StandardCharacterSet
        )
    };
    (rd_i16, $ty:expr) => {
        matches!($ty, OperandType::Int16 | OperandType::Offset)
    };
    (rd_u16, $ty:expr) => {
        matches!($ty, OperandType::Char | OperandType::Register)
    };
    (rd_i32, $ty:expr) => {
        matches!($ty, OperandType::Int32 | OperandType::BoundsCheckOffset)
    };
    (rd_u32, $ty:expr) => {
        matches!($ty, OperandType::Uint32 | OperandType::JumpTarget)
    };
    (rd_table, $ty:expr) => {
        matches!($ty, OperandType::BitTable)
    };
}
pub(crate) use reads;

// ---- subject reads -----------------------------------------------------------------------

/// The unit at `index` (a negative index wraps to a huge one and panics, as any read outside
/// the subject).
#[inline(always)]
fn at<C: Char>(s: &[C], index: i32) -> u32 {
    s[index as usize].value()
}

/// The `N` units at `index`, if all are in the subject (a negative index wraps to a huge one).
#[inline(always)]
fn units<C: Char, const N: usize>(s: &[C], index: i32) -> Option<&[C; N]> {
    s.get(index as usize..)?.first_chunk::<N>()
}

/// V8 `Load2Characters`.
#[inline(always)]
fn load2<C: Char>(s: &[C], index: i32) -> u32 {
    C::word2(units(s, index).expect("2 units in the subject"))
}

/// V8 `Load4Characters` (one-byte only; [`verify()`] refuses it in two-byte code).
#[inline(always)]
fn load4<C: Char>(s: &[C], index: i32) -> u32 {
    C::word4(units(s, index).expect("4 units in the subject"))
}

/// Outcome of a bounds-hoisted chunked `SkipUntil*` scan.
enum ScanOutcome {
    /// Matched after `advance` position units, loading `unit` into `current_char`.
    Match(i32, u32),
    /// Exhausted all steps (>= 1) without match, advancing `advance` position units and loading
    /// the last read `unit` into `current_char`.
    NoMatch(i32, u32),
    /// `poll()` returned true after a full `SCAN_POLL_UNITS` chunk without match.
    Interrupted,
}

/// Checks whether a forward 1-unit `SkipUntil*` scan from `current` stays strictly within
/// `subject[0..length]` without wrapping `i32` (`steps >= 1`, `0 <= current <= end_cur <= length`,
/// and `0 <= read_start < read_start + steps <= length`). Returns `Some((read_start, steps))`
/// when safe for contiguous SIMD scanning, or `None` to fall back to the scalar loop.
#[inline(always)]
fn fast_scan_range(
    current: i32,
    cp_offset: i32,
    advance_by: i32,
    bounds: i32,
    length: i32,
) -> Option<(usize, usize)> {
    if advance_by != 1 {
        return None;
    }
    let len = i64::from(length);
    let cur = i64::from(current);
    let b = cur + i64::from(bounds);
    if b < 0 || b >= len {
        return None;
    }
    let steps = len - b;
    let end_cur = cur + steps;
    if cur < 0 || end_cur > len {
        return None;
    }
    let read_start = cur + i64::from(cp_offset);
    let read_end = read_start + steps;
    if read_start < 0 || read_end > len {
        return None;
    }
    Some((read_start as usize, steps as usize))
}

/// Checks whether a forward strided (`advance_by >= 2`) `SkipUntilBitInTable` scan from `current`
/// stays strictly within `subject[0..length]` without wrapping `i32`. Returns
/// `Some((first_read, last_read, steps))` when safe for the bounds-hoisted strided loop.
#[inline(always)]
fn fast_scan_strided_range(
    current: i32,
    cp_offset: i32,
    advance_by: i32,
    bounds: i32,
    length: i32,
) -> Option<(usize, usize, usize)> {
    if advance_by < 2 {
        return None;
    }
    let len = i64::from(length);
    let cur = i64::from(current);
    let adv = i64::from(advance_by);
    let b = cur + i64::from(bounds);
    if b < 0 || b >= len {
        return None;
    }
    let steps = (len - b - 1) / adv + 1;
    let end_cur = cur + steps * adv;
    if cur < 0 || end_cur > len {
        return None;
    }
    let first_read = cur + i64::from(cp_offset);
    let last_read = first_read + (steps - 1) * adv;
    if first_read < 0 || last_read >= len {
        return None;
    }
    Some((first_read as usize, last_read as usize, steps as usize))
}

/// Runs a 1-unit SIMD scanner in `SCAN_POLL_UNITS` chunks so the poll count, `current`, and
/// `current_char` match the scalar loop exactly.
#[inline(always)]
fn scan_chunked<C: Char>(
    subject: &[C],
    read_start: usize,
    steps: usize,
    poll: &mut dyn FnMut() -> bool,
    mut find: impl FnMut(&[C]) -> Option<usize>,
) -> ScanOutcome {
    let mut offset = 0usize;
    while offset < steps {
        let chunk_len = (steps - offset).min(SCAN_POLL_UNITS as usize);
        let chunk = &subject[read_start + offset..read_start + offset + chunk_len];
        if let Some(hit) = find(chunk) {
            return ScanOutcome::Match((offset + hit) as i32, chunk[hit].value());
        }
        offset += chunk_len;
        if chunk_len == SCAN_POLL_UNITS as usize && poll() {
            return ScanOutcome::Interrupted;
        }
    }
    ScanOutcome::NoMatch(steps as i32, subject[read_start + steps - 1].value())
}

/// Runs a 1-unit SIMD scanner while preserving and updating a persistent `scanned` counter across
/// outer loop iterations (`SkipUntilOneOfMasked3`'s `bc0`).
#[inline(always)]
fn scan_chunked_with_scanned<C: Char>(
    subject: &[C],
    read_start: usize,
    steps: usize,
    scanned: &mut u32,
    poll: &mut dyn FnMut() -> bool,
    mut find: impl FnMut(&[C]) -> Option<usize>,
) -> ScanOutcome {
    let mut offset = 0usize;
    while offset < steps {
        let rem_to_poll = (SCAN_POLL_UNITS - *scanned) as usize;
        let chunk_len = (steps - offset).min(rem_to_poll);
        let chunk = &subject[read_start + offset..read_start + offset + chunk_len];
        if let Some(hit) = find(chunk) {
            *scanned += hit as u32;
            return ScanOutcome::Match((offset + hit) as i32, chunk[hit].value());
        }
        offset += chunk_len;
        if chunk_len == rem_to_poll {
            *scanned = 0;
            if poll() {
                return ScanOutcome::Interrupted;
            }
        } else {
            *scanned += chunk_len as u32;
        }
    }
    ScanOutcome::NoMatch(steps as i32, subject[read_start + steps - 1].value())
}

/// Bounds-hoisted, chunked strided (`advance_by >= 2`) bit-table scan with register-resident
/// 128-bit bitset and exact `scanned` / `SCAN_POLL_UNITS` accounting.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn scan_strided_bit_table<C: Char>(
    subject: &[C],
    first_read: usize,
    last_read: usize,
    steps: usize,
    advance_by: i32,
    table: &[u8; BIT_TABLE_BYTES],
    scanned: &mut u32,
    poll: &mut dyn FnMut() -> bool,
) -> ScanOutcome {
    let adv = advance_by as usize;
    let (t_lo, t_hi) = crate::simd::u8x16_words(table);
    let non_empty = t_lo != 0 || t_hi != 0;
    let mut done = 0usize;
    while done < steps {
        let rem_to_poll = (SCAN_POLL_UNITS - *scanned) as usize;
        let chunk_steps = (steps - done).min(rem_to_poll);
        if non_empty {
            let chunk_start = first_read + done * adv;
            let chunk_end = chunk_start + (chunk_steps - 1) * adv + 1;
            let chunk = &subject[chunk_start..chunk_end];
            for (j, &unit) in chunk.iter().step_by(adv).enumerate() {
                let c = unit.value();
                let word = if (c & 64) == 0 { t_lo } else { t_hi };
                if ((word >> (c & 63)) & 1) != 0 {
                    *scanned += j as u32;
                    return ScanOutcome::Match(((done + j) as i32) * advance_by, c);
                }
            }
        }
        done += chunk_steps;
        if chunk_steps == rem_to_poll {
            *scanned = 0;
            if poll() {
                return ScanOutcome::Interrupted;
            }
        } else {
            *scanned += chunk_steps as u32;
        }
    }
    ScanOutcome::NoMatch((steps as i32) * advance_by, subject[last_read].value())
}

/// V8 `IndexIsInBounds`: `0 <= index < length`.
#[inline(always)]
fn in_bounds(current: i32, offset: i32, length: i32) -> bool {
    let index = i64::from(current) + i64::from(offset);
    (index as u64) < (length as u64)
}

/// `units` units at `index` as one word: a read that the code knows to fit.
#[inline(always)]
fn load<C: Char>(s: &[C], index: i32, units: u8) -> u32 {
    match units {
        1 => at(s, index),
        2 => load2(s, index),
        _ => load4(s, index),
    }
}

/// The last place that a load of `units` units at `cp` reads.
#[inline(always)]
fn last_place(cp: i16, units: i32) -> i32 {
    i32::from(cp) + units - 1
}

/// The load op `op` at the position `current`; `None` if its bounds check fails.
#[inline(always)]
fn load_checked<C: Char>(s: &[C], current: i32, op: Op, length: i32) -> Option<u32> {
    let (units, cp, bounds) = match op {
        Op::Load1(cp) => (1, cp, last_place(cp, 1)),
        Op::Load2(cp) => (2, cp, last_place(cp, 2)),
        Op::Load4(cp) => (4, cp, last_place(cp, 4)),
        Op::LoadChecked { units, cp, bounds } => (units, cp, bounds),
        _ => unreachable!("a load"),
    };
    in_bounds(current, bounds, length).then(|| load(s, current.wrapping_add(i32::from(cp)), units))
}

/// The turns of the `turns` next turns of a loop with the stop units `sets` that change nothing:
/// all of them, or those before the first turn with a stop unit. `None`: `poll` ends the run.
#[inline(always)]
fn skip_turns<C: Char>(
    subject: &[C],
    current: i32,
    turns: usize,
    sets: &Sets,
    poll: &mut dyn FnMut() -> bool,
) -> Option<usize> {
    let view = |place: i32| {
        let from = (current + place) as usize;
        &subject[from..from + turns]
    };
    let first = view(sets.first.0);
    if sets.second.is_none() {
        // Most runs are short: a name, a number, some blanks.
        for (i, c) in first.iter().take(SHORT_RUN).enumerate() {
            if sets.first.1.has(c.value()) {
                return Some(i);
            }
        }
        if turns <= SHORT_RUN {
            return Some(turns);
        }
    }
    let second = sets.second.as_ref().map(|(place, set)| (view(*place), set));
    skip_far(first, &sets.first.1, second, poll)
}

/// The units that [`skip_turns`] looks at one by one.
const SHORT_RUN: usize = 8;

/// [`skip_turns`] with the vector scanners, and a poll every [`SCAN_POLL_UNITS`].
#[inline(never)]
pub(crate) fn skip_far<C: Char>(
    first: &[C],
    set: &UnitSet,
    second: Option<(&[C], &UnitSet)>,
    poll: &mut dyn FnMut() -> bool,
) -> Option<usize> {
    let mut from = 0;
    while from < first.len() {
        let to = first.len().min(from + SCAN_POLL_UNITS as usize);
        let found = match second {
            Some((second, b)) => C::find_in_sets(&first[from..to], &second[from..to], set, b),
            None => C::find_in_set(&first[from..to], set),
        };
        if let Some(i) = found {
            return Some(from + i);
        }
        if to - from == SCAN_POLL_UNITS as usize && poll() {
            return None;
        }
        from = to;
    }
    Some(first.len())
}

/// The bit of `c` modulo 128 in a table of two words.
#[inline(always)]
fn bit_of(c: u32, (lo, hi): (u64, u64)) -> bool {
    let word = if c & 64 == 0 { lo } else { hi };
    (word >> (c & 63)) & 1 != 0
}

/// The first unit of `units` that passes `until`.
#[inline(always)]
fn find<C: Char>(until: &Until, units: &[C]) -> Option<usize> {
    match until {
        Until::Char(c) => C::find_char(units, *c),
        Until::CharAnd(c, mask) => C::find_char_and(units, *c, *mask),
        Until::Chars(a, b) => C::find_char_or_char(units, *a, *b),
        Until::InTable(table) => C::find_bit_in_table(units, table),
        Until::GreaterOrNotInTable(limit, table) => {
            C::find_gt_or_not_bit_in_table(units, *limit, table)
        }
    }
}

/// Whether the unit `c` passes `until`.
#[inline(always)]
fn passes(until: &Until, c: u32) -> bool {
    match until {
        Until::Char(x) => c == *x,
        Until::CharAnd(x, mask) => c & mask == *x,
        Until::Chars(a, b) => c == *a || c == *b,
        Until::InTable(table) => check_bit_in_table(c, table),
        Until::GreaterOrNotInTable(limit, table) => c > *limit || !check_bit_in_table(c, table),
    }
}

/// V8 `CheckBitInTable`: the bit of `c` modulo 128.
#[inline(always)]
fn check_bit_in_table(c: u32, table: &[u8]) -> bool {
    crate::bytecode::check_bit_in_table(c, table)
}

/// V8 `RegExpMacroAssembler::word_character_map`: `[0-9A-Z_a-z]`.
#[inline(always)]
fn is_word(c: u32) -> bool {
    matches!(c, 0x30..=0x39 | 0x41..=0x5a | 0x5f | 0x61..=0x7a)
}

/// V8 `CheckSpecialClassRanges<Char>` of the interpreter.
#[inline(always)]
fn check_special_class_ranges<C: Char>(c: u32, set: StandardCharacterSet) -> bool {
    match set {
        StandardCharacterSet::Whitespace => {
            debug_assert!(C::ONE_BYTE, "\\s is a special class only one-byte");
            c == 0x20 || (0x09..=0x0d).contains(&c) || c == 0xa0
        }
        // [`verify()`] refuses it: V8 never emits it (UNREACHABLE).
        StandardCharacterSet::NotWhitespace => unreachable!("\\S is never a special class"),
        StandardCharacterSet::Word => (C::ONE_BYTE || c <= 0x7a) && is_word(c),
        StandardCharacterSet::NotWord => (!C::ONE_BYTE && c > 0x7a) || !is_word(c),
        StandardCharacterSet::Digit => (0x30..=0x39).contains(&c),
        StandardCharacterSet::NotDigit => !(0x30..=0x39).contains(&c),
        StandardCharacterSet::LineTerminator => {
            c == 0x0a || c == 0x0d || (!C::ONE_BYTE && (c == 0x2028 || c == 0x2029))
        }
        StandardCharacterSet::NotLineTerminator => {
            c != 0x0a && c != 0x0d && (C::ONE_BYTE || (c != 0x2028 && c != 0x2029))
        }
        StandardCharacterSet::Everything => true,
    }
}

/// `U16_NEXT` over one side of a back reference: the code point at `i` and the index after it.
fn next_code_point<C: Char>(s: &[C], i: usize) -> (u32, usize) {
    let c = s[i].value();
    if (0xd800..=0xdbff).contains(&c) && i + 1 < s.len() {
        let d = s[i + 1].value();
        if (0xdc00..=0xdfff).contains(&d) {
            return (0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00), i + 2);
        }
    }
    (c, i + 1)
}

/// V8 `CompareCharsEqual` of a back reference: `n` units at `from` and at `here`.
#[inline]
fn back_ref_matches<C: Char>(s: &[C], from: usize, here: usize, n: usize) -> bool {
    s[from..from + n] == s[here..here + n]
}

/// V8 `BackRefMatchesNoCase`: the Latin-1 form (the unicode flag makes no difference there),
/// and the two-byte form through `CaseInsensitiveCompareNonUnicode` and
/// `CaseInsensitiveCompareUnicode` (Canonicalize per code point, ECMA-262 22.2.2.9.2).
fn back_ref_matches_no_case<C: Char>(
    s: &[C],
    from: usize,
    here: usize,
    n: usize,
    unicode: bool,
) -> bool {
    let (a, b) = (&s[from..from + n], &s[here..here + n]);
    if C::ONE_BYTE {
        return a.iter().zip(b).all(|(&x, &y)| {
            let (x, y) = (x.value(), y.value());
            if x == y {
                return true;
            }
            // Both to lower case; only the ASCII and Latin-1 letters fold this way.
            let (x, y) = (x | 0x20, y | 0x20);
            x == y && ((0x61..=0x7a).contains(&x) || ((0xe0..=0xfe).contains(&x) && x != 0xf7))
        });
    }
    if !unicode {
        return a.iter().zip(b).all(|(&x, &y)| {
            let (x, y) = (x.value(), y.value());
            x == y
                || special_case::equivalence_key(x, Mode::NonUnicode)
                    == special_case::equivalence_key(y, Mode::NonUnicode)
        });
    }
    let (mut i1, mut i2) = (0, 0);
    while i1 < n {
        let (c1, n1) = next_code_point(a, i1);
        let (c2, n2) = next_code_point(b, i2);
        (i1, i2) = (n1, n2);
        if i1 != i2 {
            return false;
        }
        if c1 != c2
            && special_case::equivalence_key(c1, Mode::Unicode)
                != special_case::equivalence_key(c2, Mode::Unicode)
        {
            return false;
        }
    }
    true
}

/// The registers of a new run: `count` words with no value.
#[inline(always)]
fn unset(registers: &mut Vec<i32>, count: usize) {
    registers.clear();
    // Most patterns have few registers: a store of a fixed size, with no call.
    const FEW: usize = 16;
    if count <= FEW {
        registers.extend_from_slice(&[-1; FEW]);
        registers.truncate(count);
    } else {
        registers.resize(count, -1);
    }
}

/// One unit read by a `SkipUntil*` scan; true: a poll says stop. A poll every [`SCAN_POLL_UNITS`].
#[inline(always)]
fn scan_tick(scanned: &mut u32, poll: &mut dyn FnMut() -> bool) -> bool {
    *scanned += 1;
    if *scanned < SCAN_POLL_UNITS {
        return false;
    }
    *scanned = 0;
    poll()
}

/// The scan [`Op::Scan`] from the position `current` with the loaded units `unit`: whether it ends at
/// a unit that passes the test, the new position and the loaded unit. `None`: `poll` ends the run.
#[inline(always)]
fn scan_step<C: Char>(
    scan: &Scan,
    subject: &[C],
    mut current: i32,
    mut unit: u32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<(bool, i32, u32)> {
    let length = subject.len() as i32;
    let mut scanned = 0u32;
    let range = fast_scan_range(current, scan.cp, scan.by, scan.bounds, length);
    let outcome = if let Some((read_start, steps)) = range {
        scan_chunked(subject, read_start, steps, poll, |c| find(&scan.until, c))
    } else if let Until::InTable(table) = &scan.until
        && let Some((first_read, last_read, steps)) =
            fast_scan_strided_range(current, scan.cp, scan.by, scan.bounds, length)
    {
        scan_strided_bit_table(
            subject,
            first_read,
            last_read,
            steps,
            scan.by,
            table,
            &mut scanned,
            poll,
        )
    } else {
        while in_bounds(current, scan.bounds, length) {
            unit = at(subject, current.wrapping_add(scan.cp));
            if passes(&scan.until, unit) {
                return Some((true, current, unit));
            }
            current = current.wrapping_add(scan.by);
            if scan_tick(&mut scanned, poll) {
                return None;
            }
        }
        return Some((false, current, unit));
    };
    match outcome {
        ScanOutcome::Match(by, unit) => Some((true, current + by, unit)),
        ScanOutcome::NoMatch(by, unit) => Some((false, current + by, unit)),
        ScanOutcome::Interrupted => None,
    }
}

/// The scan [`Op::Masked`], as [`scan_step`]; a hit is the number of the alternative.
#[inline(never)]
fn masked_step<C: Char>(
    m: &Masked,
    subject: &[C],
    mut current: i32,
    mut unit: u32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<(Option<usize>, i32, u32)> {
    let length = subject.len() as i32;
    let mut scanned = 0u32;
    while in_bounds(current, m.bounds, length) {
        unit = load4(subject, current.wrapping_add(m.cp));
        if m.both.0 == unit & m.both.1
            && let Some(hit) = m.hits.iter().position(|h| h.0 == unit & h.1)
        {
            return Some((Some(hit), current, unit));
        }
        current = current.wrapping_add(m.by);
        if scan_tick(&mut scanned, poll) {
            return None;
        }
    }
    Some((None, current, unit))
}

/// The scan [`Op::Masked3`], as [`masked_step`].
#[inline(never)]
fn masked3_step<C: Char>(
    m: &Masked3,
    subject: &[C],
    mut current: i32,
    mut unit: u32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<(Option<usize>, i32, u32)> {
    let length = subject.len() as i32;
    let mut scanned = 0u32;
    loop {
        // bc0: SkipUntilBitInTable (V8 checks the bounds with its cp_offset);
        // on_match and on_no_match both go to bc1.
        let (cp, by) = (m.table_cp, m.table_by);
        let outcome =
            if let Some((read_start, steps)) = fast_scan_range(current, cp, by, cp, length) {
                Some(scan_chunked_with_scanned(
                    subject,
                    read_start,
                    steps,
                    &mut scanned,
                    poll,
                    |chunk| C::find_bit_in_table(chunk, &m.table),
                ))
            } else if let Some((first_read, last_read, steps)) =
                fast_scan_strided_range(current, cp, by, cp, length)
            {
                Some(scan_strided_bit_table(
                    subject,
                    first_read,
                    last_read,
                    steps,
                    by,
                    &m.table,
                    &mut scanned,
                    poll,
                ))
            } else {
                while in_bounds(current, cp, length) {
                    unit = at(subject, current.wrapping_add(cp));
                    if check_bit_in_table(unit, &m.table) {
                        break;
                    }
                    current = current.wrapping_add(by);
                    if scan_tick(&mut scanned, poll) {
                        return None;
                    }
                }
                None
            };
        match outcome {
            Some(ScanOutcome::Match(by, last) | ScanOutcome::NoMatch(by, last)) => {
                current += by;
                unit = last;
            }
            Some(ScanOutcome::Interrupted) => return None,
            None => {}
        }
        // bc1: Load4CurrentChars.
        if !in_bounds(current, m.first_bounds, length) {
            return Some((None, current, unit));
        }
        unit = load4(subject, current.wrapping_add(m.first_cp));
        // bc2: AndCheck4Chars, on_equal to bc4; bc4: Load4CurrentChars, on_failure to bc3.
        if m.first.0 == unit & m.first.1 && in_bounds(current, m.then_bounds, length) {
            unit = load4(subject, current.wrapping_add(m.then_cp));
            // bc5, bc6: AndCheck4Chars. bc7: AndCheckNot4Chars; on_not_equal goes to bc3.
            if let Some(hit) = m.hits.iter().position(|h| h.0 == unit & h.1) {
                return Some((Some(hit), current, unit));
            }
        }
        // bc3: AdvanceCpAndGoto back to bc0.
        current = current.wrapping_add(m.by);
        if scan_tick(&mut scanned, poll) {
            return None;
        }
    }
}

/// Runs `code` on `subject` from `start` (V8 `MatchInternal` then `RawMatch`): it decodes the
/// code, then runs it once. [`crate::Regex`] keeps the decoded form.
///
/// `registers` and `stack` are the caller's memory (cleared here; the buffers are reused).
/// On [`Outcome::Match`] the registers `0 .. 2 * (code.capture_count() + 1)` hold the start
/// and end of each capture (`-1`: not set). `poll` is called once at the entry and then as
/// the module doc says; a `true` ends the run with [`Outcome::Interrupted`].
///
/// # Panics
///
/// If the code is not for this unit type, `start` is past the end, the subject has
/// `i32::MAX` units or more, or the code breaks a fact [`verify()`] checks or cannot check (a
/// code generator bug).
pub fn run<C: Char>(
    code: &Code<'_>,
    subject: &[C],
    start: usize,
    registers: &mut Vec<i32>,
    stack: &mut BacktrackStack,
    limits: Limits,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    if poll() {
        return Outcome::Interrupted;
    }
    let ops = with_arena(|arena| decode::decode(code, arena));
    run_ops(&ops, subject, start, registers, stack, limits, poll)
}

/// [`run`] on the decoded form, with no poll at the entry: the caller polled. (Not inline: an exec that the quick check ends must not pay for
/// the frame of the loop.)
#[inline(never)]
pub(crate) fn run_ops<C: Char>(
    code: &Ops,
    subject: &[C],
    start: usize,
    registers: &mut Vec<i32>,
    stack: &mut BacktrackStack,
    limits: Limits,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    assert_eq!(code.one_byte, C::ONE_BYTE, "the code is for this unit type");
    assert!(start <= subject.len(), "the start is in the subject");
    let length = i32::try_from(subject.len())
        .ok()
        .filter(|&l| l < i32::MAX)
        .expect("a subject shorter than i32::MAX units");
    unset(registers, code.registers as usize);
    let registers = &mut registers[..];
    stack.clear();
    let steps = &code.steps[..];
    let limit = limits.stack_entries;
    // The start fits: it is at most the length.
    let mut current = start as i32;
    // V8 MatchInternal: the unit before the start, '\n' at 0.
    let mut current_char: u32 = if start > 0 {
        subject[start - 1].value()
    } else {
        u32::from(b'\n')
    };
    let mut pc = 0usize;
    let mut ticks = 0u32;

    // One backtrack or jump to a lower step; a poll every POLL_INTERVAL of them.
    macro_rules! tick {
        () => {{
            ticks += 1;
            if ticks >= POLL_INTERVAL {
                ticks = 0;
                if poll() {
                    return Outcome::Interrupted;
                }
            }
        }};
    }
    // V8 SET_CURRENT_POSITION (the DCHECK as a debug assert).
    macro_rules! set_current {
        ($value:expr) => {{
            current = $value;
            debug_assert!(
                (0..=length).contains(&current),
                "the position {current} left the subject"
            );
        }};
    }
    macro_rules! push {
        ($value:expr) => {{
            if !stack.push($value, limit) {
                return Outcome::StackOverflow;
            }
        }};
    }
    'run: loop {
        // The macros that leave the handler (`continue 'run`) live in the loop: labels in
        // a macro resolve where the macro is defined.
        // V8 SET_PC_FROM_OFFSET then DISPATCH.
        macro_rules! jump {
            ($target:expr) => {{
                let target = $target as usize;
                if target < pc {
                    tick!();
                }
                pc = target;
                continue 'run;
            }};
        }
        macro_rules! jump_if {
            ($test:expr, $target:expr) => {{
                if $test {
                    jump!($target);
                }
            }};
        }
        // By reference: an op reads only its own operands.
        let step = &steps[pc];
        match step.op {
            Op::PushPosition => push!(current),
            // A step index: below the code length, so it fits an i32.
            Op::PushBacktrack => push!(step.to as i32),
            Op::PushRegister(r) => push!(registers[usize::from(r)]),
            Op::SetRegister { r, v } => registers[usize::from(r)] = v,
            Op::ClearRegisters { from, to } => {
                registers[usize::from(from)..=usize::from(to)].fill(-1);
            }
            Op::AdvanceRegister { r, by } => {
                let r = &mut registers[usize::from(r)];
                *r = r.wrapping_add(i32::from(by));
            }
            Op::PositionToRegister { r, cp } => {
                registers[usize::from(r)] = current.wrapping_add(i32::from(cp));
            }
            Op::RegisterToPosition(r) => set_current!(registers[usize::from(r)]),
            Op::StackToRegister(r) => registers[usize::from(r)] = stack.sp(),
            Op::RegisterToStack(r) => stack.set_sp(registers[usize::from(r)]),
            Op::PopPosition => set_current!(stack.pop()),
            Op::Backtrack => {
                // V8 HandleInterrupts at each backtrack (no backtrack limit in JavaScript).
                tick!();
                pc = stack.pop() as usize;
                continue 'run;
            }
            Op::PopRegister(r) => registers[usize::from(r)] = stack.pop(),
            Op::Fail => return Outcome::NoMatch,
            Op::Succeed => return Outcome::Match,
            Op::Advance(by) => set_current!(current.wrapping_add(i32::from(by))),
            Op::GoTo => jump!(step.to),
            Op::AdvanceGoTo(by) => {
                set_current!(current.wrapping_add(i32::from(by)));
                jump!(step.to)
            }
            Op::FixedLengthLoop => {
                if current == stack.peek() {
                    stack.pop();
                    jump!(step.to);
                }
            }
            Op::Load1(cp) => match subject.get(current.wrapping_add(i32::from(cp)) as usize) {
                Some(c) => current_char = c.value(),
                None => jump!(step.to),
            },
            Op::Load2(cp) => match units(subject, current.wrapping_add(i32::from(cp))) {
                Some(w) => current_char = C::word2(w),
                None => jump!(step.to),
            },
            Op::Load4(cp) => match units(subject, current.wrapping_add(i32::from(cp))) {
                Some(w) => current_char = C::word4(w),
                None => jump!(step.to),
            },
            Op::LoadChecked { units, cp, bounds } => {
                jump_if!(!in_bounds(current, bounds, length), step.to);
                current_char = load(subject, current.wrapping_add(i32::from(cp)), units);
            }
            Op::LoadUnchecked { units, cp } => {
                current_char = load(subject, current.wrapping_add(i32::from(cp)), units);
            }
            Op::Is(chars) => jump_if!(current_char == chars, step.to),
            Op::IsNot(chars) => jump_if!(current_char != chars, step.to),
            Op::IsAfterAnd { chars, mask } => jump_if!(current_char & mask == chars, step.to),
            Op::IsNotAfterAnd { chars, mask } => jump_if!(current_char & mask != chars, step.to),
            Op::IsNotAfterMinusAnd { c, minus, mask } => {
                // V8: `(current_char - minus) & mask` in uint32_t.
                let v = current_char.wrapping_sub(u32::from(minus)) & u32::from(mask);
                jump_if!(v != u32::from(c), step.to);
            }
            Op::InRange { from, last } => {
                jump_if!(
                    (u32::from(from)..=u32::from(last)).contains(&current_char),
                    step.to
                );
            }
            Op::NotInRange { from, last } => {
                jump_if!(
                    !(u32::from(from)..=u32::from(last)).contains(&current_char),
                    step.to
                );
            }
            Op::InTable(table) => {
                jump_if!(bit_of(current_char, code.tables[table as usize]), step.to);
            }
            Op::Less(limit) => jump_if!(current_char < u32::from(limit), step.to),
            Op::Greater(limit) => jump_if!(current_char > u32::from(limit), step.to),
            Op::NotInClass(set) => {
                jump_if!(!check_special_class_ranges::<C>(current_char, set), step.to);
            }
            Op::RegisterLess { r, v } => jump_if!(registers[usize::from(r)] < v, step.to),
            Op::RegisterNotLess { r, v } => jump_if!(registers[usize::from(r)] >= v, step.to),
            Op::RegisterIsPosition(r) => {
                jump_if!(registers[usize::from(r)] == current, step.to);
            }
            // The six back reference bytecodes (V8 handles them one by one, with the same form).
            Op::NotBackRef { r, case, backward } => {
                let r = usize::from(r);
                let from = registers[r];
                let len = registers[r + 1].wrapping_sub(from);
                if from >= 0 && len > 0 {
                    let here = i64::from(current) - if backward { i64::from(len) } else { 0 };
                    let fits = here >= 0 && here + i64::from(len) <= i64::from(length);
                    let equal = fits && {
                        let (from, here, len) = (from as usize, here as usize, len as usize);
                        match case {
                            Case::Exact => back_ref_matches(subject, from, here, len),
                            Case::Ignore => {
                                back_ref_matches_no_case(subject, from, here, len, false)
                            }
                            Case::IgnoreUnicode => {
                                back_ref_matches_no_case(subject, from, here, len, true)
                            }
                        }
                    };
                    jump_if!(!equal, step.to);
                    set_current!(here as i32 + if backward { 0 } else { len });
                }
            }
            Op::AtStart(cp) => jump_if!(current.wrapping_add(i32::from(cp)) == 0, step.to),
            Op::NotAtStart(cp) => jump_if!(current.wrapping_add(i32::from(cp)) != 0, step.to),
            Op::PositionFromEnd(by) => {
                let by = i32::from(by);
                if length - current > by {
                    set_current!(length.wrapping_sub(by));
                    current_char = at(subject, current.wrapping_sub(1));
                }
            }
            Op::Outside(cp) => jump_if!(!in_bounds(current, i32::from(cp), length), step.to),
            Op::ToEnd(cp) => {
                if in_bounds(current, i32::from(cp), length) {
                    set_current!(length - i32::from(cp));
                }
                jump!(step.to)
            }
            Op::SkipLoad(i) => {
                let skip = &code.skips[i as usize];
                if let Some(sets) = skip.sets(code) {
                    // The turns up to the last one before the end.
                    let turns = length - sets.bounds - current - 1;
                    if turns > 0 {
                        match skip_turns(subject, current, turns as usize, sets, poll) {
                            Some(turns) => set_current!(current + turns as i32),
                            None => return Outcome::Interrupted,
                        }
                    }
                }
                match load_checked(subject, current, skip.op, length) {
                    Some(units) => current_char = units,
                    None => jump!(step.to),
                }
            }
            Op::SkipBack(i) => {
                set_current!(current + 1);
                if let Some(sets) = code.skips[i as usize].sets(code) {
                    let turns = length - sets.bounds - current - 1;
                    if turns > 1 {
                        match skip_turns(subject, current, turns as usize, sets, poll) {
                            // The last one runs: it writes the registers.
                            Some(turns) => set_current!(current + turns.max(1) as i32 - 1),
                            None => return Outcome::Interrupted,
                        }
                    }
                }
                jump!(step.to)
            }
            Op::Scan(i) => {
                let scan = &code.scans[i as usize];
                let Some((hit, to, unit)) = scan_step(scan, subject, current, current_char, poll)
                else {
                    return Outcome::Interrupted;
                };
                set_current!(to);
                current_char = unit;
                jump!(if hit { scan.hit } else { scan.miss })
            }
            Op::Masked(i) => {
                let m = &code.masked[i as usize];
                let Some((hit, to, unit)) = masked_step(m, subject, current, current_char, poll)
                else {
                    return Outcome::Interrupted;
                };
                set_current!(to);
                current_char = unit;
                jump!(hit.map_or(m.miss, |hit| m.hits[hit].2))
            }
            Op::Masked3(i) => {
                let m = &code.masked3[i as usize];
                let Some((hit, to, unit)) = masked3_step(m, subject, current, current_char, poll)
                else {
                    return Outcome::Interrupted;
                };
                set_current!(to);
                current_char = unit;
                jump!(hit.map_or(m.miss, |hit| m.hits[hit].2))
            }
        }
        // V8 ADVANCE then DISPATCH.
        pc += 1;
    }
}
