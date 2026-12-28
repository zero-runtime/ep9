// Copyright 2011 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-bytecodes.h (the bytecode list, the operand
// types, the flags), src/regexp/regexp-bytecodes-inl.h (the operand layout) and
// src/regexp/regexp-bytecodes.cc (the disassembler) at
// 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The RX1 bytecode (port step 4, docs/plan/04-execution.md section 3): V8's irregexp
//! bytecode with V8's byte layout.
//!
//! ```text
//! one bytecode = 1 byte code + operands, 4-byte aligned (V8 kBytecodeAlignment)
//!   each operand is aligned to its own size; an operand that does not fit in the rest of
//!   a 4-byte block starts the next block; a bit table (16 bytes) is byte aligned
//!
//!   LoadCurrentCharacter   [bc][ - ][cp_offset:i16][bounds_check_offset:i32][on_failure:u32]
//!                           0    1    2..4           4..8                     8..12
//! ```
//!
//! Values are little-endian. A jump target is the byte offset of a bytecode in the same
//! array. The bytecode list has the 3 groups of V8: the basic bytecodes (one per
//! `RegExpMacroAssembler` call), the special ones (the generator picks them), and the ones only
//! the peephole pass makes (`peephole.rs`), which fuse a scan loop into one bytecode.
//!
//! Step 4 writes the bytecode ([`crate::compiler::Program::assemble`]); step 5 runs it (the
//! interpreter, `regexp-interpreter.cc`). The unit tests run it with a small reference runner
//! (`runner.rs`, test only).

pub(crate) mod generator;
pub(crate) mod peephole;
#[cfg(test)]
pub(crate) mod runner;

pub use generator::BytecodeGenerator;

use std::borrow::Cow;
use std::fmt::Write as _;

/// V8 `RegExpMacroAssembler::kMaxCPOffset`: the largest offset from the current position.
pub const MAX_CP_OFFSET: i32 = (1 << 15) - 1;
/// V8 `RegExpMacroAssembler::kMinCPOffset` (so a negated valid offset is valid too).
pub const MIN_CP_OFFSET: i32 = -MAX_CP_OFFSET;
/// V8 `RegExpMacroAssembler::kMaxEatsAtLeastValue`.
pub const MAX_EATS_AT_LEAST_VALUE: i32 = 255;
/// V8 `RegExpMacroAssembler::kTableSize`: a bit table has one bit per code unit modulo 128.
pub const TABLE_SIZE: usize = 128;
/// V8 `RegExpMacroAssembler::kTableMask`.
pub const TABLE_MASK: u32 = TABLE_SIZE as u32 - 1;
/// V8 `kBytecodeAlignment`.
pub const BYTECODE_ALIGNMENT: usize = 4;
/// The size of a bit table operand (one bit per entry of a 128-entry table).
pub const BIT_TABLE_BYTES: usize = TABLE_SIZE / 8;

/// V8 `StandardCharacterSet`: the classes `CheckSpecialClassRanges` tests (the byte value is
/// V8's character code of the set).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum StandardCharacterSet {
    /// `\s`.
    Whitespace = b's',
    /// `\S`.
    NotWhitespace = b'S',
    /// `\w`.
    Word = b'w',
    /// `\W`.
    NotWord = b'W',
    /// `\d`.
    Digit = b'd',
    /// `\D`.
    NotDigit = b'D',
    /// The line terminators (the inverse of `.`).
    LineTerminator = b'n',
    /// `.` without `s`.
    NotLineTerminator = b'.',
    /// Every code unit (`.` with `s`).
    Everything = b'*',
}

impl StandardCharacterSet {
    /// The set of a byte value, if the byte names one.
    #[must_use]
    pub const fn from_byte(b: u8) -> Option<StandardCharacterSet> {
        Some(match b {
            b's' => StandardCharacterSet::Whitespace,
            b'S' => StandardCharacterSet::NotWhitespace,
            b'w' => StandardCharacterSet::Word,
            b'W' => StandardCharacterSet::NotWord,
            b'd' => StandardCharacterSet::Digit,
            b'D' => StandardCharacterSet::NotDigit,
            b'n' => StandardCharacterSet::LineTerminator,
            b'.' => StandardCharacterSet::NotLineTerminator,
            b'*' => StandardCharacterSet::Everything,
            _ => return None,
        })
    }
}

