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
//! registers: all -1; backtrack stack: empty; position = start;
//!   current character = the unit before the start ('\n' at 0)
//! poll once, then loop: one match on the opcode at pc
//!   the handler does the bytecode: pc moves to the next bytecode or to a jump target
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
//! [`verify()`]: then each decode reads a whole bytecode and each register exists. A fact the
//! check cannot see (the stack balance, the place an unchecked load reads) stays a code
//! generator fact; a slice read out of range panics (V8 `SBXCHECK`), it never reads memory
//! outside the subject.
//!
//! Later levers, not here: threaded dispatch and unchecked reads.

pub(crate) mod stack;
pub(crate) mod verify;

pub use stack::{BacktrackStack, KEEP_BYTES, MAX_ENTRIES};
pub use verify::{Bad, verify};

use crate::bytecode::{BIT_TABLE_BYTES, Bytecode as B, Code, OperandType, StandardCharacterSet};
use crate::special_case::{self, Mode};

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
}

impl Char for u8 {
    const ONE_BYTE: bool = true;
    const BITS: u32 = 8;
    #[inline(always)]
    fn value(self) -> u32 {
        u32::from(self)
    }
}

impl Char for u16 {
    const ONE_BYTE: bool = false;
    const BITS: u32 = 16;
    #[inline(always)]
    fn value(self) -> u32 {
        u32::from(self)
    }
}

// ---- operand reads (little-endian, as the generator writes them) -----------------------

#[inline(always)]
fn rd_u8(b: &[u8], at: usize) -> u8 {
    b[at]
}

#[inline(always)]
fn rd_i16(b: &[u8], at: usize) -> i32 {
    i32::from(i16::from_le_bytes([b[at], b[at + 1]]))
}

