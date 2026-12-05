// Copyright 2011 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-interpreter.cc (RawMatch, the bytecode handlers,
// CheckSpecialClassRanges, BackRefMatchesNoCase, Load2Characters, Load4Characters) and
// src/regexp/regexp-macro-assembler.cc (CaseInsensitiveCompareNonUnicode,
// CaseInsensitiveCompareUnicode) at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! A test-only runner of RX1 bytecode: the meaning of each bytecode as V8's interpreter
//! gives it, with a step budget and no speed. Port step 5 brings the real interpreter; this
//! one lets the step-4 tests run the bytecode the code generator makes.
//!
//! ```text
//! registers: all -1; backtrack stack: empty; position = start;
//!   current character = the one before the start ('\n' at 0)
//! loop: decode the bytecode at pc, do it, go to the next one or to a jump target
//!   Succeed -> the capture registers; Fail -> no match; budget spent -> Err
//! ```

use super::{Bytecode, Code, StandardCharacterSet, bit_table, check_bit_in_table, operand};
use crate::special_case::{self, Mode};

/// The groups of a match (`None` for an unset group), `None` for no match.
pub(crate) type Groups = Option<Vec<Option<(usize, usize)>>>;

/// V8 `IndexIsInBounds`: `0 <= index < length`.
fn in_bounds(index: i64, length: i64) -> bool {
    (0..length).contains(&index)
}

/// V8 `RegExpMacroAssembler::word_character_map`: `[0-9A-Z_a-z]`.
fn is_word(c: u32) -> bool {
    matches!(c, 0x30..=0x39 | 0x41..=0x5a | 0x5f | 0x61..=0x7a)
}

/// V8 `CheckSpecialClassRanges<Char>` of the interpreter.
fn check_special_class_ranges(c: u32, set: StandardCharacterSet, one_byte: bool) -> bool {
    match set {
        StandardCharacterSet::Whitespace => {
            assert!(one_byte, "\\s is a special class only one-byte");
            c == 0x20 || (0x09..=0x0d).contains(&c) || c == 0xa0
        }
        StandardCharacterSet::NotWhitespace => unreachable!("\\S is never a special class"),
        StandardCharacterSet::Word => (one_byte || c <= 0x7a) && is_word(c),
        StandardCharacterSet::NotWord => (!one_byte && c > 0x7a) || !is_word(c),
        StandardCharacterSet::Digit => (0x30..=0x39).contains(&c),
        StandardCharacterSet::NotDigit => !(0x30..=0x39).contains(&c),
        StandardCharacterSet::LineTerminator => {
            c == 0x0a || c == 0x0d || (!one_byte && (c == 0x2028 || c == 0x2029))
        }
        StandardCharacterSet::NotLineTerminator => {
            c != 0x0a && c != 0x0d && (one_byte || (c != 0x2028 && c != 0x2029))
        }
        StandardCharacterSet::Everything => true,
    }
}

/// `U16_NEXT` with a bound: the code point at `i` and the index after it.
fn next_code_point(s: &[u16], i: usize) -> (u32, usize) {
    let c = s[i];
    if (0xd800..=0xdbff).contains(&c) && i + 1 < s.len() && (0xdc00..=0xdfff).contains(&s[i + 1]) {
        let cp = 0x10000 + ((u32::from(c) - 0xd800) << 10) + (u32::from(s[i + 1]) - 0xdc00);
        (cp, i + 2)
    } else {
        (u32::from(c), i + 1)
    }
}