/// V8 `RegExpMacroAssembler::StackCheckFlag`: a push that also checks the stack limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StackCheck {
    /// No check.
    No,
    /// Check the backtrack stack limit.
    Check,
}

/// V8 `BytecodeOperandType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OperandType {
    /// `int16_t`.
    Int16,
    /// `int32_t`.
    Int32,
    /// `uint32_t`.
    Uint32,
    /// One code unit (`uc16`).
    Char,
    /// The byte offset of a bytecode (`uint32_t`).
    JumpTarget,
    /// An offset from the current position (`int16_t`, [`MIN_CP_OFFSET`]..=[`MAX_CP_OFFSET`]).
    Offset,
    /// The offset a load checks against the subject end (`int32_t`).
    BoundsCheckOffset,
    /// A register index (`uint16_t`).
    Register,
    /// A [`StackCheck`] (one byte).
    StackCheckFlag,
    /// A [`StandardCharacterSet`] (one byte).
    StandardCharacterSet,
    /// A 128-bit table (16 bytes).
    BitTable,
}

impl OperandType {
    /// The size in bytes (V8 `Bytecodes::Size(BytecodeOperandType)`).
    #[must_use]
    pub const fn size(self) -> usize {
        match self {
            OperandType::StackCheckFlag | OperandType::StandardCharacterSet => 1,
            OperandType::Int16
            | OperandType::Char
            | OperandType::Offset
            | OperandType::Register => 2,
            OperandType::Int32
            | OperandType::Uint32
            | OperandType::JumpTarget
            | OperandType::BoundsCheckOffset => 4,
            OperandType::BitTable => BIT_TABLE_BYTES,
        }
    }

    /// The alignment: the size, except a bit table (byte aligned).
    #[must_use]
    pub const fn alignment(self) -> usize {
        match self {
            OperandType::BitTable => 1,
            other => other.size(),
        }
    }
}

/// V8 `BytecodeFlag::kNoFallthrough`: the bytecode ends or jumps.
pub const FLAG_NO_FALLTHROUGH: u8 = 1 << 0;
/// V8 `kNoBranchDespiteJumpTargetOperand`.
pub const FLAG_NO_BRANCH_DESPITE_JUMP_TARGET: u8 = 1 << 1;
/// V8 `kLoadsCC`: loads the current character.
pub const FLAG_LOADS_CC: u8 = 1 << 2;
/// V8 `kUsesCC`: reads the current character.
pub const FLAG_USES_CC: u8 = 1 << 3;

/// The most operands of one bytecode (`SkipUntilOneOfMasked3`).
pub const MAX_OPERANDS: usize = 20;

macro_rules! bytecodes {
    ($( $name:ident ( $( $op:ident : $ty:ident ),* ) [ $( $flag:ident ),* ] ; )*) => {
        /// V8 `Bytecode`: the RX1 bytecodes, in V8's order (so the byte values are V8's).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Bytecode {
            $(
                #[doc = concat!("V8 `k", stringify!($name), "`.")]
                $name,
            )*
        }

        impl Bytecode {
            /// Every bytecode, by byte value.
            pub const ALL: &[Bytecode] = &[$(Bytecode::$name),*];

            /// The operand names and types, in order.
            #[must_use]
            pub const fn operands(self) -> &'static [(&'static str, OperandType)] {
                match self {
                    $(Bytecode::$name => &[$((stringify!($op), OperandType::$ty)),*],)*
                }
            }

            /// The name (V8 `Bytecodes::Name`).
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Bytecode::$name => stringify!($name),)*
                }
            }

            /// The flags (`FLAG_*`, V8 `Bytecodes::Flags`).
            #[must_use]
            pub const fn flags(self) -> u8 {
                let list: &[u8] = match self {
                    $(Bytecode::$name => &[$($flag),*],)*
                };
                let mut flags = 0;
                let mut i = 0;
                while i < list.len() {
                    flags |= list[i];
                    i += 1;
                }
                flags
            }
        }
    };
}

