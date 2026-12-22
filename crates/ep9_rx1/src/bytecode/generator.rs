// Copyright 2008-2009 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-bytecode-generator.h,
// src/regexp/regexp-bytecode-generator.cc and src/regexp/regexp-bytecode-generator-inl.h
// (BytecodeWriter, BytecodeGenerator) at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The bytecode writer (V8 `BytecodeWriter`) and the bytecode backend of the code generator
//! (V8 `BytecodeGenerator`, a `RegExpMacroAssembler`).
//!
//! ```text
//! MacroAssembler call  ->  one bytecode (some calls pick a form: CheckCharacter with a value
//!                          above U+FFFF is Check4Chars; a load of 2 or 4 characters is
//!                          Load2CurrentChars or Load4CurrentChars)
//! AdvanceCurrentPosition + GoTo  ->  AdvanceCpAndGoto (fused at the GoTo)
//! a jump to a label that is not bound: the operand position joins the label's list;
//!   bind writes the place into each
//! finish: bind the backtrack label, Backtrack, then the peephole pass
//! ```
//!
//! Each jump operand is in the writer's jump-edge list `(operand position, target)`, which
//! the peephole pass sorts and reads on demand.

use super::{Bytecode, Code, OperandType, StackCheck, StandardCharacterSet, TABLE_SIZE};
use crate::charset::CharacterRange;
use crate::macro_assembler::{Label, MacroAssembler, Target};

/// V8 `BytecodeWriter`: the bytes and the jump edges.
#[derive(Clone, Debug, Default)]
pub(crate) struct BytecodeWriter {
    pub(crate) buffer: Vec<u8>,
    /// Jump operand `(source_offset, target_offset)` pairs (sorted by source offset before
    /// the peephole pass queries ranges).
    pub(crate) jump_edges: Vec<(usize, usize)>,
    /// True if any `AdvanceCpAndGoto` bytecode was emitted (every standard peephole sequence
    /// contains one, so `false` lets the peephole pass skip scanning in O(1)).
    pub(crate) has_advance_cp_and_goto: bool,
    /// Greatest recorded jump operand offset, for O(1) `reset_pc` validation in debug builds.
    #[cfg(debug_assertions)]
    max_jump_source: Option<usize>,
    /// True after recording an edge until [`Self::sort_jump_edges`] verifies sortedness.
    #[cfg(debug_assertions)]
    jump_edges_unsorted: bool,
}

impl BytecodeWriter {
    /// Creates an empty writer with pre-allocated byte and jump-edge capacities.
    pub(crate) fn with_capacity(bytes: usize, edges: usize) -> BytecodeWriter {
        BytecodeWriter {
            buffer: Vec::with_capacity(bytes),
            jump_edges: Vec::with_capacity(edges),
            has_advance_cp_and_goto: false,
            #[cfg(debug_assertions)]
            max_jump_source: None,
            #[cfg(debug_assertions)]
            jump_edges_unsorted: false,
        }
    }

    /// The place of the next bytecode (V8 `pc_`).
    pub(crate) fn pc(&self) -> usize {
        self.buffer.len()
    }

    /// Starts a bytecode (V8 `EmitBytecode`): its bytes, zero but the code byte. Returns its
    /// place.
    #[inline(always)]
    pub(crate) fn begin(&mut self, bc: Bytecode) -> usize {
        let pc = self.pc();
        self.buffer.resize(pc + bc.size(), 0);
        self.buffer[pc] = bc as u8;
        if bc == Bytecode::AdvanceCpAndGoto {
            self.has_advance_cp_and_goto = true;
        }
        pc
    }

