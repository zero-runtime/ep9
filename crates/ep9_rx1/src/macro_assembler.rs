// Copyright 2012 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-macro-assembler.h (class RegExpMacroAssembler:
// the calls the code generator makes) and src/regexp/regexp-macro-assembler.cc
// (LoadCurrentCharacter, CalculateBoundsCheckOffset, CheckNotInSurrogatePair,
// UnanchoredAdvance, CanOptimizeSpecialClassRanges) at
// 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The interface between the code generator and a backend (V8 `RegExpMacroAssembler`).
//!
//! ```text
//! compiler/codegen (Trace, *::Emit)  --calls-->  MacroAssembler
//!                                                  BytecodeGenerator (port step 4, bytecode)
//!                                                  later: RX2, native code on ep9_masm
//! ```
//!
//! A [`Label`] is a place in the code. A `Target` of `None` means "backtrack": pop the top of
//! the backtrack stack and go there (V8 passes a null `Label*`).
//!
//! Only the calls V8's code generator makes with the flags RX1 keeps are here: no global
//! restart (V8's bytecode generator does not restart a global match), no backtrack limit,
//! no `TableSwitchOnBits` (V8's bytecode generator has none either), and no SIMD scans.

use crate::bytecode::{StackCheck, StandardCharacterSet, TABLE_SIZE};
use crate::charset::CharacterRange;

/// A place in the generated code (V8 `Label`). The assembler that made it keeps its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Label(pub(crate) u32);

/// A jump target: a label, or `None` for "backtrack".
pub type Target = Option<Label>;

/// V8 `kLeadSurrogateStart`.
pub const LEAD_SURROGATE_START: u16 = 0xd800;
/// V8 `kLeadSurrogateEnd`.
pub const LEAD_SURROGATE_END: u16 = 0xdbff;
/// V8 `kTrailSurrogateStart`.
pub const TRAIL_SURROGATE_START: u16 = 0xdc00;
/// V8 `kTrailSurrogateEnd`.
pub const TRAIL_SURROGATE_END: u16 = 0xdfff;

/// V8 `Stack::kStackLimitSlackSlotCount`: a push checks the stack limit at least this often.
pub const STACK_LIMIT_SLACK_SLOT_COUNT: u32 = 32;