bytecodes! {
    // The invalid bytecode: a jump to offset 0 is never valid (V8 INVALID_BYTECODE_LIST).
    Break() [];
    // V8 BASIC_BYTECODE_LIST.
    PushCurrentPosition() [];
    PushBacktrack(label: JumpTarget) [FLAG_NO_BRANCH_DESPITE_JUMP_TARGET];
    WriteCurrentPositionToRegister(register_index: Register, cp_offset: Offset) [];
    ReadCurrentPositionFromRegister(register_index: Register) [];
    WriteStackPointerToRegister(register_index: Register) [];
    ReadStackPointerFromRegister(register_index: Register) [];
    SetRegister(register_index: Register, value: Int32) [];
    ClearRegisters(from_register: Register, to_register: Register) [];
    AdvanceRegister(register_index: Register, by: Offset) [];
    PopCurrentPosition() [];
    PushRegister(register_index: Register, stack_check: StackCheckFlag) [];
    PopRegister(register_index: Register) [];
    Fail() [FLAG_NO_FALLTHROUGH];
    Succeed() [FLAG_NO_FALLTHROUGH];
    AdvanceCurrentPosition(by: Offset) [];
    GoTo(label: JumpTarget) [FLAG_NO_FALLTHROUGH];
    LoadCurrentCharacter(cp_offset: Offset, bounds_check_offset: BoundsCheckOffset,
        on_failure: JumpTarget) [FLAG_LOADS_CC];
    CheckPosition(cp_offset: Offset, on_failure: JumpTarget) [];
    CheckSpecialClassRanges(character_set: StandardCharacterSet, on_no_match: JumpTarget)
        [FLAG_USES_CC];
    CheckCharacter(character: Char, on_equal: JumpTarget) [FLAG_USES_CC];
    CheckNotCharacter(character: Char, on_not_equal: JumpTarget) [FLAG_USES_CC];
    CheckCharacterAfterAnd(character: Char, mask: Uint32, on_equal: JumpTarget) [FLAG_USES_CC];
    CheckNotCharacterAfterAnd(character: Char, mask: Uint32, on_not_equal: JumpTarget)
        [FLAG_USES_CC];
    CheckNotCharacterAfterMinusAnd(character: Char, minus: Char, mask: Char,
        on_not_equal: JumpTarget) [FLAG_USES_CC];
    CheckCharacterInRange(from: Char, to: Char, on_in_range: JumpTarget) [FLAG_USES_CC];
    CheckCharacterNotInRange(from: Char, to: Char, on_not_in_range: JumpTarget) [FLAG_USES_CC];
    CheckCharacterLT(limit: Char, on_less: JumpTarget) [FLAG_USES_CC];
    CheckCharacterGT(limit: Char, on_greater: JumpTarget) [FLAG_USES_CC];
    IfRegisterLT(register_index: Register, comparand: Int32, on_less_than: JumpTarget) [];
    IfRegisterGE(register_index: Register, comparand: Int32, on_greater_or_equal: JumpTarget) [];
    IfRegisterEqPos(register_index: Register, on_eq: JumpTarget) [];
    CheckAtStart(cp_offset: Offset, on_at_start: JumpTarget) [];
    CheckNotAtStart(cp_offset: Offset, on_not_at_start: JumpTarget) [];
    CheckFixedLengthLoop(on_tos_equals_current_position: JumpTarget) [];
    SetCurrentPositionFromEnd(by: Offset) [];
    // V8 SPECIAL_BYTECODE_LIST.
    Backtrack(return_code: Int16) [FLAG_NO_FALLTHROUGH];
    LoadCurrentCharacterUnchecked(cp_offset: Offset) [FLAG_LOADS_CC];
    CheckBitInTable(on_bit_set: JumpTarget, table: BitTable) [FLAG_USES_CC];
    Load2CurrentChars(cp_offset: Offset, bounds_check_offset: BoundsCheckOffset,
        on_failure: JumpTarget) [FLAG_LOADS_CC];
    Load2CurrentCharsUnchecked(cp_offset: Offset) [FLAG_LOADS_CC];
    Load4CurrentChars(cp_offset: Offset, bounds_check_offset: BoundsCheckOffset,
        on_failure: JumpTarget) [FLAG_LOADS_CC];
    Load4CurrentCharsUnchecked(cp_offset: Offset) [FLAG_LOADS_CC];
    Check4Chars(characters: Uint32, on_equal: JumpTarget) [FLAG_USES_CC];
    CheckNot4Chars(characters: Uint32, on_not_equal: JumpTarget) [FLAG_USES_CC];
    AndCheck4Chars(characters: Uint32, mask: Uint32, on_equal: JumpTarget) [FLAG_USES_CC];
    AndCheckNot4Chars(characters: Uint32, mask: Uint32, on_not_equal: JumpTarget)
        [FLAG_USES_CC];
    AdvanceCpAndGoto(by: Offset, on_goto: JumpTarget) [FLAG_NO_FALLTHROUGH];
    CheckNotBackRef(start_reg: Register, on_not_equal: JumpTarget) [];
    CheckNotBackRefNoCase(start_reg: Register, on_not_equal: JumpTarget) [];
    CheckNotBackRefNoCaseUnicode(start_reg: Register, on_not_equal: JumpTarget) [];
    CheckNotBackRefBackward(start_reg: Register, on_not_equal: JumpTarget) [];
    CheckNotBackRefNoCaseBackward(start_reg: Register, on_not_equal: JumpTarget) [];
    CheckNotBackRefNoCaseUnicodeBackward(start_reg: Register, on_not_equal: JumpTarget) [];
    // V8 PEEPHOLE_BYTECODE_LIST.
    SkipUntilBitInTable(cp_offset: Offset, advance_by: Offset, table: BitTable,
        bounds_check_offset: BoundsCheckOffset, on_match: JumpTarget, on_no_match: JumpTarget)
        [FLAG_LOADS_CC];
    SkipUntilCharAnd(cp_offset: Offset, advance_by: Offset, character: Char, mask: Uint32,
        bounds_check_offset: BoundsCheckOffset, on_match: JumpTarget, on_no_match: JumpTarget)
        [FLAG_LOADS_CC];
    SkipUntilChar(cp_offset: Offset, advance_by: Offset, character: Char,
        bounds_check_offset: BoundsCheckOffset, on_match: JumpTarget, on_no_match: JumpTarget)
        [FLAG_LOADS_CC];
    SkipUntilCharOrChar(cp_offset: Offset, advance_by: Offset, char1: Char, char2: Char,
        bounds_check_offset: BoundsCheckOffset, on_match: JumpTarget, on_no_match: JumpTarget)
        [FLAG_LOADS_CC];
    SkipUntilGtOrNotBitInTable(cp_offset: Offset, advance_by: Offset, character: Char,
        table: BitTable, bounds_check_offset: BoundsCheckOffset, on_match: JumpTarget,
        on_no_match: JumpTarget) [FLAG_LOADS_CC];
    SkipUntilOneOfMasked(cp_offset: Offset, advance_by: Offset, both_chars: Uint32,
        both_mask: Uint32, max_offset: BoundsCheckOffset, chars1: Uint32, mask1: Uint32,
        chars2: Uint32, mask2: Uint32, on_match1: JumpTarget, on_match2: JumpTarget,
        on_failure: JumpTarget) [FLAG_LOADS_CC];
    SkipUntilOneOfMasked3(bc0_cp_offset: Offset, bc0_advance_by: Offset, bc0_table: BitTable,
        bc1_bounds_check_offset: BoundsCheckOffset, bc1_on_failure: JumpTarget,
        bc1_cp_offset: Offset, bc2_characters: Uint32, bc2_mask: Uint32, bc3_by: Offset,
        bc4_bounds_check_offset: BoundsCheckOffset, bc4_cp_offset: Offset,
        bc5_characters: Uint32, bc5_mask: Uint32, bc5_on_equal: JumpTarget,
        bc6_characters: Uint32, bc6_mask: Uint32, bc6_on_equal: JumpTarget,
        bc7_characters: Uint32, bc7_mask: Uint32, fallthrough_jump_target: JumpTarget)
        [FLAG_LOADS_CC];
}