    /// Writes `value` as type `ty` at the absolute byte offset `at`.
    #[inline(always)]
    pub(crate) fn put(&mut self, at: usize, ty: OperandType, value: i64) {
        match ty.size() {
            1 => {
                debug_assert!((0..=0xff).contains(&value), "{ty:?} {value}");
                self.buffer[at] = value as u8;
            }
            2 => {
                debug_assert!((-0x8000..=0xffff).contains(&value), "{ty:?} {value}");
                self.buffer[at..at + 2].copy_from_slice(&(value as u16).to_le_bytes());
            }
            4 => {
                debug_assert!(
                    (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&value),
                    "{ty:?} {value}"
                );
                self.buffer[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
            }
            _ => unreachable!("a table is written by put_table"),
        }
    }

    /// Writes a 16-byte bit table at `at`.
    pub(crate) fn put_table(&mut self, at: usize, bits: &[u8]) {
        self.buffer[at..at + bits.len()].copy_from_slice(bits);
    }

    /// Records a `(source_offset, target_offset)` jump edge.
    pub(crate) fn record_jump_edge(&mut self, source: usize, target: usize) {
        self.jump_edges.push((source, target));
        #[cfg(debug_assertions)]
        {
            self.max_jump_source = Some(self.max_jump_source.map_or(source, |m| m.max(source)));
            self.jump_edges_unsorted = true;
        }
    }

    /// Writes a jump operand with a known target at `at` and records the edge (V8
    /// `EmitOperand<kJumpTarget>(int)`).
    pub(crate) fn put_jump(&mut self, at: usize, target: usize) {
        self.put(at, OperandType::JumpTarget, target as i64);
        self.record_jump_edge(at, target);
    }

    /// Sorts `jump_edges` by source byte offset for range queries in the peephole pass.
    pub(crate) fn sort_jump_edges(&mut self) {
        self.jump_edges.sort_unstable_by_key(|&(source, _)| source);
        #[cfg(debug_assertions)]
        {
            debug_assert!(
                self.jump_edges.windows(2).all(|w| w[0].0 < w[1].0),
                "duplicate jump edge offset"
            );
            self.jump_edges_unsorted = false;
        }
    }

    /// The sorted jump edges whose source byte offset falls in `range`.
    pub(crate) fn edges_in(&self, range: std::ops::Range<usize>) -> &[(usize, usize)] {
        #[cfg(debug_assertions)]
        debug_assert!(!self.jump_edges_unsorted);
        let lo = self.jump_edges.partition_point(|&(s, _)| s < range.start);
        let hi = self.jump_edges[lo..].partition_point(|&(s, _)| s < range.end) + lo;
        &self.jump_edges[lo..hi]
    }

    /// V8 `EmitRawBytecodeStream(src_writer, ..)`: copies whole bytecodes and the jump edges
    /// that start in them (the targets stay old offsets; the caller fixes them).
    pub(crate) fn emit_raw(&mut self, src: &BytecodeWriter, src_offset: usize, length: usize) {
        let start = self.pc();
        debug_assert!(length.is_multiple_of(super::BYTECODE_ALIGNMENT));
        self.buffer
            .extend_from_slice(&src.buffer[src_offset..src_offset + length]);
        for &(source, target) in src.edges_in(src_offset..src_offset + length) {
            self.record_jump_edge(start + (source - src_offset), target);
        }
    }

    /// V8 `ResetPc`: drops the bytecodes from `new_pc` on.
    pub(crate) fn reset_pc(&mut self, new_pc: usize) {
        debug_assert!(new_pc <= self.pc());
        #[cfg(debug_assertions)]
        debug_assert!(self.max_jump_source.is_none_or(|max| max < new_pc));
        self.buffer.truncate(new_pc);
    }
}

/// Sentinel terminating an intrusive label fixup chain stored in `BytecodeWriter::buffer`.
const NO_LINK: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
enum LabelState {
    Unused,
    /// Byte offset of the head of an intrusive singly-linked fixup chain stored in the 4-byte
    /// `JumpTarget` operand slots of `writer.buffer` (terminated by [`NO_LINK`]).
    Linked(u32),
    /// The byte offset of the label.
    Bound(u32),
}

/// One operand of [`BytecodeGenerator::emit`].
enum Arg<'a> {
    Value(i64),
    Jump(Target),
    Table(&'a [u8; TABLE_SIZE]),
}

/// V8 `BytecodeGenerator`: the macro assembler that writes RX1 bytecode.
#[derive(Clone, Debug)]
pub struct BytecodeGenerator {
    writer: BytecodeWriter,
    labels: Vec<LabelState>,
    /// Where a jump to `None` goes: a `Backtrack` at the end (V8 `backtrack_`).
    backtrack: Label,
    one_byte: bool,
    /// The last `AdvanceCurrentPosition`: (its place, `by`, the place after it), so the
    /// next `GoTo` can fuse into `AdvanceCpAndGoto`.
    advance_current: Option<(usize, i32, usize)>,
}

impl BytecodeGenerator {
    /// A generator for Latin-1 (`one_byte`) or UTF-16 subjects.
    #[must_use]
    pub fn new(one_byte: bool) -> BytecodeGenerator {
        Self::with_node_hint(one_byte, 8)
    }