/// V8 `RegExpMacroAssembler`.
#[allow(clippy::too_many_arguments)]
pub trait MacroAssembler {
    /// The code is for Latin-1 subjects (V8 `mode() == LATIN1`).
    fn one_byte(&self) -> bool;
    /// A new unbound label.
    fn new_label(&mut self) -> Label;
    /// The label is bound to a place.
    fn is_bound(&self, label: Label) -> bool;
    /// A jump to the label was emitted before it was bound.
    fn is_linked(&self, label: Label) -> bool;
    /// Binds the label to the current place.
    fn bind(&mut self, label: Label);
    /// V8 `BindJumpTarget` (a label that a backtrack may reach).
    fn bind_jump_target(&mut self, label: Label) {
        self.bind(label);
    }
    /// Moves the current position by `by` (signed).
    fn advance_current_position(&mut self, by: i32);
    /// `register += by`.
    fn advance_register(&mut self, register: u32, by: i32);
    /// Pops a place from the backtrack stack and goes there.
    fn backtrack(&mut self);
    /// Goes to `on_equal` if the current character is `c` (`c` may hold 2 or 4 characters
    /// after a multi-character load).
    fn check_character(&mut self, c: u32, on_equal: Target);
    /// Goes to `on_equal` if `current & mask == c`.
    fn check_character_after_and(&mut self, c: u32, mask: u32, on_equal: Target);
    /// Goes to `on_greater` if the current character is above `limit`.
    fn check_character_gt(&mut self, limit: u16, on_greater: Target);
    /// Goes to `on_less` if the current character is below `limit`.
    fn check_character_lt(&mut self, limit: u16, on_less: Target);
    /// The fixed-length loop is back at its start (the top of the backtrack stack): pop it
    /// and go to the target.
    fn check_fixed_length_loop(&mut self, on_tos_equals_current_position: Target);
    /// Goes to the target if `position + cp_offset` is the start of the subject.
    fn check_at_start(&mut self, cp_offset: i32, on_at_start: Target);
    /// Goes to the target if `position + cp_offset` is not the start of the subject.
    fn check_not_at_start(&mut self, cp_offset: i32, on_not_at_start: Target);
    /// Matches the capture at `start_register` here (moves past it), else goes to the target.
    fn check_not_back_reference(
        &mut self,
        start_register: u32,
        read_backward: bool,
        on_no_match: Target,
    );
    /// As [`MacroAssembler::check_not_back_reference`], case independent.
    fn check_not_back_reference_ignore_case(
        &mut self,
        start_register: u32,
        read_backward: bool,
        unicode: bool,
        on_no_match: Target,
    );
    /// Goes to the target if the current character is not `c`.
    fn check_not_character(&mut self, c: u32, on_not_equal: Target);
    /// Goes to the target if `current & mask != c`.
    fn check_not_character_after_and(&mut self, c: u32, mask: u32, on_not_equal: Target);
    /// Goes to the target if `(current - minus) & mask != c`.
    fn check_not_character_after_minus_and(
        &mut self,
        c: u16,
        minus: u16,
        mask: u16,
        on_not_equal: Target,
    );
    /// Goes to the target if `from <= current <= to`.
    fn check_character_in_range(&mut self, from: u16, to: u16, on_in_range: Target);
    /// Goes to the target if the current character is outside `from..=to`.
    fn check_character_not_in_range(&mut self, from: u16, to: u16, on_not_in_range: Target);
    /// A range-array check; `false` when the backend has none (the caller makes branches).
    fn check_character_in_range_array(
        &mut self,
        ranges: &[CharacterRange],
        on_in_range: Target,
    ) -> bool;
    /// The negated range-array check; `false` when the backend has none.
    fn check_character_not_in_range_array(
        &mut self,
        ranges: &[CharacterRange],
        on_not_in_range: Target,
    ) -> bool;
    /// Goes to the target if `table[current % 128] != 0`.
    fn check_bit_in_table(&mut self, table: &[u8; TABLE_SIZE], on_bit_set: Target);
    /// The scan loop: while `position + bounds_check_offset` is in the subject, load the
    /// character at `cp_offset`; on a set bit go to `on_match`, else advance by
    /// `advance_by`. Out of input: go to `on_no_match`.
    fn skip_until_bit_in_table(
        &mut self,
        cp_offset: i32,
        table: &[u8; TABLE_SIZE],
        advance_by: i32,
        bounds_check_offset: i32,
        on_match: Target,
        on_no_match: Target,
    );
    /// The scan loop of `current & mask == character`.
    fn skip_until_char_and(
        &mut self,
        cp_offset: i32,
        advance_by: i32,
        character: u32,
        mask: u32,
        bounds_check_offset: i32,
        on_match: Target,
        on_no_match: Target,
    );
    /// Goes to the target if `position + cp_offset` is outside the subject.
    fn check_position(&mut self, cp_offset: i32, on_outside_input: Target);
    /// V8 `CanOptimizeSpecialClassRanges`.
    fn can_optimize_special_class_ranges(&self, set: StandardCharacterSet) -> bool {
        match set {
            // The code for a general class is good enough.
            StandardCharacterSet::NotWhitespace => false,
            // Not done for two-byte subjects (V8 TODO).
            StandardCharacterSet::Whitespace => self.one_byte(),
            _ => true,
        }
    }
    /// Goes to the target if the current character is not in `set`.
    fn check_special_class_ranges(&mut self, set: StandardCharacterSet, on_no_match: Target);
    /// The match fails.
    fn fail(&mut self);
    /// Jumps.
    fn go_to(&mut self, label: Target);
    /// Goes to the target if `register >= comparand`.
    fn if_register_ge(&mut self, register: u32, comparand: i32, if_ge: Target);
    /// Goes to the target if `register < comparand`.
    fn if_register_lt(&mut self, register: u32, comparand: i32, if_lt: Target);
    /// Goes to the target if `register == position`.
    fn if_register_eq_pos(&mut self, register: u32, if_eq: Target);
    /// Loads `characters` characters at `cp_offset`; with `check_bounds`, goes to
    /// `on_end_of_input` when `position + bounds_check_offset` is outside the subject.
    fn load_current_character_impl(
        &mut self,
        cp_offset: i32,
        on_end_of_input: Target,
        check_bounds: bool,
        characters: u32,
        bounds_check_offset: i32,
    );
    /// Pops the position from the backtrack stack.
    fn pop_current_position(&mut self);
    /// Pops a register from the backtrack stack.
    fn pop_register(&mut self, register: u32);
    /// Pushes a place on the backtrack stack.
    fn push_backtrack(&mut self, label: Label);
    /// Pushes the position on the backtrack stack.
    fn push_current_position(&mut self);
    /// Pushes a register on the backtrack stack.
    fn push_register(&mut self, register: u32, check: StackCheck);
    /// `position = register`.
    fn read_current_position_from_register(&mut self, register: u32);
    /// `backtrack stack pointer = register`.
    fn read_stack_pointer_from_register(&mut self, register: u32);
    /// `position = end - by` (the start of an end-anchored search; V8 calls it before the
    /// code generator, see `regexp.cc`).
    fn set_current_position_from_end(&mut self, by: i32);
    /// `register = to`.
    fn set_register(&mut self, register: u32, to: i32);
    /// The match succeeds; true if a global match restarts (never here).
    fn succeed(&mut self) -> bool;
    /// `register = position + cp_offset`.
    fn write_current_position_to_register(&mut self, register: u32, cp_offset: i32);
    /// Sets the registers `from..=to` to -1 (no match).
    fn clear_registers(&mut self, from: u32, to: u32);
    /// `register = backtrack stack pointer`.
    fn write_stack_pointer_to_register(&mut self, register: u32);