#[inline(always)]
fn rd_u16(b: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

#[inline(always)]
fn rd_i32(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

#[inline(always)]
fn rd_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

#[inline(always)]
fn rd_table(b: &[u8], at: usize) -> &[u8; BIT_TABLE_BYTES] {
    b[at..]
        .first_chunk::<BIT_TABLE_BYTES>()
        .expect("verified bytecode bit table")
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

// ---- subject reads -----------------------------------------------------------------------

/// The unit at `index` (a negative index wraps to a huge one and panics, as any read outside
/// the subject).
#[inline(always)]
fn at<C: Char>(s: &[C], index: i32) -> u32 {
    s[index as usize].value()
}

/// V8 `Load2Characters`.
#[inline(always)]
fn load2<C: Char>(s: &[C], index: i32) -> u32 {
    at(s, index) | (at(s, index.wrapping_add(1)) << C::BITS)
}

/// V8 `Load4Characters` (one-byte only; [`verify()`] refuses it in two-byte code).
#[inline(always)]
fn load4<C: Char>(s: &[C], index: i32) -> u32 {
    debug_assert!(C::ONE_BYTE, "4 characters only one-byte");
    at(s, index)
        | (at(s, index.wrapping_add(1)) << 8)
        | (at(s, index.wrapping_add(2)) << 16)
        | (at(s, index.wrapping_add(3)) << 24)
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

/// Runs `code` on `subject` from `start` (V8 `MatchInternal` then `RawMatch`).
///
/// `registers` and `stack` are the caller's memory (cleared here; the buffers are reused).
/// On [`Outcome::Match`] the registers `0 .. 2 * (code.capture_count() + 1)` hold the start
/// and end of each capture (`-1`: not set). `poll` is called once at the entry and then as
/// the module doc says; a `true` ends the run with [`Outcome::Interrupted`].
///
/// # Panics
///
/// If the code is not for this unit type, `start` is past the end, the subject has
/// `i32::MAX` units or more, or the code breaks a fact [`verify()`] does not check (a code
/// generator bug).
pub fn run<C: Char>(
    code: &Code,
    subject: &[C],
    start: usize,
    registers: &mut Vec<i32>,
    stack: &mut BacktrackStack,
    limits: Limits,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    assert_eq!(
        code.one_byte(),
        C::ONE_BYTE,
        "the code is for this unit type"
    );
    assert!(start <= subject.len(), "the start is in the subject");
    let length = i32::try_from(subject.len())
        .ok()
        .filter(|&l| l < i32::MAX)
        .expect("a subject shorter than i32::MAX units");
    registers.clear();
    registers.resize(code.register_count() as usize, -1);
    stack.clear();
    if poll() {
        return Outcome::Interrupted;
    }
    let bytes = code.bytes();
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

    // Operand `$i` of the bytecode `$bc` at pc, read with `$rd`. The index and the reader
    // are checked against the bytecode list at compile time.
    macro_rules! op {
        ($bc:ident, $i:literal, $rd:ident) => {{
            const AT: usize = {
                let ops = B::$bc.operands();
                assert!($i < ops.len(), "an operand of the bytecode");
                assert!(reads!($rd, ops[$i].1), "the reader of the operand type");
                B::$bc.operand_offset($i)
            };
            $rd(bytes, pc + AT)
        }};
    }
    // One backtrack or jump to a lower offset; a poll every POLL_INTERVAL of them.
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
    // One unit read by a SkipUntil* scan; a poll every SCAN_POLL_UNITS of them.
    macro_rules! scan_tick {
        ($scanned:ident) => {{
            $scanned += 1;
            if $scanned >= SCAN_POLL_UNITS {
                $scanned = 0;
                if poll() {
                    return Outcome::Interrupted;
                }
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
        // V8 ADVANCE then DISPATCH.
        macro_rules! next {
            ($bc:ident) => {{
                pc += const { B::$bc.size() };
                continue 'run;
            }};
        }
        // The six back reference bytecodes (V8 handles them one by one, with the same form).
        macro_rules! back_ref {
            ($bc:ident, $backward:expr, $equal:expr) => {{
                let r = op!($bc, 0, rd_u16) as usize;
                let from = registers[r];
                let len = registers[r + 1].wrapping_sub(from);
                if from >= 0 && len > 0 {
                    let here = if $backward {
                        i64::from(current) - i64::from(len)
                    } else {
                        i64::from(current)
                    };
                    let fits = if $backward {
                        here >= 0
                    } else {
                        here + i64::from(len) <= i64::from(length)
                    };
                    if !fits || !($equal)(from as usize, here as usize, len as usize) {
                        jump!(op!($bc, 1, rd_u32));
                    }
                    set_current!(here as i32 + if $backward { 0 } else { len });
                }
                next!($bc)
            }};
        }
        let Some(bc) = B::from_byte(bytes[pc]) else {
            panic!("not a bytecode at {pc:#x} (unverified code)");
        };
        match bc {
            B::Break => unreachable!("Break at {pc:#x} (unverified code)"),
            B::PushCurrentPosition => {
                push!(current);
                next!(PushCurrentPosition)
            }
            B::PushBacktrack => {
                // A jump target: below the code length, so it fits an i32.
                push!(op!(PushBacktrack, 0, rd_u32) as i32);
                next!(PushBacktrack)
            }
            B::PushRegister => {
                // The stack check flag (operand 1) is not used by the interpreter.
                push!(registers[op!(PushRegister, 0, rd_u16) as usize]);
                next!(PushRegister)
            }
            B::SetRegister => {
                registers[op!(SetRegister, 0, rd_u16) as usize] = op!(SetRegister, 1, rd_i32);
                next!(SetRegister)
            }
            B::ClearRegisters => {
                let from = op!(ClearRegisters, 0, rd_u16) as usize;
                let to = op!(ClearRegisters, 1, rd_u16) as usize;
                registers[from..=to].fill(-1);
                next!(ClearRegisters)
            }
            B::AdvanceRegister => {
                let r = op!(AdvanceRegister, 0, rd_u16) as usize;
                registers[r] = registers[r].wrapping_add(op!(AdvanceRegister, 1, rd_i16));
                next!(AdvanceRegister)
            }
            B::WriteCurrentPositionToRegister => {
                let r = op!(WriteCurrentPositionToRegister, 0, rd_u16) as usize;
                registers[r] = current.wrapping_add(op!(WriteCurrentPositionToRegister, 1, rd_i16));
                next!(WriteCurrentPositionToRegister)
            }
            B::ReadCurrentPositionFromRegister => {
                set_current!(registers[op!(ReadCurrentPositionFromRegister, 0, rd_u16) as usize]);
                next!(ReadCurrentPositionFromRegister)
            }
            B::WriteStackPointerToRegister => {
                registers[op!(WriteStackPointerToRegister, 0, rd_u16) as usize] = stack.sp();
                next!(WriteStackPointerToRegister)
            }
            B::ReadStackPointerFromRegister => {
                stack.set_sp(registers[op!(ReadStackPointerFromRegister, 0, rd_u16) as usize]);
                next!(ReadStackPointerFromRegister)
            }
            B::PopCurrentPosition => {
                set_current!(stack.pop());
                next!(PopCurrentPosition)
            }
            B::Backtrack => {
                // V8 HandleInterrupts at each backtrack (no backtrack limit in JavaScript).
                tick!();
                pc = stack.pop() as usize;
                continue 'run;
            }
            B::PopRegister => {
                registers[op!(PopRegister, 0, rd_u16) as usize] = stack.pop();
                next!(PopRegister)
            }
            B::Fail => return Outcome::NoMatch,
            B::Succeed => return Outcome::Match,
            B::AdvanceCurrentPosition => {
                set_current!(current.wrapping_add(op!(AdvanceCurrentPosition, 0, rd_i16)));
                next!(AdvanceCurrentPosition)
            }
            B::GoTo => jump!(op!(GoTo, 0, rd_u32)),
            B::AdvanceCpAndGoto => {
                set_current!(current.wrapping_add(op!(AdvanceCpAndGoto, 0, rd_i16)));
                jump!(op!(AdvanceCpAndGoto, 1, rd_u32))
            }
            B::CheckFixedLengthLoop => {
                if current == stack.peek() {
                    stack.pop();
                    jump!(op!(CheckFixedLengthLoop, 0, rd_u32));
                }
                next!(CheckFixedLengthLoop)
            }
            B::LoadCurrentCharacter => {
                if !in_bounds(current, op!(LoadCurrentCharacter, 1, rd_i32), length) {
                    jump!(op!(LoadCurrentCharacter, 2, rd_u32));
                }
                current_char = at(
                    subject,
                    current.wrapping_add(op!(LoadCurrentCharacter, 0, rd_i16)),
                );
                next!(LoadCurrentCharacter)
            }
            B::LoadCurrentCharacterUnchecked => {
                current_char = at(
                    subject,
                    current.wrapping_add(op!(LoadCurrentCharacterUnchecked, 0, rd_i16)),
                );
                next!(LoadCurrentCharacterUnchecked)
            }
            B::Load2CurrentChars => {
                if !in_bounds(current, op!(Load2CurrentChars, 1, rd_i32), length) {
                    jump!(op!(Load2CurrentChars, 2, rd_u32));
                }
                current_char = load2(
                    subject,
                    current.wrapping_add(op!(Load2CurrentChars, 0, rd_i16)),
                );
                next!(Load2CurrentChars)
            }
            B::Load2CurrentCharsUnchecked => {
                current_char = load2(
                    subject,
                    current.wrapping_add(op!(Load2CurrentCharsUnchecked, 0, rd_i16)),
                );
                next!(Load2CurrentCharsUnchecked)
            }
            B::Load4CurrentChars => {
                if !in_bounds(current, op!(Load4CurrentChars, 1, rd_i32), length) {
                    jump!(op!(Load4CurrentChars, 2, rd_u32));
                }
                current_char = load4(
                    subject,
                    current.wrapping_add(op!(Load4CurrentChars, 0, rd_i16)),
                );
                next!(Load4CurrentChars)
            }
            B::Load4CurrentCharsUnchecked => {
                current_char = load4(
                    subject,
                    current.wrapping_add(op!(Load4CurrentCharsUnchecked, 0, rd_i16)),
                );
                next!(Load4CurrentCharsUnchecked)
            }
            B::Check4Chars => {
                if op!(Check4Chars, 0, rd_u32) == current_char {
                    jump!(op!(Check4Chars, 1, rd_u32));
                }
                next!(Check4Chars)
            }
            B::CheckCharacter => {
                if op!(CheckCharacter, 0, rd_u16) == current_char {
                    jump!(op!(CheckCharacter, 1, rd_u32));
                }
                next!(CheckCharacter)
            }
            B::CheckNot4Chars => {
                if op!(CheckNot4Chars, 0, rd_u32) != current_char {
                    jump!(op!(CheckNot4Chars, 1, rd_u32));
                }
                next!(CheckNot4Chars)
            }
            B::CheckNotCharacter => {
                if op!(CheckNotCharacter, 0, rd_u16) != current_char {
                    jump!(op!(CheckNotCharacter, 1, rd_u32));
                }
                next!(CheckNotCharacter)
            }
            B::AndCheck4Chars => {
                if op!(AndCheck4Chars, 0, rd_u32) == current_char & op!(AndCheck4Chars, 1, rd_u32) {
                    jump!(op!(AndCheck4Chars, 2, rd_u32));
                }
                next!(AndCheck4Chars)
            }
            B::CheckCharacterAfterAnd => {
                let mask = op!(CheckCharacterAfterAnd, 1, rd_u32);
                if op!(CheckCharacterAfterAnd, 0, rd_u16) == current_char & mask {
                    jump!(op!(CheckCharacterAfterAnd, 2, rd_u32));
                }
                next!(CheckCharacterAfterAnd)
            }
            B::AndCheckNot4Chars => {
                let mask = op!(AndCheckNot4Chars, 1, rd_u32);
                if op!(AndCheckNot4Chars, 0, rd_u32) != current_char & mask {
                    jump!(op!(AndCheckNot4Chars, 2, rd_u32));
                }
                next!(AndCheckNot4Chars)
            }
            B::CheckNotCharacterAfterAnd => {
                let mask = op!(CheckNotCharacterAfterAnd, 1, rd_u32);
                if op!(CheckNotCharacterAfterAnd, 0, rd_u16) != current_char & mask {
                    jump!(op!(CheckNotCharacterAfterAnd, 2, rd_u32));
                }
                next!(CheckNotCharacterAfterAnd)
            }
            B::CheckNotCharacterAfterMinusAnd => {
                let minus = op!(CheckNotCharacterAfterMinusAnd, 1, rd_u16);
                let mask = op!(CheckNotCharacterAfterMinusAnd, 2, rd_u16);
                // V8: `(current_char - minus) & mask` in uint32_t.
                let v = current_char.wrapping_sub(minus) & mask;
                if op!(CheckNotCharacterAfterMinusAnd, 0, rd_u16) != v {
                    jump!(op!(CheckNotCharacterAfterMinusAnd, 3, rd_u32));
                }
                next!(CheckNotCharacterAfterMinusAnd)
            }
            B::CheckCharacterInRange => {
                let from = op!(CheckCharacterInRange, 0, rd_u16);
                let to = op!(CheckCharacterInRange, 1, rd_u16);
                if from <= current_char && current_char <= to {
                    jump!(op!(CheckCharacterInRange, 2, rd_u32));
                }
                next!(CheckCharacterInRange)
            }
            B::CheckCharacterNotInRange => {
                let from = op!(CheckCharacterNotInRange, 0, rd_u16);
                let to = op!(CheckCharacterNotInRange, 1, rd_u16);
                if from > current_char || current_char > to {
                    jump!(op!(CheckCharacterNotInRange, 2, rd_u32));
                }
                next!(CheckCharacterNotInRange)
            }
            B::CheckBitInTable => {
                if check_bit_in_table(current_char, op!(CheckBitInTable, 1, rd_table)) {
                    jump!(op!(CheckBitInTable, 0, rd_u32));
                }
                next!(CheckBitInTable)
            }
            B::CheckCharacterLT => {
                if current_char < op!(CheckCharacterLT, 0, rd_u16) {
                    jump!(op!(CheckCharacterLT, 1, rd_u32));
                }
                next!(CheckCharacterLT)
            }
            B::CheckCharacterGT => {
                if current_char > op!(CheckCharacterGT, 0, rd_u16) {
                    jump!(op!(CheckCharacterGT, 1, rd_u32));
                }
                next!(CheckCharacterGT)
            }
            B::IfRegisterLT => {
                let r = op!(IfRegisterLT, 0, rd_u16) as usize;
                if registers[r] < op!(IfRegisterLT, 1, rd_i32) {
                    jump!(op!(IfRegisterLT, 2, rd_u32));
                }
                next!(IfRegisterLT)
            }
            B::IfRegisterGE => {
                let r = op!(IfRegisterGE, 0, rd_u16) as usize;
                if registers[r] >= op!(IfRegisterGE, 1, rd_i32) {
                    jump!(op!(IfRegisterGE, 2, rd_u32));
                }
                next!(IfRegisterGE)
            }
            B::IfRegisterEqPos => {
                if registers[op!(IfRegisterEqPos, 0, rd_u16) as usize] == current {
                    jump!(op!(IfRegisterEqPos, 1, rd_u32));
                }
                next!(IfRegisterEqPos)
            }
            B::CheckNotBackRef => back_ref!(CheckNotBackRef, false, |f, h, n| {
                back_ref_matches(subject, f, h, n)
            }),
            B::CheckNotBackRefBackward => back_ref!(CheckNotBackRefBackward, true, |f, h, n| {
                back_ref_matches(subject, f, h, n)
            }),
            B::CheckNotBackRefNoCaseUnicode => {
                back_ref!(CheckNotBackRefNoCaseUnicode, false, |f, h, n| {
                    back_ref_matches_no_case(subject, f, h, n, true)
                })
            }
            B::CheckNotBackRefNoCase => back_ref!(CheckNotBackRefNoCase, false, |f, h, n| {
                back_ref_matches_no_case(subject, f, h, n, false)
            }),
            B::CheckNotBackRefNoCaseUnicodeBackward => {
                back_ref!(CheckNotBackRefNoCaseUnicodeBackward, true, |f, h, n| {
                    back_ref_matches_no_case(subject, f, h, n, true)
                })
            }
            B::CheckNotBackRefNoCaseBackward => {
                back_ref!(CheckNotBackRefNoCaseBackward, true, |f, h, n| {
                    back_ref_matches_no_case(subject, f, h, n, false)
                })
            }
            B::CheckAtStart => {
                if current.wrapping_add(op!(CheckAtStart, 0, rd_i16)) == 0 {
                    jump!(op!(CheckAtStart, 1, rd_u32));
                }
                next!(CheckAtStart)
            }
            B::CheckNotAtStart => {
                if current.wrapping_add(op!(CheckNotAtStart, 0, rd_i16)) != 0 {
                    jump!(op!(CheckNotAtStart, 1, rd_u32));
                }
                next!(CheckNotAtStart)
            }
            B::SetCurrentPositionFromEnd => {
                let by = op!(SetCurrentPositionFromEnd, 0, rd_i16);
                if length - current > by {
                    set_current!(length.wrapping_sub(by));
                    current_char = at(subject, current.wrapping_sub(1));
                }
                next!(SetCurrentPositionFromEnd)
            }
            B::CheckPosition => {
                let pos = i64::from(current) + i64::from(op!(CheckPosition, 0, rd_i16));
                if pos >= i64::from(length) || pos < 0 {
                    jump!(op!(CheckPosition, 1, rd_u32));
                }
                next!(CheckPosition)
            }
            B::CheckSpecialClassRanges => {
                let Some(set) =
                    StandardCharacterSet::from_byte(op!(CheckSpecialClassRanges, 0, rd_u8))
                else {
                    panic!("not a standard set at {pc:#x} (unverified code)");
                };
                if !check_special_class_ranges::<C>(current_char, set) {
                    jump!(op!(CheckSpecialClassRanges, 1, rd_u32));
                }
                next!(CheckSpecialClassRanges)
            }
            B::SkipUntilChar => {
                let cp_offset = op!(SkipUntilChar, 0, rd_i16);
                let advance_by = op!(SkipUntilChar, 1, rd_i16);
                let character = op!(SkipUntilChar, 2, rd_u16);
                let bounds = op!(SkipUntilChar, 3, rd_i32);
                if let Some((read_start, steps)) =
                    fast_scan_range(current, cp_offset, advance_by, bounds, length)
                {
                    match scan_chunked(subject, read_start, steps, poll, |chunk| {
                        C::find_char(chunk, character)
                    }) {
                        ScanOutcome::Match(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilChar, 4, rd_u32));
                        }
                        ScanOutcome::NoMatch(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilChar, 5, rd_u32));
                        }
                        ScanOutcome::Interrupted => return Outcome::Interrupted,
                    }
                }
                let mut scanned = 0u32;
                while in_bounds(current, bounds, length) {
                    current_char = at(subject, current.wrapping_add(cp_offset));
                    if character == current_char {
                        jump!(op!(SkipUntilChar, 4, rd_u32));
                    }
                    set_current!(current.wrapping_add(advance_by));
                    scan_tick!(scanned);
                }
                jump!(op!(SkipUntilChar, 5, rd_u32))
            }
            B::SkipUntilCharAnd => {
                let cp_offset = op!(SkipUntilCharAnd, 0, rd_i16);
                let advance_by = op!(SkipUntilCharAnd, 1, rd_i16);
                let character = op!(SkipUntilCharAnd, 2, rd_u16);
                let mask = op!(SkipUntilCharAnd, 3, rd_u32);
                let bounds = op!(SkipUntilCharAnd, 4, rd_i32);
                if let Some((read_start, steps)) =
                    fast_scan_range(current, cp_offset, advance_by, bounds, length)
                {
                    match scan_chunked(subject, read_start, steps, poll, |chunk| {
                        C::find_char_and(chunk, character, mask)
                    }) {
                        ScanOutcome::Match(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilCharAnd, 5, rd_u32));
                        }
                        ScanOutcome::NoMatch(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilCharAnd, 6, rd_u32));
                        }
                        ScanOutcome::Interrupted => return Outcome::Interrupted,
                    }
                }
                let mut scanned = 0u32;
                while in_bounds(current, bounds, length) {
                    current_char = at(subject, current.wrapping_add(cp_offset));
                    if character == current_char & mask {
                        jump!(op!(SkipUntilCharAnd, 5, rd_u32));
                    }
                    set_current!(current.wrapping_add(advance_by));
                    scan_tick!(scanned);
                }
                jump!(op!(SkipUntilCharAnd, 6, rd_u32))
            }
            B::SkipUntilBitInTable => {
                let cp_offset = op!(SkipUntilBitInTable, 0, rd_i16);
                let advance_by = op!(SkipUntilBitInTable, 1, rd_i16);
                let table = op!(SkipUntilBitInTable, 2, rd_table);
                let bounds = op!(SkipUntilBitInTable, 3, rd_i32);
                if let Some((read_start, steps)) =
                    fast_scan_range(current, cp_offset, advance_by, bounds, length)
                {
                    match scan_chunked(subject, read_start, steps, poll, |chunk| {
                        C::find_bit_in_table(chunk, table)
                    }) {
                        ScanOutcome::Match(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilBitInTable, 4, rd_u32));
                        }
                        ScanOutcome::NoMatch(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilBitInTable, 5, rd_u32));
                        }
                        ScanOutcome::Interrupted => return Outcome::Interrupted,
                    }
                }
                if let Some((first_read, last_read, steps)) =
                    fast_scan_strided_range(current, cp_offset, advance_by, bounds, length)
                {
                    let mut scanned = 0u32;
                    match scan_strided_bit_table(
                        subject,
                        first_read,
                        last_read,
                        steps,
                        advance_by,
                        table,
                        &mut scanned,
                        poll,
                    ) {
                        ScanOutcome::Match(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilBitInTable, 4, rd_u32));
                        }
                        ScanOutcome::NoMatch(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilBitInTable, 5, rd_u32));
                        }
                        ScanOutcome::Interrupted => return Outcome::Interrupted,
                    }
                }
                let mut scanned = 0u32;
                while in_bounds(current, bounds, length) {
                    current_char = at(subject, current.wrapping_add(cp_offset));
                    if check_bit_in_table(current_char, table) {
                        jump!(op!(SkipUntilBitInTable, 4, rd_u32));
                    }
                    set_current!(current.wrapping_add(advance_by));
                    scan_tick!(scanned);
                }
                jump!(op!(SkipUntilBitInTable, 5, rd_u32))
            }
            B::SkipUntilGtOrNotBitInTable => {
                let cp_offset = op!(SkipUntilGtOrNotBitInTable, 0, rd_i16);
                let advance_by = op!(SkipUntilGtOrNotBitInTable, 1, rd_i16);
                let character = op!(SkipUntilGtOrNotBitInTable, 2, rd_u16);
                let table = op!(SkipUntilGtOrNotBitInTable, 3, rd_table);
                let bounds = op!(SkipUntilGtOrNotBitInTable, 4, rd_i32);
                if let Some((read_start, steps)) =
                    fast_scan_range(current, cp_offset, advance_by, bounds, length)
                {
                    match scan_chunked(subject, read_start, steps, poll, |chunk| {
                        C::find_gt_or_not_bit_in_table(chunk, character, table)
                    }) {
                        ScanOutcome::Match(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilGtOrNotBitInTable, 5, rd_u32));
                        }
                        ScanOutcome::NoMatch(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilGtOrNotBitInTable, 6, rd_u32));
                        }
                        ScanOutcome::Interrupted => return Outcome::Interrupted,
                    }
                }
                let mut scanned = 0u32;
                while in_bounds(current, bounds, length) {
                    current_char = at(subject, current.wrapping_add(cp_offset));
                    if current_char > character || !check_bit_in_table(current_char, table) {
                        jump!(op!(SkipUntilGtOrNotBitInTable, 5, rd_u32));
                    }
                    set_current!(current.wrapping_add(advance_by));
                    scan_tick!(scanned);
                }
                jump!(op!(SkipUntilGtOrNotBitInTable, 6, rd_u32))
            }
            B::SkipUntilCharOrChar => {
                let cp_offset = op!(SkipUntilCharOrChar, 0, rd_i16);
                let advance_by = op!(SkipUntilCharOrChar, 1, rd_i16);
                let char1 = op!(SkipUntilCharOrChar, 2, rd_u16);
                let char2 = op!(SkipUntilCharOrChar, 3, rd_u16);
                let bounds = op!(SkipUntilCharOrChar, 4, rd_i32);
                if let Some((read_start, steps)) =
                    fast_scan_range(current, cp_offset, advance_by, bounds, length)
                {
                    match scan_chunked(subject, read_start, steps, poll, |chunk| {
                        C::find_char_or_char(chunk, char1, char2)
                    }) {
                        ScanOutcome::Match(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilCharOrChar, 5, rd_u32));
                        }
                        ScanOutcome::NoMatch(adv, ch) => {
                            set_current!(current + adv);
                            current_char = ch;
                            jump!(op!(SkipUntilCharOrChar, 6, rd_u32));
                        }
                        ScanOutcome::Interrupted => return Outcome::Interrupted,
                    }
                }
                let mut scanned = 0u32;
                while in_bounds(current, bounds, length) {
                    current_char = at(subject, current.wrapping_add(cp_offset));
                    if char1 == current_char || char2 == current_char {
                        jump!(op!(SkipUntilCharOrChar, 5, rd_u32));
                    }
                    set_current!(current.wrapping_add(advance_by));
                    scan_tick!(scanned);
                }
                jump!(op!(SkipUntilCharOrChar, 6, rd_u32))
            }
            B::SkipUntilOneOfMasked => {
                let cp_offset = op!(SkipUntilOneOfMasked, 0, rd_i16);
                let advance_by = op!(SkipUntilOneOfMasked, 1, rd_i16);
                let both_chars = op!(SkipUntilOneOfMasked, 2, rd_u32);
                let both_mask = op!(SkipUntilOneOfMasked, 3, rd_u32);
                let max_offset = op!(SkipUntilOneOfMasked, 4, rd_i32);
                let chars1 = op!(SkipUntilOneOfMasked, 5, rd_u32);
                let mask1 = op!(SkipUntilOneOfMasked, 6, rd_u32);
                let chars2 = op!(SkipUntilOneOfMasked, 7, rd_u32);
                let mask2 = op!(SkipUntilOneOfMasked, 8, rd_u32);
                let mut scanned = 0u32;
                while in_bounds(current, max_offset, length) {
                    current_char = load4(subject, current.wrapping_add(cp_offset));
                    if both_chars == current_char & both_mask {
                        if chars1 == current_char & mask1 {
                            jump!(op!(SkipUntilOneOfMasked, 9, rd_u32));
                        }
                        if chars2 == current_char & mask2 {
                            jump!(op!(SkipUntilOneOfMasked, 10, rd_u32));
                        }
                    }
                    set_current!(current.wrapping_add(advance_by));
                    scan_tick!(scanned);
                }
                jump!(op!(SkipUntilOneOfMasked, 11, rd_u32))
            }
            B::SkipUntilOneOfMasked3 => {
                let bc0_cp_offset = op!(SkipUntilOneOfMasked3, 0, rd_i16);
                let bc0_advance_by = op!(SkipUntilOneOfMasked3, 1, rd_i16);
                let bc0_table = op!(SkipUntilOneOfMasked3, 2, rd_table);
                let bc1_bounds = op!(SkipUntilOneOfMasked3, 3, rd_i32);
                let bc1_cp_offset = op!(SkipUntilOneOfMasked3, 5, rd_i16);
                let bc2_characters = op!(SkipUntilOneOfMasked3, 6, rd_u32);
                let bc2_mask = op!(SkipUntilOneOfMasked3, 7, rd_u32);
                let bc3_by = op!(SkipUntilOneOfMasked3, 8, rd_i16);
                let bc4_bounds = op!(SkipUntilOneOfMasked3, 9, rd_i32);
                let bc4_cp_offset = op!(SkipUntilOneOfMasked3, 10, rd_i16);
                let bc5_characters = op!(SkipUntilOneOfMasked3, 11, rd_u32);
                let bc5_mask = op!(SkipUntilOneOfMasked3, 12, rd_u32);
                let bc6_characters = op!(SkipUntilOneOfMasked3, 14, rd_u32);
                let bc6_mask = op!(SkipUntilOneOfMasked3, 15, rd_u32);
                let bc7_characters = op!(SkipUntilOneOfMasked3, 17, rd_u32);
                let bc7_mask = op!(SkipUntilOneOfMasked3, 18, rd_u32);
                let mut scanned = 0u32;
                loop {
                    // bc0: SkipUntilBitInTable (V8 checks the bounds with its cp_offset);
                    // on_match and on_no_match both go to bc1.
                    if let Some((read_start, steps)) = fast_scan_range(
                        current,
                        bc0_cp_offset,
                        bc0_advance_by,
                        bc0_cp_offset,
                        length,
                    ) {
                        match scan_chunked_with_scanned(
                            subject,
                            read_start,
                            steps,
                            &mut scanned,
                            poll,
                            |chunk| C::find_bit_in_table(chunk, bc0_table),
                        ) {
                            ScanOutcome::Match(adv, ch) | ScanOutcome::NoMatch(adv, ch) => {
                                set_current!(current + adv);
                                current_char = ch;
                            }
                            ScanOutcome::Interrupted => return Outcome::Interrupted,
                        }
                    } else if let Some((first_read, last_read, steps)) = fast_scan_strided_range(
                        current,
                        bc0_cp_offset,
                        bc0_advance_by,
                        bc0_cp_offset,
                        length,
                    ) {
                        match scan_strided_bit_table(
                            subject,
                            first_read,
                            last_read,
                            steps,
                            bc0_advance_by,
                            bc0_table,
                            &mut scanned,
                            poll,
                        ) {
                            ScanOutcome::Match(adv, ch) | ScanOutcome::NoMatch(adv, ch) => {
                                set_current!(current + adv);
                                current_char = ch;
                            }
                            ScanOutcome::Interrupted => return Outcome::Interrupted,
                        }
                    } else {
                        while in_bounds(current, bc0_cp_offset, length) {
                            current_char = at(subject, current.wrapping_add(bc0_cp_offset));
                            if check_bit_in_table(current_char, bc0_table) {
                                break;
                            }
                            set_current!(current.wrapping_add(bc0_advance_by));
                            scan_tick!(scanned);
                        }
                    }
                    // bc1: Load4CurrentChars.
                    if !in_bounds(current, bc1_bounds, length) {
                        jump!(op!(SkipUntilOneOfMasked3, 4, rd_u32));
                    }
                    current_char = load4(subject, current.wrapping_add(bc1_cp_offset));
                    // bc2: AndCheck4Chars, on_equal to bc4; bc4: Load4CurrentChars, on_failure
                    // to bc3.
                    if bc2_characters == current_char & bc2_mask
                        && in_bounds(current, bc4_bounds, length)
                    {
                        current_char = load4(subject, current.wrapping_add(bc4_cp_offset));
                        // bc5, bc6: AndCheck4Chars.
                        if bc5_characters == current_char & bc5_mask {
                            jump!(op!(SkipUntilOneOfMasked3, 13, rd_u32));
                        }
                        if bc6_characters == current_char & bc6_mask {
                            jump!(op!(SkipUntilOneOfMasked3, 16, rd_u32));
                        }
                        // bc7: AndCheckNot4Chars; on_not_equal goes to bc3.
                        if bc7_characters == current_char & bc7_mask {
                            jump!(op!(SkipUntilOneOfMasked3, 19, rd_u32));
                        }
                    }
                    // bc3: AdvanceCpAndGoto back to bc0.
                    set_current!(current.wrapping_add(bc3_by));
                    scan_tick!(scanned);
                }
            }
        }
    }
}