    /// A generator pre-sized for a graph of roughly `nodes` compiler nodes.
    pub(crate) fn with_node_hint(one_byte: bool, nodes: usize) -> BytecodeGenerator {
        let bytes_cap = nodes.saturating_mul(16).clamp(128, 16_384);
        let aux_cap = nodes.saturating_mul(2).clamp(32, 4_096);
        let mut g = BytecodeGenerator {
            writer: BytecodeWriter::with_capacity(bytes_cap, aux_cap),
            labels: Vec::with_capacity(2 * aux_cap),
            backtrack: Label(0),
            one_byte,
            advance_current: None,
        };
        g.backtrack = g.new_label();
        g
    }

    /// The bytes written so far (no peephole pass).
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.writer.buffer
    }

    /// V8 `GetCode`: binds the backtrack label, ends with `Backtrack`, then (with `peephole`)
    /// runs the peephole pass.
    #[must_use]
    pub fn finish(mut self, register_count: u32, capture_count: u32, peephole: bool) -> Code {
        let backtrack = self.backtrack;
        self.bind(backtrack);
        self.backtrack();
        debug_assert!(
            self.labels
                .iter()
                .all(|l| !matches!(l, LabelState::Linked(_))),
            "a label is used but never bound"
        );
        let mut bytes = if peephole {
            super::peephole::optimize(&mut self.writer).map_or(self.writer.buffer, |w| w.buffer)
        } else {
            self.writer.buffer
        };
        // Release excess capacity when the graph-size pre-allocation (or peephole shrinking)
        // leaves a materially oversized buffer that will be retained in Regex caches.
        if bytes.capacity() > bytes.len().saturating_mul(2).max(256) {
            bytes.shrink_to_fit();
        }
        Code {
            bytes,
            register_count,
            capture_count,
            one_byte: self.one_byte,
        }
    }