/// The byte layout of one bytecode (V8 `BytecodeOperandsTraits`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The byte offset of each operand from the start of the bytecode.
    pub offsets: [u8; MAX_OPERANDS],
    /// The operand count.
    pub count: u8,
    /// The size in bytes (a multiple of 4).
    pub size: u8,
}

/// V8 `CalculateAlignedOffsets`: the first operand after the byte code; each operand
/// aligned to its alignment; one that does not fit in the rest of its 4-byte block starts
/// the next block.
const fn layout_of(bc: Bytecode) -> Layout {
    let ops = bc.operands();
    let mut offsets = [0u8; MAX_OPERANDS];
    let mut offset = 1usize;
    let mut i = 0;
    while i < ops.len() {
        let size = ops[i].1.size();
        let align = ops[i].1.alignment();
        offset = offset.div_ceil(align) * align;
        if (offset % BYTECODE_ALIGNMENT) + size > BYTECODE_ALIGNMENT {
            offset = offset.div_ceil(BYTECODE_ALIGNMENT) * BYTECODE_ALIGNMENT;
        }
        offsets[i] = offset as u8;
        offset += size;
        i += 1;
    }
    let end = if ops.is_empty() { 1 } else { offset };
    Layout {
        offsets,
        count: ops.len() as u8,
        size: (end.div_ceil(BYTECODE_ALIGNMENT) * BYTECODE_ALIGNMENT) as u8,
    }
}