/// V8 `BackRefMatchesNoCase` (Latin-1 form, and the two-byte form through
/// `CaseInsensitiveCompare*`).
fn back_ref_matches_no_case(a: &[u16], b: &[u16], unicode: bool, one_byte: bool) -> bool {
    if one_byte {
        // The unicode flag makes no difference for Latin-1.
        return a.iter().zip(b).all(|(&x, &y)| {
            let (x, y) = (u32::from(x), u32::from(y));
            if x == y {
                return true;
            }
            let (x, y) = (x | 0x20, y | 0x20);
            x == y && ((0x61..=0x7a).contains(&x) || ((0xe0..=0xfe).contains(&x) && x != 0xf7))
        });
    }
    if !unicode {
        return a.iter().zip(b).all(|(&x, &y)| {
            x == y
                || special_case::equivalence_key(u32::from(x), Mode::NonUnicode)
                    == special_case::equivalence_key(u32::from(y), Mode::NonUnicode)
        });
    }
    let (mut i1, mut i2) = (0, 0);
    while i1 < a.len() {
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

/// Runs `code` on `subject` from position 0 (V8 `IrregexpInterpreter::MatchInternal` with
/// start position 0): the groups, or `Err` when `budget` bytecodes ran without an end.
pub(crate) fn exec(code: &Code, subject: &[u16], budget: u64) -> Result<Groups, ()> {
    exec_at(code, subject, 0, budget)
}

/// As [`exec`], from position `start` (at most the subject length): V8 `MatchInternal` starts
/// `RawMatch` at `start_position` with the character before it as the current character
/// (`'\n'` at 0). `CheckAtStart` still tests the absolute index 0.
pub(crate) fn exec_at(
    code: &Code,
    subject: &[u16],
    start: usize,
    budget: u64,
) -> Result<Groups, ()> {
    assert!(start <= subject.len(), "the start is in the subject");
    let one_byte = code.one_byte;
    if one_byte {
        assert!(
            subject.iter().all(|&c| c <= 0xff),
            "a one-byte program needs Latin-1"
        );
    }
    let bytes = &code.bytes;
    let length = subject.len() as i64;
    let at = |i: i64| -> u32 { u32::from(subject[usize::try_from(i).expect("in the subject")]) };
    let load2 = |i: i64| -> u32 { at(i) | (at(i + 1) << if one_byte { 8 } else { 16 }) };
    let load4 = |i: i64| -> u32 {
        assert!(one_byte, "4 characters only one-byte");
        at(i) | (at(i + 1) << 8) | (at(i + 2) << 16) | (at(i + 3) << 24)
    };
    let mut registers = vec![-1i64; code.register_count as usize];
    let mut stack: Vec<i64> = Vec::new();
    let mut current = i64::try_from(start).expect("a start in the subject");
    // The character before the start position ('\n' at 0).
    let mut current_char: u32 = if start > 0 {
        u32::from(subject[start - 1])
    } else {
        0x0a
    };
    let mut pc = 0usize;
    let mut steps = 0u64;
    loop {
        steps += 1;
        if steps > budget {
            return Err(());
        }
        let bc = Bytecode::from_byte(bytes[pc]).expect("a valid bytecode");
        let here = pc;
        let op = |i: usize| operand(bytes, here, bc, i);
        let target = |i: usize| usize::try_from(op(i)).expect("a jump target");
        let reg = |i: usize| usize::try_from(op(i)).expect("a register");
        let mut next = pc + bc.size();
        // Jump to operand `i` if `cond`.
        macro_rules! jump_if {
            ($cond:expr, $i:expr) => {
                if $cond {
                    next = target($i);
                }
            };
        }
        match bc {
            Bytecode::Break => panic!("Break at {pc}"),
            Bytecode::PushCurrentPosition => stack.push(current),
            Bytecode::PushBacktrack => stack.push(op(0)),
            Bytecode::WriteCurrentPositionToRegister => registers[reg(0)] = current + op(1),
            Bytecode::ReadCurrentPositionFromRegister => current = registers[reg(0)],
            Bytecode::WriteStackPointerToRegister => registers[reg(0)] = stack.len() as i64,
            Bytecode::ReadStackPointerFromRegister => {
                let sp = usize::try_from(registers[reg(0)]).expect("a stack pointer");
                assert!(sp <= stack.len(), "the stack pointer moves up");
                stack.truncate(sp);
            }
            Bytecode::SetRegister => registers[reg(0)] = op(1),
            Bytecode::ClearRegisters => registers[reg(0)..=reg(1)].fill(-1),
            Bytecode::AdvanceRegister => registers[reg(0)] += op(1),
            Bytecode::PopCurrentPosition => current = stack.pop().expect("a position"),
            Bytecode::PushRegister => stack.push(registers[reg(0)]),
            Bytecode::PopRegister => registers[reg(0)] = stack.pop().expect("a register value"),
            Bytecode::Fail => return Ok(None),
            Bytecode::Succeed => {
                let n = code.capture_count as usize + 1;
                return Ok(Some(
                    (0..n)
                        .map(|i| {
                            let (s, e) = (registers[2 * i], registers[2 * i + 1]);
                            (s >= 0 && e >= 0).then_some((s as usize, e as usize))
                        })
                        .collect(),
                ));
            }
            Bytecode::AdvanceCurrentPosition => current += op(0),
            Bytecode::GoTo => next = target(0),
            Bytecode::LoadCurrentCharacter => {
                if in_bounds(current + op(1), length) {
                    current_char = at(current + op(0));
                } else {
                    next = target(2);
                }
            }
            Bytecode::CheckPosition => {
                let pos = current + op(0);
                jump_if!(pos >= length || pos < 0, 1);
            }
            Bytecode::CheckSpecialClassRanges => {
                let set = StandardCharacterSet::from_byte(op(0) as u8).expect("a set");
                jump_if!(!check_special_class_ranges(current_char, set, one_byte), 1);
            }
            Bytecode::CheckCharacter | Bytecode::Check4Chars => {
                jump_if!(op(0) as u32 == current_char, 1);
            }
            Bytecode::CheckNotCharacter | Bytecode::CheckNot4Chars => {
                jump_if!(op(0) as u32 != current_char, 1);
            }
            Bytecode::CheckCharacterAfterAnd | Bytecode::AndCheck4Chars => {
                jump_if!(op(0) as u32 == current_char & op(1) as u32, 2);
            }
            Bytecode::CheckNotCharacterAfterAnd | Bytecode::AndCheckNot4Chars => {
                jump_if!(op(0) as u32 != current_char & op(1) as u32, 2);
            }
            Bytecode::CheckNotCharacterAfterMinusAnd => {
                let v = current_char.wrapping_sub(op(1) as u32) & op(2) as u32;
                jump_if!(op(0) as u32 != v, 3);
            }
            Bytecode::CheckCharacterInRange => {
                jump_if!((op(0) as u32..=op(1) as u32).contains(&current_char), 2);
            }
            Bytecode::CheckCharacterNotInRange => {
                jump_if!(!(op(0) as u32..=op(1) as u32).contains(&current_char), 2);
            }
            Bytecode::CheckCharacterLT => jump_if!(current_char < op(0) as u32, 1),
            Bytecode::CheckCharacterGT => jump_if!(current_char > op(0) as u32, 1),
            Bytecode::IfRegisterLT => jump_if!(registers[reg(0)] < op(1), 2),
            Bytecode::IfRegisterGE => jump_if!(registers[reg(0)] >= op(1), 2),
            Bytecode::IfRegisterEqPos => jump_if!(registers[reg(0)] == current, 1),
            Bytecode::CheckAtStart => jump_if!(current + op(0) == 0, 1),
            Bytecode::CheckNotAtStart => jump_if!(current + op(0) != 0, 1),
            Bytecode::CheckFixedLengthLoop => {
                if stack.last() == Some(&current) {
                    stack.pop();
                    next = target(0);
                }
            }
            Bytecode::SetCurrentPositionFromEnd => {
                if length - current > op(0) {
                    current = length - op(0);
                    current_char = at(current - 1);
                }
            }
            Bytecode::Backtrack => {
                next = usize::try_from(stack.pop().expect("a backtrack target"))
                    .expect("a jump target");
            }
            Bytecode::LoadCurrentCharacterUnchecked => current_char = at(current + op(0)),
            Bytecode::CheckBitInTable => {
                let table = bit_table(bytes, here, bc, 1);
                jump_if!(check_bit_in_table(current_char, table), 0);
            }
            Bytecode::Load2CurrentChars => {
                if in_bounds(current + op(1), length) {
                    current_char = load2(current + op(0));
                } else {
                    next = target(2);
                }
            }
            Bytecode::Load2CurrentCharsUnchecked => current_char = load2(current + op(0)),
            Bytecode::Load4CurrentChars => {
                if in_bounds(current + op(1), length) {
                    current_char = load4(current + op(0));
                } else {
                    next = target(2);
                }
            }
            Bytecode::Load4CurrentCharsUnchecked => current_char = load4(current + op(0)),
            Bytecode::AdvanceCpAndGoto => {
                current += op(0);
                next = target(1);
            }
            Bytecode::CheckNotBackRef
            | Bytecode::CheckNotBackRefNoCase
            | Bytecode::CheckNotBackRefNoCaseUnicode
            | Bytecode::CheckNotBackRefBackward
            | Bytecode::CheckNotBackRefNoCaseBackward
            | Bytecode::CheckNotBackRefNoCaseUnicodeBackward => {
                let backward = matches!(
                    bc,
                    Bytecode::CheckNotBackRefBackward
                        | Bytecode::CheckNotBackRefNoCaseBackward
                        | Bytecode::CheckNotBackRefNoCaseUnicodeBackward
                );
                let no_case = !matches!(
                    bc,
                    Bytecode::CheckNotBackRef | Bytecode::CheckNotBackRefBackward
                );
                let unicode = matches!(
                    bc,
                    Bytecode::CheckNotBackRefNoCaseUnicode
                        | Bytecode::CheckNotBackRefNoCaseUnicodeBackward
                );
                let from = registers[reg(0)];
                let len = registers[reg(0) + 1] - from;
                if from >= 0 && len > 0 {
                    let start = if backward { current - len } else { current };
                    let fits = if backward {
                        start >= 0
                    } else {
                        current + len <= length
                    };
                    let equal = fits && {
                        let (f, s, l) = (from as usize, start as usize, len as usize);
                        let (a, b) = (&subject[f..f + l], &subject[s..s + l]);
                        if no_case {
                            back_ref_matches_no_case(a, b, unicode, one_byte)
                        } else {
                            a == b
                        }
                    };
                    if equal {
                        current = if backward {
                            current - len
                        } else {
                            current + len
                        };
                    } else {
                        next = target(1);
                    }
                }
            }
            Bytecode::SkipUntilChar
            | Bytecode::SkipUntilCharAnd
            | Bytecode::SkipUntilBitInTable
            | Bytecode::SkipUntilGtOrNotBitInTable
            | Bytecode::SkipUntilCharOrChar => {
                // Operands: cp_offset, advance_by, the test operands, bounds_check_offset,
                // on_match, on_no_match.
                let count = bc.operands().len();
                let (cp_offset, advance_by) = (op(0), op(1));
                let bounds_check_offset = op(count - 3);
                next = target(count - 1);
                while in_bounds(current + bounds_check_offset, length) {
                    current_char = at(current + cp_offset);
                    let hit = match bc {
                        Bytecode::SkipUntilChar => op(2) as u32 == current_char,
                        Bytecode::SkipUntilCharAnd => op(2) as u32 == current_char & op(3) as u32,
                        Bytecode::SkipUntilBitInTable => {
                            check_bit_in_table(current_char, bit_table(bytes, here, bc, 2))
                        }
                        Bytecode::SkipUntilGtOrNotBitInTable => {
                            current_char > op(2) as u32
                                || !check_bit_in_table(current_char, bit_table(bytes, here, bc, 3))
                        }
                        _ => op(2) as u32 == current_char || op(3) as u32 == current_char,
                    };
                    if hit {
                        next = target(count - 2);
                        break;
                    }
                    current += advance_by;
                }
            }
            Bytecode::SkipUntilOneOfMasked => {
                let (cp_offset, advance_by) = (op(0), op(1));
                let (both_chars, both_mask) = (op(2) as u32, op(3) as u32);
                let max_offset = op(4);
                let (chars1, mask1, chars2, mask2) =
                    (op(5) as u32, op(6) as u32, op(7) as u32, op(8) as u32);
                next = target(11);
                while in_bounds(current + max_offset, length) {
                    current_char = load4(current + cp_offset);
                    if both_chars == current_char & both_mask {
                        if chars1 == current_char & mask1 {
                            next = target(9);
                            break;
                        }
                        if chars2 == current_char & mask2 {
                            next = target(10);
                            break;
                        }
                    }
                    current += advance_by;
                }
            }
            Bytecode::SkipUntilOneOfMasked3 => {
                let (bc0_cp_offset, bc0_advance_by) = (op(0), op(1));
                let bc0_table = bit_table(bytes, here, bc, 2);
                let (bc1_bounds, bc1_cp_offset) = (op(3), op(5));
                let (bc2_characters, bc2_mask, bc3_by) = (op(6) as u32, op(7) as u32, op(8));
                let (bc4_bounds, bc4_cp_offset) = (op(9), op(10));
                let (bc5_characters, bc5_mask) = (op(11) as u32, op(12) as u32);
                let (bc6_characters, bc6_mask) = (op(14) as u32, op(15) as u32);
                let (bc7_characters, bc7_mask) = (op(17) as u32, op(18) as u32);
                next = loop {
                    steps += 1;
                    if steps > budget {
                        return Err(());
                    }
                    // bc0: SkipUntilBitInTable (V8 tests the bounds with its cp_offset).
                    while in_bounds(current + bc0_cp_offset, length) {
                        current_char = at(current + bc0_cp_offset);
                        if check_bit_in_table(current_char, bc0_table) {
                            break;
                        }
                        current += bc0_advance_by;
                    }
                    // bc1: Load4CurrentChars.
                    if !in_bounds(current + bc1_bounds, length) {
                        break target(4);
                    }
                    current_char = load4(current + bc1_cp_offset);
                    // bc2: AndCheck4Chars, to bc4.
                    if bc2_characters == current_char & bc2_mask {
                        // bc4: Load4CurrentChars, on failure to bc3.
                        if !in_bounds(current + bc4_bounds, length) {
                            current += bc3_by;
                            continue;
                        }
                        current_char = load4(current + bc4_cp_offset);
                        if bc5_characters == current_char & bc5_mask {
                            break target(13);
                        }
                        if bc6_characters == current_char & bc6_mask {
                            break target(16);
                        }
                        // bc7: AndCheckNot4Chars, on not equal to bc3.
                        if bc7_characters == current_char & bc7_mask {
                            break target(19);
                        }
                    }
                    // bc3: AdvanceCpAndGoto back to bc0.
                    current += bc3_by;
                };
            }
        }
        assert!(
            (0..=length).contains(&current),
            "the position {current} left the subject"
        );
        pc = next;
    }
}