    /// V8 `BytecodeWriter::Emit<bytecode>(args...)` with the generator's label rule: a
    /// `None` target is the backtrack label. (Inline: each caller names its bytecode, so the
    /// operand places and types are constants there.)
    #[inline(always)]
    fn emit(&mut self, bc: Bytecode, args: &[Arg<'_>]) {
        let ops = bc.operands();
        debug_assert_eq!(ops.len(), args.len(), "{}", bc.name());
        let pc = self.writer.begin(bc);
        for (i, arg) in args.iter().enumerate() {
            let at = pc + bc.operand_offset(i);
            let ty = ops[i].1;
            match arg {
                Arg::Value(v) => {
                    debug_assert!(
                        !matches!(ty, OperandType::JumpTarget | OperandType::BitTable),
                        "{}",
                        bc.name()
                    );
                    self.writer.put(at, ty, *v);
                }
                Arg::Jump(target) => {
                    debug_assert_eq!(ty, OperandType::JumpTarget, "{}", bc.name());
                    let label = target.unwrap_or(self.backtrack);
                    self.emit_jump(at, label);
                }
                Arg::Table(table) => {
                    debug_assert_eq!(ty, OperandType::BitTable, "{}", bc.name());
                    // V8 EmitOperand<kBitTable>(Handle<ByteArray>): bit j of byte i/8 is
                    // set when table[i + j] is not 0.
                    let mut bits = [0u8; super::BIT_TABLE_BYTES];
                    for (i, &entry) in table.iter().enumerate() {
                        if entry != 0 {
                            bits[i / 8] |= 1 << (i % 8);
                        }
                    }
                    self.writer.put_table(at, &bits);
                }
            }
        }
    }

    /// V8 `EmitOperand<kJumpTarget>(Label*)`.
    fn emit_jump(&mut self, at: usize, label: Label) {
        match &mut self.labels[label.0 as usize] {
            LabelState::Bound(pos) => {
                let pos = *pos as usize;
                self.writer.put_jump(at, pos);
            }
            LabelState::Linked(head) => {
                let prev = *head;
                let at_u32 = u32::try_from(at).expect("bytecode smaller than 4 GiB");
                debug_assert_ne!(at_u32, NO_LINK);
                *head = at_u32;
                self.writer
                    .put(at, OperandType::JumpTarget, i64::from(prev));
            }
            state @ LabelState::Unused => {
                let at_u32 = u32::try_from(at).expect("bytecode smaller than 4 GiB");
                debug_assert_ne!(at_u32, NO_LINK);
                *state = LabelState::Linked(at_u32);
                self.writer
                    .put(at, OperandType::JumpTarget, i64::from(NO_LINK));
            }
        }
    }

    fn reg(register: u32) -> Arg<'static> {
        debug_assert!(register <= crate::compiler::MAX_REGISTER);
        Arg::Value(i64::from(register))
    }

    fn val(v: impl Into<i64>) -> Arg<'static> {
        Arg::Value(v.into())
    }
}

#[allow(clippy::too_many_arguments)]
impl MacroAssembler for BytecodeGenerator {
    fn one_byte(&self) -> bool {
        self.one_byte
    }

    fn new_label(&mut self) -> Label {
        let id = u32::try_from(self.labels.len()).expect("fewer than 2^32 labels");
        self.labels.push(LabelState::Unused);
        Label(id)
    }

    fn is_bound(&self, label: Label) -> bool {
        matches!(self.labels[label.0 as usize], LabelState::Bound(_))
    }

    fn is_linked(&self, label: Label) -> bool {
        matches!(self.labels[label.0 as usize], LabelState::Linked(_))
    }

    fn bind(&mut self, label: Label) {
        self.advance_current = None;
        let pc = self.writer.pc();
        let bound = LabelState::Bound(u32::try_from(pc).expect("bytecode smaller than 4 GiB"));
        let old = std::mem::replace(&mut self.labels[label.0 as usize], bound);
        match old {
            LabelState::Bound(_) => panic!("a label is bound twice"),
            LabelState::Unused => {}
            LabelState::Linked(mut fixup) => {
                while fixup != NO_LINK {
                    let at = fixup as usize;
                    let prev = u32::from_le_bytes([
                        self.writer.buffer[at],
                        self.writer.buffer[at + 1],
                        self.writer.buffer[at + 2],
                        self.writer.buffer[at + 3],
                    ]);
                    self.writer.put_jump(at, pc);
                    fixup = prev;
                }
            }
        }
    }

    fn advance_current_position(&mut self, by: i32) {
        let start = self.writer.pc();
        self.emit(Bytecode::AdvanceCurrentPosition, &[Self::val(by)]);
        self.advance_current = Some((start, by, self.writer.pc()));
    }

    fn advance_register(&mut self, register: u32, by: i32) {
        self.emit(
            Bytecode::AdvanceRegister,
            &[Self::reg(register), Self::val(by)],
        );
    }

    fn backtrack(&mut self) {
        // V8: RE_FAILURE (0); RX1 has no fallback engine.
        self.emit(Bytecode::Backtrack, &[Self::val(0)]);
    }

    fn check_character(&mut self, c: u32, on_equal: Target) {
        if c > 0xffff {
            self.emit(Bytecode::Check4Chars, &[Self::val(c), Arg::Jump(on_equal)]);
        } else {
            self.emit(
                Bytecode::CheckCharacter,
                &[Self::val(c), Arg::Jump(on_equal)],
            );
        }
    }