const fn all_layouts() -> [Layout; Bytecode::ALL.len()] {
    let empty = Layout {
        offsets: [0; MAX_OPERANDS],
        count: 0,
        size: 0,
    };
    let mut out = [empty; Bytecode::ALL.len()];
    let mut i = 0;
    while i < Bytecode::ALL.len() {
        out[i] = layout_of(Bytecode::ALL[i]);
        i += 1;
    }
    out
}

const LAYOUTS: [Layout; Bytecode::ALL.len()] = all_layouts();

impl Bytecode {
    /// The bytecode of a byte value (V8 `Bytecodes::FromByte`), if valid.
    #[must_use]
    pub fn from_byte(b: u8) -> Option<Bytecode> {
        Bytecode::ALL.get(usize::from(b)).copied()
    }

    /// The byte layout.
    #[must_use]
    pub const fn layout(self) -> Layout {
        LAYOUTS[self as usize]
    }

    /// The size in bytes (V8 `Bytecodes::Size`).
    #[must_use]
    pub const fn size(self) -> usize {
        LAYOUTS[self as usize].size as usize
    }

    /// The byte offset of operand `i`.
    #[must_use]
    pub const fn operand_offset(self, i: usize) -> usize {
        LAYOUTS[self as usize].offsets[i] as usize
    }

    /// The index of the operand called `name`.
    ///
    /// # Panics
    ///
    /// If the bytecode has no such operand.
    #[must_use]
    pub fn operand_index(self, name: &str) -> usize {
        self.operands()
            .iter()
            .position(|&(n, _)| n == name)
            .unwrap_or_else(|| panic!("{} has no operand {name}", self.name()))
    }
}

/// Reads operand `i` of the bytecode at `pc` (sign by type; a bit table reads as 0).
#[must_use]
pub fn operand(code: &[u8], pc: usize, bc: Bytecode, i: usize) -> i64 {
    let ty = bc.operands()[i].1;
    read_value(code, pc + bc.operand_offset(i), ty)
}

/// Reads a value of type `ty` at the absolute byte offset `at`.
#[must_use]
pub fn read_value(code: &[u8], at: usize, ty: OperandType) -> i64 {
    match ty {
        OperandType::StackCheckFlag | OperandType::StandardCharacterSet => i64::from(code[at]),
        OperandType::Int16 | OperandType::Offset => {
            i64::from(i16::from_le_bytes([code[at], code[at + 1]]))
        }
        OperandType::Char | OperandType::Register => {
            i64::from(u16::from_le_bytes([code[at], code[at + 1]]))
        }
        OperandType::Int32 | OperandType::BoundsCheckOffset => i64::from(i32::from_le_bytes([
            code[at],
            code[at + 1],
            code[at + 2],
            code[at + 3],
        ])),
        OperandType::Uint32 | OperandType::JumpTarget => i64::from(u32::from_le_bytes([
            code[at],
            code[at + 1],
            code[at + 2],
            code[at + 3],
        ])),
        OperandType::BitTable => 0,
    }
}