    /// V8 `stack_limit_slack_slot_count`.
    fn stack_limit_slack_slot_count(&self) -> u32 {
        STACK_LIMIT_SLACK_SLOT_COUNT
    }
    /// V8 `CanReadUnaligned` (true on every ep9 target).
    fn can_read_unaligned(&self) -> bool {
        true
    }
    /// V8 `SkipUntilCharAndUseSimd`.
    fn skip_until_char_and_use_simd(&self, _advance_by: i32) -> bool {
        false
    }
    /// V8 `SkipUntilBitInTableUseSimd`.
    fn skip_until_bit_in_table_use_simd(&self, _advance_by: i32) -> bool {
        false
    }

    /// V8 `CalculateBoundsCheckOffset`.
    fn calculate_bounds_check_offset(&self, cp_offset: i32, characters: u32) -> i32 {
        if cp_offset >= 0 {
            cp_offset + characters as i32 - 1
        } else {
            cp_offset
        }
    }

    /// V8 `LoadCurrentCharacter`: `bounds_check_offset` `None` is V8's
    /// `kDefaultBoundsCheckOffset` (from `cp_offset` and `characters`).
    fn load_current_character(
        &mut self,
        cp_offset: i32,
        on_end_of_input: Target,
        check_bounds: bool,
        characters: u32,
        bounds_check_offset: Option<i32>,
    ) {
        let bounds_check_offset = bounds_check_offset
            .unwrap_or_else(|| self.calculate_bounds_check_offset(cp_offset, characters));
        self.load_current_character_impl(
            cp_offset,
            on_end_of_input,
            check_bounds,
            characters,
            bounds_check_offset,
        );
    }

    /// V8 `CheckNotInSurrogatePair`: fails if `cp_offset` is between a lead and a trail
    /// surrogate.
    fn check_not_in_surrogate_pair(&mut self, cp_offset: i32, on_failure: Target) {
        let ok = self.new_label();
        // The current character is not a trail surrogate ...
        self.load_current_character(cp_offset, Some(ok), true, 1, None);
        self.check_character_not_in_range(TRAIL_SURROGATE_START, TRAIL_SURROGATE_END, Some(ok));
        // ... or the one before is not a lead surrogate.
        self.load_current_character(cp_offset - 1, Some(ok), true, 1, None);
        self.check_character_in_range(LEAD_SURROGATE_START, LEAD_SURROGATE_END, on_failure);
        self.bind(ok);
    }

    /// V8 `UnanchoredAdvance`: one code point forward (one code unit unless Unicode mode on
    /// a two-byte subject).
    fn unanchored_advance(&mut self, unicode: bool, on_failure: Target) {
        if unicode && !self.one_byte() {
            let is_lead_surrogate = self.new_label();
            let advance_1_char = self.new_label();
            let advance_2_chars = self.new_label();
            let done = self.new_label();
            self.load_current_character(0, on_failure, true, 1, None);
            self.check_character_in_range(
                LEAD_SURROGATE_START,
                LEAD_SURROGATE_END,
                Some(is_lead_surrogate),
            );
            // A character that is not a lead surrogate.
            self.advance_current_position(1);
            self.go_to(Some(done));

            self.bind(is_lead_surrogate);
            self.load_current_character(1, Some(advance_1_char), true, 1, None);
            self.check_character_in_range(
                TRAIL_SURROGATE_START,
                TRAIL_SURROGATE_END,
                Some(advance_2_chars),
            );

            self.bind(advance_1_char);
            self.advance_current_position(1);
            self.go_to(Some(done));

            self.bind(advance_2_chars);
            self.advance_current_position(2);

            self.bind(done);
        } else {
            // One code unit, without a load.
            self.check_position(0, on_failure);
            self.advance_current_position(1);
        }
    }
}