    fn check_character_after_and(&mut self, c: u32, mask: u32, on_equal: Target) {
        if c > 0xffff {
            self.emit(
                Bytecode::AndCheck4Chars,
                &[Self::val(c), Self::val(mask), Arg::Jump(on_equal)],
            );
        } else {
            self.emit(
                Bytecode::CheckCharacterAfterAnd,
                &[Self::val(c), Self::val(mask), Arg::Jump(on_equal)],
            );
        }
    }

    fn check_character_gt(&mut self, limit: u16, on_greater: Target) {
        self.emit(
            Bytecode::CheckCharacterGT,
            &[Self::val(limit), Arg::Jump(on_greater)],
        );
    }

    fn check_character_lt(&mut self, limit: u16, on_less: Target) {
        self.emit(
            Bytecode::CheckCharacterLT,
            &[Self::val(limit), Arg::Jump(on_less)],
        );
    }

    fn check_fixed_length_loop(&mut self, on_tos_equals_current_position: Target) {
        self.emit(
            Bytecode::CheckFixedLengthLoop,
            &[Arg::Jump(on_tos_equals_current_position)],
        );
    }

    fn check_at_start(&mut self, cp_offset: i32, on_at_start: Target) {
        self.emit(
            Bytecode::CheckAtStart,
            &[Self::val(cp_offset), Arg::Jump(on_at_start)],
        );
    }

    fn check_not_at_start(&mut self, cp_offset: i32, on_not_at_start: Target) {
        self.emit(
            Bytecode::CheckNotAtStart,
            &[Self::val(cp_offset), Arg::Jump(on_not_at_start)],
        );
    }

    fn check_not_back_reference(
        &mut self,
        start_register: u32,
        read_backward: bool,
        on_no_match: Target,
    ) {
        let bc = if read_backward {
            Bytecode::CheckNotBackRefBackward
        } else {
            Bytecode::CheckNotBackRef
        };
        self.emit(bc, &[Self::reg(start_register), Arg::Jump(on_no_match)]);
    }

    fn check_not_back_reference_ignore_case(
        &mut self,
        start_register: u32,
        read_backward: bool,
        unicode: bool,
        on_no_match: Target,
    ) {
        let bc = match (read_backward, unicode) {
            (true, true) => Bytecode::CheckNotBackRefNoCaseUnicodeBackward,
            (true, false) => Bytecode::CheckNotBackRefNoCaseBackward,
            (false, true) => Bytecode::CheckNotBackRefNoCaseUnicode,
            (false, false) => Bytecode::CheckNotBackRefNoCase,
        };
        self.emit(bc, &[Self::reg(start_register), Arg::Jump(on_no_match)]);
    }

    fn check_not_character(&mut self, c: u32, on_not_equal: Target) {
        if c > 0xffff {
            self.emit(
                Bytecode::CheckNot4Chars,
                &[Self::val(c), Arg::Jump(on_not_equal)],
            );
        } else {
            self.emit(
                Bytecode::CheckNotCharacter,
                &[Self::val(c), Arg::Jump(on_not_equal)],
            );
        }
    }

    fn check_not_character_after_and(&mut self, c: u32, mask: u32, on_not_equal: Target) {
        if c > 0xffff {
            self.emit(
                Bytecode::AndCheckNot4Chars,
                &[Self::val(c), Self::val(mask), Arg::Jump(on_not_equal)],
            );
        } else {
            self.emit(
                Bytecode::CheckNotCharacterAfterAnd,
                &[Self::val(c), Self::val(mask), Arg::Jump(on_not_equal)],
            );
        }
    }

    fn check_not_character_after_minus_and(
        &mut self,
        c: u16,
        minus: u16,
        mask: u16,
        on_not_equal: Target,
    ) {
        self.emit(
            Bytecode::CheckNotCharacterAfterMinusAnd,
            &[
                Self::val(c),
                Self::val(minus),
                Self::val(mask),
                Arg::Jump(on_not_equal),
            ],
        );
    }