/// The bit table operand `i` of the bytecode at `pc`.
#[must_use]
pub fn bit_table(code: &[u8], pc: usize, bc: Bytecode, i: usize) -> &[u8] {
    debug_assert_eq!(bc.operands()[i].1, OperandType::BitTable);
    let at = pc + bc.operand_offset(i);
    &code[at..at + BIT_TABLE_BYTES]
}

/// V8 `CheckBitInTable` of the interpreter: the bit of `c` modulo 128.
#[must_use]
pub fn check_bit_in_table(c: u32, table: &[u8]) -> bool {
    let b = table[((c & TABLE_MASK) >> 3) as usize];
    b & (1 << (c & 7)) != 0
}

/// The bytecode of a regexp for one subject form (V8's `TrustedByteArray` of bytecode and
/// the register count of `RegExpData`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code<'a> {
    /// In the arena of the compile; a test can bring its own.
    pub(crate) bytes: Cow<'a, [u8]>,
    pub(crate) register_count: u32,
    pub(crate) capture_count: u32,
    pub(crate) one_byte: bool,
}

impl Code<'_> {
    /// The code with its own copy of the bytes.
    #[cfg(test)]
    pub(crate) fn into_owned(self) -> Code<'static> {
        Code {
            bytes: self.bytes.into_owned().into(),
            ..self
        }
    }

    /// The bytecode bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The registers the matcher needs (V8 `max_register_count`); the first
    /// `2 * (capture_count + 1)` hold the captures.
    #[must_use]
    pub const fn register_count(&self) -> u32 {
        self.register_count
    }

    /// The capturing groups (capture 0 not counted).
    #[must_use]
    pub const fn capture_count(&self) -> u32 {
        self.capture_count
    }

    /// The code is for Latin-1 subjects.
    #[must_use]
    pub const fn one_byte(&self) -> bool {
        self.one_byte
    }

    /// The bytecodes in order, with their offsets.
    ///
    /// # Panics
    ///
    /// If the bytes are not a valid bytecode stream.
    #[must_use]
    pub fn bytecodes(&self) -> Vec<(usize, Bytecode)> {
        let mut out = Vec::new();
        let mut pc = 0;
        while pc < self.bytes.len() {
            let bc = Bytecode::from_byte(self.bytes[pc]).expect("a valid bytecode");
            out.push((pc, bc));
            pc += bc.size();
        }
        out
    }

    /// V8 `RegExpBytecodeDisassemble`: one line per bytecode.
    #[must_use]
    pub fn disassemble(&self) -> String {
        disassemble(&self.bytes)
    }
}

/// V8 `RegExpBytecodeDisassemble` (offset, name, then each operand as `name: value`).
///
/// # Panics
///
/// If the bytes are not a valid bytecode stream.
#[must_use]
pub fn disassemble(code: &[u8]) -> String {
    let mut out = String::new();
    let mut pc = 0;
    while pc < code.len() {
        let bc = Bytecode::from_byte(code[pc]).expect("a valid bytecode");
        let _ = write!(out, "{pc:4x}  {}", bc.name());
        for (i, &(name, ty)) in bc.operands().iter().enumerate() {
            let _ = write!(out, ", {name}: ");
            match ty {
                OperandType::BitTable => {
                    for b in bit_table(code, pc, bc, i) {
                        let _ = write!(out, "{b:02x}");
                    }
                }
                OperandType::StandardCharacterSet => {
                    let v = operand(code, pc, bc, i) as u8;
                    match StandardCharacterSet::from_byte(v) {
                        Some(set) => {
                            let _ = write!(out, "{set:?}");
                        }
                        None => {
                            let _ = write!(out, "{v:#04x}");
                        }
                    }
                }
                OperandType::StackCheckFlag => {
                    let v = operand(code, pc, bc, i);
                    out.push_str(if v == 0 { "NoCheck" } else { "Check" });
                }
                OperandType::Char => {
                    let _ = write!(out, "U+{:04X}", operand(code, pc, bc, i));
                }
                _ => {
                    let _ = write!(out, "{:#x}", operand(code, pc, bc, i));
                }
            }
        }
        out.push('\n');
        pc += bc.size();
    }
    out
}