    fn check_character_in_range(&mut self, from: u16, to: u16, on_in_range: Target) {
        self.emit(
            Bytecode::CheckCharacterInRange,
            &[Self::val(from), Self::val(to), Arg::Jump(on_in_range)],
        );
    }

    fn check_character_not_in_range(&mut self, from: u16, to: u16, on_not_in_range: Target) {
        self.emit(
            Bytecode::CheckCharacterNotInRange,
            &[Self::val(from), Self::val(to), Arg::Jump(on_not_in_range)],
        );
    }

    // V8: not in the interpreter (no constant pool for the range array; bytecode for a large
    // class is compact enough).
    fn check_character_in_range_array(
        &mut self,
        _ranges: &[CharacterRange],
        _on_in_range: Target,
    ) -> bool {
        false
    }

    fn check_character_not_in_range_array(
        &mut self,
        _ranges: &[CharacterRange],
        _on_not_in_range: Target,
    ) -> bool {
        false
    }

    fn check_bit_in_table(&mut self, table: &[u8; TABLE_SIZE], on_bit_set: Target) {
        self.emit(
            Bytecode::CheckBitInTable,
            &[Arg::Jump(on_bit_set), Arg::Table(table)],
        );
    }

    fn skip_until_bit_in_table(
        &mut self,
        cp_offset: i32,
        table: &[u8; TABLE_SIZE],
        advance_by: i32,
        bounds_check_offset: i32,
        on_match: Target,
        on_no_match: Target,
    ) {
        self.emit(
            Bytecode::SkipUntilBitInTable,
            &[
                Self::val(cp_offset),
                Self::val(advance_by),
                Arg::Table(table),
                Self::val(bounds_check_offset),
                Arg::Jump(on_match),
                Arg::Jump(on_no_match),
            ],
        );
    }

    fn skip_until_char_and(
        &mut self,
        cp_offset: i32,
        advance_by: i32,
        character: u32,
        mask: u32,
        bounds_check_offset: i32,
        on_match: Target,
        on_no_match: Target,
    ) {
        self.emit(
            Bytecode::SkipUntilCharAnd,
            &[
                Self::val(cp_offset),
                Self::val(advance_by),
                Self::val(character),
                Self::val(mask),
                Self::val(bounds_check_offset),
                Arg::Jump(on_match),
                Arg::Jump(on_no_match),
            ],
        );
    }

    fn check_position(&mut self, cp_offset: i32, on_outside_input: Target) {
        self.emit(
            Bytecode::CheckPosition,
            &[Self::val(cp_offset), Arg::Jump(on_outside_input)],
        );
    }

    fn check_special_class_ranges(&mut self, set: StandardCharacterSet, on_no_match: Target) {
        debug_assert!(self.can_optimize_special_class_ranges(set));
        self.emit(
            Bytecode::CheckSpecialClassRanges,
            &[Self::val(set as u8), Arg::Jump(on_no_match)],
        );
    }

    fn fail(&mut self) {
        self.emit(Bytecode::Fail, &[]);
    }

    fn go_to(&mut self, label: Target) {
        match self.advance_current {
            Some((start, by, end)) if end == self.writer.pc() => {
                // Fuse the AdvanceCurrentPosition just before into AdvanceCpAndGoto.
                self.writer.reset_pc(start);
                self.emit(
                    Bytecode::AdvanceCpAndGoto,
                    &[Self::val(by), Arg::Jump(label)],
                );
                self.advance_current = None;
            }
            _ => self.emit(Bytecode::GoTo, &[Arg::Jump(label)]),
        }
    }

    fn if_register_ge(&mut self, register: u32, comparand: i32, if_ge: Target) {
        self.emit(
            Bytecode::IfRegisterGE,
            &[Self::reg(register), Self::val(comparand), Arg::Jump(if_ge)],
        );
    }

    fn if_register_lt(&mut self, register: u32, comparand: i32, if_lt: Target) {
        self.emit(
            Bytecode::IfRegisterLT,
            &[Self::reg(register), Self::val(comparand), Arg::Jump(if_lt)],
        );
    }

    fn if_register_eq_pos(&mut self, register: u32, if_eq: Target) {
        self.emit(
            Bytecode::IfRegisterEqPos,
            &[Self::reg(register), Arg::Jump(if_eq)],
        );
    }

    fn load_current_character_impl(
        &mut self,
        cp_offset: i32,
        on_end_of_input: Target,
        check_bounds: bool,
        characters: u32,
        bounds_check_offset: i32,
    ) {
        assert!(
            (super::MIN_CP_OFFSET..=super::MAX_CP_OFFSET).contains(&cp_offset),
            "cp_offset {cp_offset}"
        );
        if check_bounds {
            debug_assert!(cp_offset <= bounds_check_offset);
            let bc = match characters {
                4 => Bytecode::Load4CurrentChars,
                2 => Bytecode::Load2CurrentChars,
                _ => {
                    debug_assert_eq!(characters, 1);
                    Bytecode::LoadCurrentCharacter
                }
            };
            self.emit(
                bc,
                &[
                    Self::val(cp_offset),
                    Self::val(bounds_check_offset),
                    Arg::Jump(on_end_of_input),
                ],
            );
        } else {
            let bc = match characters {
                4 => Bytecode::Load4CurrentCharsUnchecked,
                2 => Bytecode::Load2CurrentCharsUnchecked,
                _ => {
                    debug_assert_eq!(characters, 1);
                    Bytecode::LoadCurrentCharacterUnchecked
                }
            };
            self.emit(bc, &[Self::val(cp_offset)]);
        }
    }

    fn pop_current_position(&mut self) {
        self.emit(Bytecode::PopCurrentPosition, &[]);
    }

    fn pop_register(&mut self, register: u32) {
        self.emit(Bytecode::PopRegister, &[Self::reg(register)]);
    }

    fn push_backtrack(&mut self, label: Label) {
        self.emit(Bytecode::PushBacktrack, &[Arg::Jump(Some(label))]);
    }

    fn push_current_position(&mut self) {
        self.emit(Bytecode::PushCurrentPosition, &[]);
    }

    fn push_register(&mut self, register: u32, check: StackCheck) {
        let flag = match check {
            StackCheck::No => 0,
            StackCheck::Check => 1,
        };
        self.emit(
            Bytecode::PushRegister,
            &[Self::reg(register), Self::val(flag)],
        );
    }

    fn read_current_position_from_register(&mut self, register: u32) {
        self.emit(
            Bytecode::ReadCurrentPositionFromRegister,
            &[Self::reg(register)],
        );
    }

    fn read_stack_pointer_from_register(&mut self, register: u32) {
        self.emit(
            Bytecode::ReadStackPointerFromRegister,
            &[Self::reg(register)],
        );
    }

    fn set_current_position_from_end(&mut self, by: i32) {
        self.emit(Bytecode::SetCurrentPositionFromEnd, &[Self::val(by)]);
    }

    fn set_register(&mut self, register: u32, to: i32) {
        self.emit(Bytecode::SetRegister, &[Self::reg(register), Self::val(to)]);
    }

    fn succeed(&mut self) -> bool {
        self.emit(Bytecode::Succeed, &[]);
        // A global match is not restarted in the bytecode.
        false
    }

    fn write_current_position_to_register(&mut self, register: u32, cp_offset: i32) {
        self.emit(
            Bytecode::WriteCurrentPositionToRegister,
            &[Self::reg(register), Self::val(cp_offset)],
        );
    }

    fn clear_registers(&mut self, from: u32, to: u32) {
        debug_assert!(from <= to);
        self.emit(Bytecode::ClearRegisters, &[Self::reg(from), Self::reg(to)]);
    }

    fn write_stack_pointer_to_register(&mut self, register: u32) {
        self.emit(
            Bytecode::WriteStackPointerToRegister,
            &[Self::reg(register)],
        );
    }
}
