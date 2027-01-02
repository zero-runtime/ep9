// Copyright 2019 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-compiler.cc (ChoiceNode::Emit, EmitChoices,
// EmitOutOfLineContinuation, EmitFixedLengthLoop, EmitOptimizedUnanchoredSearch,
// FixedLengthLoopLengthForAlternative, SetUpPreLoad, GenerateGuard, LoopChoiceNode::Emit,
// Node::EmitQuickCheck, TryBuildFirstCharacterTable, BoyerMooreLookahead::EmitSkipInstructions)
// at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The code for a choice (V8 `ChoiceNode::Emit` and its helpers).
//!
//! ```text
//! choice of n alternatives:
//!   [search loop only: Boyer-Moore skip to a likely start]
//!   for each alternative i:            (inline)
//!     quick check of the first 1-4 characters (one masked compare)
//!       miss -> alternative i+1;  hit -> possible_success_i (out of line)
//!     the last alternative: the quick check, then its full code inline
//!   for each alternative with a hit:   (out of line)
//!     possible_success_i: the full code; on failure reload the characters for i+1
//! greedy loop with a body of fixed length (only text):
//!   push the position; body; body; ...; on failure the rest; on its failure step back one
//!   body length and try the rest again (no backtrack entry per iteration)
//! ```

use crate::bytecode::{MAX_CP_OFFSET, MIN_CP_OFFSET, TABLE_SIZE};
use crate::compiler::boyer_moore::{BoyerMooreLookahead, SkipPlan};
use crate::compiler::node::{
    Action, ChoiceKind, Guard, GuardedAlternative, NodeId, NodeKind, Relation,
};
use crate::compiler::quick_check::{QuickCheckDetails, char_mask, preload_characters};
use crate::compiler::{MAX_LOOKAHEAD_FOR_BOYER_MOORE, RECURSION_BUDGET};
use crate::macro_assembler::Label;

use super::{
    CP_OFFSET_SLACK, EmitResult, Emitter, FlushMode, Limit, MAX_RECURSION, SpecialLoop,
    SpecialLoopKind, TooBig, Trace, TriBool,
};

/// A `LoopChoiceNode` with mutually exclusive exact-count guards (`r < count` and `r >= count`).
#[derive(Clone, Copy, Debug)]
struct ExactCountLoop {
    register: u32,
    count: i32,
    loop_node: NodeId,
    continue_node: NodeId,
    read_backward: bool,
}

/// V8 `AlternativeGeneration`.
#[derive(Clone, Copy, Debug)]
struct AltGen {
    possible_success: Label,
    expects_preload: bool,
    after: Label,
    quick_check_details: QuickCheckDetails,
}

/// V8 `PreloadState`.
#[derive(Clone, Copy, Debug, Default)]
struct Preload {
    is_current: bool,
    has_checked_bounds: bool,
    characters: usize,
    /// `None`: V8 `kEatsAtLeastNotYetInitialized`.
    eats_at_least: Option<u32>,
}

impl<'a> Emitter<'a> {
    /// V8 `LoopChoiceNode::Emit` and `ChoiceNode::Emit`.
    pub(super) fn emit_choice_node(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        let NodeKind::Choice(c) = &self.program.node(id).kind else {
            unreachable!("a choice")
        };
        if !matches!(c.kind, ChoiceKind::Loop(_)) {
            return self.emit_choice(id, trace);
        }
        if let Some(special) = trace.special_loop
            && special.node == id
        {
            debug_assert_eq!(special.kind, SpecialLoopKind::GreedyUnbounded);
            // The back edge of a fixed-length loop.
            let text_length = self
                .fixed_length_loop_length_for_alternative(id, c.alternatives[0].node)
                .expect("a fixed-length loop");
            debug_assert_eq!(trace.cp_offset, text_length);
            self.masm.advance_current_position(text_length);
            self.masm.go_to(Some(special.loop_top));
            return Ok(());
        }
        debug_assert!(trace.special_loop.is_none());
        if !trace.is_trivial() {
            return self.flush(trace, id, FlushMode::Full);
        }
        self.emit_choice(id, trace)
    }

    /// V8 `ChoiceNode::Emit`.
    fn emit_choice(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        let NodeKind::Choice(c) = &self.program.node(id).kind else {
            unreachable!("a choice")
        };
        if c.alternatives.len() == 1 && c.alternatives[0].guard.is_none() {
            return self.emit(c.alternatives[0].node, trace);
        }
        if self.limit_versions(id, trace)? == Limit::Done {
            return Ok(());
        }
        // A loop flushed already; another choice flushes when its budget is spent.
        if trace.flush_budget == 0 && trace.has_any_actions() {
            return self.flush(trace, id, FlushMode::Full);
        }
        self.deeper(|e| e.emit_choice_body(id, trace))
    }

    fn emit_choice_body(&mut self, id: NodeId, trace: &Trace<'_>) -> EmitResult {
        if let Some(exact) = self.exact_count_loop(id) {
            if let Some((increment_node, body_len)) = self.exact_fixed_length_loop_body(id, exact) {
                return self.emit_exact_fixed_length_loop(
                    id,
                    trace,
                    exact,
                    increment_node,
                    body_len,
                );
            }
            return self.emit_exact_count_loop(id, trace, exact);
        }
        let program = self.program;
        let NodeKind::Choice(c) = &program.node(id).kind else {
            unreachable!("a choice")
        };
        let choice_count = c.alternatives.len();
        let mut preload = Preload::default();
        // V8 `SpecialLoopState` (used only by a fixed-length loop).
        let step_label = self.masm.new_label();
        let loop_top = self.masm.new_label();
        let mut backtrack_trace = Trace {
            backtrack: Some(step_label),
            ..Trace::default()
        };
        if c.not_at_start {
            backtrack_trace.at_start = TriBool::False;
        }
        let special_loop = SpecialLoop {
            node: id,
            loop_top,
            kind: SpecialLoopKind::GreedyUnbounded,
        };

        let text_length = self.fixed_length_loop_length_for_alternative(id, c.alternatives[0].node);
        let mut alt_gens = Vec::with_capacity_in(choice_count, self.arena);
        alt_gens.extend((0..choice_count).map(|_| AltGen {
            possible_success: self.masm.new_label(),
            expects_preload: false,
            after: self.masm.new_label(),
            quick_check_details: QuickCheckDetails::new(0),
        }));
        let trace = match text_length {
            Some(text_length) if choice_count > 1 => self.emit_fixed_length_loop(
                id,
                trace,
                &mut alt_gens,
                &mut preload,
                special_loop,
                step_label,
                backtrack_trace,
                text_length,
            )?,
            _ => {
                preload.eats_at_least = self.emit_optimized_unanchored_search(id, trace);
                self.emit_choices(id, &mut alt_gens, 0, trace, &mut preload)?;
                trace.clone()
            }
        };

        // The full code of the alternatives whose quick check jumps out of line.
        let new_flush_budget = trace.flush_budget / choice_count as i32;
        for (i, &alternative) in c.alternatives.iter().enumerate() {
            let mut new_trace = trace.clone();
            // Each copy of the deferred actions takes a part of the budget.
            if new_trace.has_any_actions() {
                new_trace.flush_budget = new_flush_budget;
            }
            let next_expects_preload = alt_gens.get(i + 1).is_some_and(|a| a.expects_preload);
            self.emit_out_of_line_continuation(
                id,
                &mut new_trace,
                alternative,
                &alt_gens[i],
                preload.characters,
                next_expects_preload,
            )?;
        }
        Ok(())
    }

    /// Recognizes an exact-counted `LoopChoiceNode` (`min == max == N > 0`, greedy or
    /// non-greedy) whose two alternatives have complementary guards `r < N` and `r >= N`.
    fn exact_count_loop(&self, id: NodeId) -> Option<ExactCountLoop> {
        let NodeKind::Choice(c) = &self.program.node(id).kind else {
            return None;
        };
        let ChoiceKind::Loop(loop_info) = c.kind else {
            return None;
        };
        if c.alternatives.len() != 2 {
            return None;
        }
        let loop_node = loop_info.loop_node?;
        let continue_node = loop_info.continue_node?;
        let (a0, a1) = (c.alternatives[0], c.alternatives[1]);
        let (loop_alt, cont_alt) = if a0.node == loop_node && a1.node == continue_node {
            (a0, a1)
        } else if a1.node == loop_node && a0.node == continue_node {
            (a1, a0)
        } else {
            return None;
        };
        let (Some(g_loop), Some(g_cont)) = (loop_alt.guard, cont_alt.guard) else {
            return None;
        };
        if g_loop.relation != Relation::Lt
            || g_cont.relation != Relation::Geq
            || g_loop.register != g_cont.register
            || g_loop.value != g_cont.value
            || g_loop.value == 0
        {
            return None;
        }
        let count = i32::try_from(g_loop.value).ok()?;
        Some(ExactCountLoop {
            register: g_loop.register,
            count,
            loop_node,
            continue_node,
            read_backward: loop_info.read_backward,
        })
    }

    /// Walks an exact-counted loop body: returns `Some((increment_node, body_len))` if every
    /// node from `exact.loop_node` back to `choice` is a `TextNode` with matching direction
    /// followed directly by `Action::IncrementRegister { register }` -> `choice`, with positive
    /// `body_len` fitting in the trace offset limit.
    fn exact_fixed_length_loop_body(
        &self,
        choice: NodeId,
        exact: ExactCountLoop,
    ) -> Option<(NodeId, i32)> {
        let program = self.program;
        let max_body_len = MAX_CP_OFFSET - CP_OFFSET_SLACK;
        let mut body_len: i32 = 0;
        let mut node = exact.loop_node;
        let mut recursion_depth = 0;
        loop {
            match &program.node(node).kind {
                NodeKind::Text(t) => {
                    if recursion_depth > MAX_RECURSION || t.read_backward != exact.read_backward {
                        return None;
                    }
                    recursion_depth += 1;
                    let len = i32::try_from(t.length()).ok()?;
                    body_len = body_len.checked_add(len)?;
                    if body_len > max_body_len {
                        return None;
                    }
                    node = t.on_success;
                }
                NodeKind::Action(a)
                    if a.action
                        == Action::IncrementRegister {
                            register: exact.register,
                        }
                        && a.on_success == choice =>
                {
                    return (body_len > 0).then_some((node, body_len));
                }
                _ => return None,
            }
        }
    }

    /// Emits an exact-counted `LoopChoiceNode` whose body is general (may contain choices,
    /// captures, empty checks, back-references, or nested loops). Because `r < N` and `r >= N`
    /// are mutually exclusive and exhaustive, failing in `loop_node` backtracks directly without
    /// pushing a dead backtrack edge to `continue_node`.
    fn emit_exact_count_loop(
        &mut self,
        id: NodeId,
        trace: &Trace<'_>,
        exact: ExactCountLoop,
    ) -> EmitResult {
        let NodeKind::Choice(c) = &self.program.node(id).kind else {
            unreachable!("a choice")
        };
        debug_assert!(trace.is_trivial());
        let exit_label = self.masm.new_label();
        self.masm
            .if_register_ge(exact.register, exact.count, Some(exit_label));
        let mut loop_trace = trace.clone();
        if c.not_at_start {
            loop_trace.at_start = TriBool::False;
        }
        self.emit(exact.loop_node, &mut loop_trace)?;

        self.masm.bind(exit_label);
        let mut exit_trace = trace.clone();
        if c.not_at_start {
            exit_trace.at_start = TriBool::False;
        }
        self.emit(exact.continue_node, &mut exit_trace)
    }

    /// Emits a tight backtrack-free exact counted loop (`{N}` / `{N}?`) over pure fixed-length
    /// text: hoisted `CheckPosition` when `N * body_len` fits in `Offset`, zero backtrack stack
    /// pushes per iteration, unchecked forward loads when hoisted, and direct fallthrough to
    /// `continue_node`.
    fn emit_exact_fixed_length_loop(
        &mut self,
        id: NodeId,
        trace: &Trace<'_>,
        exact: ExactCountLoop,
        increment_node: NodeId,
        body_len: i32,
    ) -> EmitResult {
        let NodeKind::Choice(c) = &self.program.node(id).kind else {
            unreachable!("a choice")
        };
        debug_assert!(trace.is_trivial());
        let step = if exact.read_backward {
            -body_len
        } else {
            body_len
        };
        let total_len = i64::from(exact.count) * i64::from(body_len);
        let hoisted_forward = !exact.read_backward && total_len - 1 <= i64::from(MAX_CP_OFFSET);
        let hoisted_backward = exact.read_backward && total_len <= i64::from(MAX_CP_OFFSET);
        if hoisted_forward {
            self.masm
                .check_position((total_len - 1) as i32, trace.backtrack);
        } else if hoisted_backward {
            self.masm
                .check_position(-(total_len as i32), trace.backtrack);
        }

        let loop_top = self.masm.new_label();
        self.masm.bind(loop_top);

        let mut body_trace = Trace {
            backtrack: trace.backtrack,
            bound_checked_up_to: if hoisted_forward { body_len } else { 0 },
            special_loop: Some(SpecialLoop {
                node: id,
                loop_top,
                kind: SpecialLoopKind::ExactCounted {
                    increment_node,
                    register: exact.register,
                    count: exact.count,
                    step,
                },
            }),
            ..Trace::default()
        };
        if c.not_at_start {
            body_trace.at_start = TriBool::False;
        }
        self.emit(exact.loop_node, &mut body_trace)?;

        // Falls through when `exact.register == exact.count`.
        let mut exit_trace = Trace {
            backtrack: trace.backtrack,
            at_start: if exact.read_backward {
                TriBool::Unknown
            } else {
                TriBool::False
            },
            ..Trace::default()
        };
        self.emit(exact.continue_node, &mut exit_trace)
    }

    /// V8 `ChoiceNode::FixedLengthLoopLengthForAlternative`: the length of the text from the
    /// alternative back to the choice, if every node on the way is text.
    fn fixed_length_loop_length_for_alternative(
        &self,
        choice: NodeId,
        alternative: NodeId,
    ) -> Option<i32> {
        let program = self.program;
        let NodeKind::Choice(c) = &program.node(choice).kind else {
            unreachable!("a choice")
        };
        let mut length: i32 = 0;
        let mut node = alternative;
        // The text nodes are emitted by recursion: limit their number.
        let mut recursion_depth = 0;
        while node != choice {
            if recursion_depth > MAX_RECURSION {
                return None;
            }
            recursion_depth += 1;
            let NodeKind::Text(t) = &program.node(node).kind else {
                // V8 `kNodeIsTooComplexForFixedLengthLoops`.
                return None;
            };
            length += t.length() as i32;
            node = t.on_success;
        }
        if c.read_backward() {
            length = -length;
        }
        (MIN_CP_OFFSET..=MAX_CP_OFFSET)
            .contains(&length)
            .then_some(length)
    }

    /// V8 `ChoiceNode::EmitFixedLengthLoop` with `DrainMode::kFull`: returns the trace for
    /// the out-of-line code.
    fn emit_fixed_length_loop<'t>(
        &mut self,
        id: NodeId,
        trace: &Trace<'_>,
        alt_gens: &mut [AltGen],
        preload: &mut Preload,
        special_loop: SpecialLoop,
        step_label: Label,
        backtrack_trace: Trace<'t>,
        text_length: i32,
    ) -> Result<Trace<'t>, TooBig> {
        let program = self.program;
        let NodeKind::Choice(c) = &program.node(id).kind else {
            unreachable!("a choice")
        };
        debug_assert!(trace.special_loop.is_none());
        // The position at the loop entry: the bottom of the step back.
        self.masm.push_current_position();
        // Where the rest is tried: the body failed, or one iteration less.
        let after_body_match_attempt = self.masm.new_label();
        let mut fixed_length_match_trace = Trace::default();
        if c.not_at_start {
            fixed_length_match_trace.at_start = TriBool::False;
        }
        fixed_length_match_trace.backtrack = Some(after_body_match_attempt);
        self.masm.bind(special_loop.loop_top);
        fixed_length_match_trace.special_loop = Some(special_loop);
        let result = self.emit(c.alternatives[0].node, &mut fixed_length_match_trace);
        self.masm.bind(after_body_match_attempt);
        result?;

        let new_trace = backtrack_trace;
        // The only other alternative is the rest after the loop.
        self.emit_choices(id, alt_gens, 1, &new_trace, preload)?;

        self.masm.bind(step_label);
        // Back at the entry position: backtrack.
        self.masm.check_fixed_length_loop(trace.backtrack);
        // Else try the rest one iteration earlier.
        self.masm.advance_current_position(-text_length);
        self.masm.go_to(Some(after_body_match_attempt));
        Ok(new_trace)
    }

    /// V8 `ChoiceNode::EmitOptimizedUnanchoredSearch` (the Boyer-Moore part; RX1 has no
    /// `EmitOneOfMasked3Search`). Returns the eats-at-least value for the preload, if it
    /// computed one.
    fn emit_optimized_unanchored_search(&mut self, id: NodeId, trace: &Trace<'_>) -> Option<u32> {
        let program = self.program;
        let is_plain = program.is_implicit_search_loop(id);
        let is_unicode = !is_plain && program.is_unicode_search_loop(id);
        if !is_plain && !is_unicode {
            return None;
        }
        // The entry of a loop: a trivial trace, nothing preloaded.
        debug_assert!(trace.is_trivial());
        let NodeKind::Choice(c) = &program.node(id).kind else {
            unreachable!("a choice")
        };
        let eats_at_least = MAX_LOOKAHEAD_FOR_BOYER_MOORE.min(program.eats_at_least(id, false));
        if eats_at_least >= 1 {
            let mut bm =
                BoyerMooreLookahead::new(eats_at_least as usize, program.one_byte(), self.arena);
            program.fill_in_bm_info(c.alternatives[0].node, 0, RECURSION_BUDGET, &mut bm, false);
            if is_plain {
                self.emit_skip_instructions(&bm);
            } else {
                self.emit_unicode_skip_instructions(&bm);
            }
        }
        Some(eats_at_least)
    }

    /// Safe SIMD prefix skip for a UTF-16 Unicode (`/u`/`/v`) implicit search loop.
    ///
    /// `UnanchoredAdvance` visits every index except the trail surrogate (`0xDC00..=0xDFFF`) of a
    /// surrogate pair. If position 0 has a selective `(value, mask)` constraint that cannot match
    /// any trail surrogate (`((value ^ 0xDC00) & (mask & 0xFC00)) != 0`), then skipping directly to
    /// the next code unit matching `(u & mask) == value` can never land mid-surrogate-pair and
    /// skips only positions where alternative 0 cannot match.
    fn emit_unicode_skip_instructions(&mut self, bm: &BoyerMooreLookahead<'_>) {
        let Some((val, mask)) = bm.at(0).common_mask_value() else {
            return;
        };
        let excludes_trail_surrogate = ((val ^ 0xdc00) & (mask & 0xfc00)) != 0;
        let selective = bm.count(0) <= 4
            && (mask.count_ones() >= 14 || (val >= 0x100 && mask.count_ones() >= 12));
        if excludes_trail_surrogate && selective {
            let last = bm.length() as i32 - 1;
            let cont = self.masm.new_label();
            self.masm
                .skip_until_char_and(0, 1, val, mask, last, Some(cont), Some(cont));
            self.masm.bind(cont);
        }
    }

    /// V8 `BoyerMooreLookahead::EmitSkipInstructions`.
    fn emit_skip_instructions(&mut self, bm: &BoyerMooreLookahead<'_>) {
        let last = bm.length() as i32 - 1;
        let plan = bm.skip_plan(self.frequencies);
        if matches!(plan, SkipPlan::Backtrack) {
            self.masm.backtrack();
            return;
        }
        // On UTF-16, a mod-128 bit-table scan aliases non-ASCII code units with ASCII and runs
        // scalar when strided (`by > 1`). If any prefix position requires an exact non-Latin-1
        // code unit (`>= 0x100`), emit an exact 16-bit `SkipUntilChar` (`by = 1`), which unlocks
        // full SIMD scanning in both T0 (`ep9_rx1`) and T1 (`ep9_rx2`) with zero mod-128 aliases.
        if !self.program.one_byte()
            && (0..bm.length()).all(|i| bm.count(i) > 0)
            && let Some((k, c)) = (0..bm.length())
                .filter_map(|i| {
                    bm.at(i)
                        .exact_char()
                        .filter(|&c| c >= 0x100)
                        .map(|c| (i, c))
                })
                .min_by_key(|&(i, c)| (self.frequencies.frequency((c & 0x7f) as usize), i))
        {
            let cont = self.masm.new_label();
            self.masm
                .skip_until_char_and(k as i32, 1, c, 0xffff, last, Some(cont), Some(cont));
            self.masm.bind(cont);
            return;
        }
        match plan {
            SkipPlan::None => {}
            // No unit can be at a position: this start fails.
            SkipPlan::Backtrack => self.masm.backtrack(),
            SkipPlan::CharAnd {
                max_lookahead,
                value,
                mask,
            } => {
                let cont = self.masm.new_label();
                let (v, m) = match bm.at(max_lookahead as usize).exact_char() {
                    Some(exact) => (
                        exact,
                        if self.program.one_byte() {
                            0xff
                        } else {
                            0xffff
                        },
                    ),
                    None => (value, mask),
                };
                self.masm.skip_until_char_and(
                    max_lookahead as i32,
                    1,
                    v,
                    m,
                    last,
                    Some(cont),
                    Some(cont),
                );
                self.masm.bind(cont);
            }
            SkipPlan::BitInTable {
                max_lookahead,
                skip,
                table,
                ..
            } => {
                let cont = self.masm.new_label();
                self.masm.skip_until_bit_in_table(
                    max_lookahead as i32,
                    &table,
                    skip as i32,
                    last,
                    Some(cont),
                    Some(cont),
                );
                self.masm.bind(cont);
            }
        }
    }

    /// V8 `ChoiceNode::SetUpPreLoad`.
    fn set_up_preload(&self, id: NodeId, trace: &Trace<'_>, preload: &mut Preload) {
        let program = self.program;
        let eats = *preload
            .eats_at_least
            .get_or_insert_with(|| program.eats_at_least(id, trace.at_start == TriBool::False));
        // V8 `CalculatePreloadCharacters` (the bytecode backend reads unaligned words).
        debug_assert!(self.masm.can_read_unaligned());
        preload.characters = preload_characters(eats, program.one_byte());
        preload.is_current = trace.characters_preloaded == preload.characters;
        preload.has_checked_bounds = preload.is_current;
    }

    /// V8 `ChoiceNode::GenerateGuard`.
    fn generate_guard(&mut self, guard: Guard, trace: &Trace<'_>) {
        debug_assert!(!trace.mentions_reg(guard.register));
        match guard.relation {
            Relation::Lt => {
                self.masm
                    .if_register_ge(guard.register, guard.value as i32, trace.backtrack);
            }
            Relation::Geq => {
                self.masm
                    .if_register_lt(guard.register, guard.value as i32, trace.backtrack);
            }
        }
    }

    /// V8 `ChoiceNode::EmitChoices` (no `TryEmitMaskedValueDispatch`, no parked grant).
    fn emit_choices(
        &mut self,
        id: NodeId,
        alt_gens: &mut [AltGen],
        first_choice: usize,
        trace: &Trace<'_>,
        preload: &mut Preload,
    ) -> EmitResult {
        let program = self.program;
        let NodeKind::Choice(c) = &program.node(id).kind else {
            unreachable!("a choice")
        };
        self.set_up_preload(id, trace, preload);
        let choice_count = c.alternatives.len();
        let new_flush_budget = trace.flush_budget / choice_count as i32;
        for (i, &alternative) in c.alternatives.iter().enumerate().skip(first_choice) {
            let is_last = i == choice_count - 1;
            let fall_through_on_failure = !is_last;
            let alt_gen = &mut alt_gens[i];
            alt_gen.quick_check_details = QuickCheckDetails::new(preload.characters);
            let mut new_trace = trace.clone();
            new_trace.characters_preloaded = if preload.is_current {
                preload.characters
            } else {
                0
            };
            if preload.has_checked_bounds {
                new_trace.bound_checked_up_to = preload.characters as i32;
            }
            new_trace.quick_check_performed.clear();
            if c.not_at_start {
                new_trace.at_start = TriBool::False;
            }
            if !is_last {
                new_trace.backtrack = Some(alt_gen.after);
            }
            alt_gen.expects_preload = preload.is_current;
            let possible_success = alt_gen.possible_success;
            let mut details = alt_gen.quick_check_details;
            let mut generate_full_check_inline = false;
            // V8 --regexp-optimization and --regexp-quick-check (both on).
            let quick_check = c.try_to_emit_quick_check_for_alternative(i == 0)
                && self.emit_quick_check(
                    alternative.node,
                    trace,
                    &new_trace,
                    preload.has_checked_bounds,
                    possible_success,
                    &mut details,
                    fall_through_on_failure,
                    id,
                );
            alt_gens[i].quick_check_details = details;
            if quick_check {
                preload.is_current = true;
                preload.has_checked_bounds = true;
                // The quick check falls through on a hit: the full code follows here.
                if !fall_through_on_failure {
                    self.masm.bind(possible_success);
                    new_trace.quick_check_performed = details;
                    new_trace.characters_preloaded = preload.characters;
                    new_trace.bound_checked_up_to = preload.characters as i32;
                    generate_full_check_inline = true;
                }
            } else if details.cannot_match() {
                if !fall_through_on_failure {
                    self.masm.go_to(trace.backtrack);
                }
                continue;
            } else {
                // No quick check: the full code here. A later alternative's code need not
                // keep the preload (earlier slow checks come here on failure).
                if i != first_choice {
                    alt_gens[i].expects_preload = false;
                    new_trace.invalidate_current_character();
                }
                generate_full_check_inline = true;
            }
            if generate_full_check_inline {
                if new_trace.has_any_actions() {
                    new_trace.flush_budget = new_flush_budget;
                }
                if let Some(guard) = alternative.guard {
                    self.generate_guard(guard, &new_trace);
                }
                self.emit(alternative.node, &mut new_trace)?;
                preload.is_current = false;
            }
            self.masm.bind(alt_gens[i].after);
        }
        Ok(())
    }

    /// V8 `ChoiceNode::EmitOutOfLineContinuation` (no parked grant).
    fn emit_out_of_line_continuation(
        &mut self,
        id: NodeId,
        trace: &mut Trace<'_>,
        alternative: GuardedAlternative,
        alt_gen: &AltGen,
        preload_characters: usize,
        next_expects_preload: bool,
    ) -> EmitResult {
        if !self.masm.is_linked(alt_gen.possible_success) {
            return Ok(());
        }
        let NodeKind::Choice(c) = &self.program.node(id).kind else {
            unreachable!("a choice")
        };
        self.masm.bind(alt_gen.possible_success);
        let mut out_of_line_trace = trace.clone();
        out_of_line_trace.characters_preloaded = preload_characters;
        out_of_line_trace.quick_check_performed = alt_gen.quick_check_details;
        if c.not_at_start {
            out_of_line_trace.at_start = TriBool::False;
        }
        let reload_current_char = self.masm.new_label();
        out_of_line_trace.backtrack = Some(if next_expects_preload {
            // Reloads the characters at the position, then goes to `after`.
            reload_current_char
        } else {
            alt_gen.after
        });
        if let Some(guard) = alternative.guard {
            self.generate_guard(guard, &out_of_line_trace);
        }
        self.emit(alternative.node, &mut out_of_line_trace)?;
        if next_expects_preload {
            self.masm.bind(reload_current_char);
            // The quick check that came here did the checked load: no bounds check.
            self.masm.load_current_character(
                trace.cp_offset,
                None,
                false,
                preload_characters as u32,
                None,
            );
            self.masm.go_to(Some(alt_gen.after));
        }
        Ok(())
    }

    /// V8 `Node::EmitQuickCheck`: true if it emitted a quick check for `node`.
    fn emit_quick_check(
        &mut self,
        node: NodeId,
        bounds_check_trace: &Trace<'_>,
        trace: &Trace<'_>,
        preload_has_checked_bounds: bool,
        on_possible_success: Label,
        details: &mut QuickCheckDetails,
        fall_through_on_failure: bool,
        predecessor: NodeId,
    ) -> bool {
        let program = self.program;
        let one_byte = program.one_byte();
        if details.characters() == 0 {
            return false;
        }
        program.quick_check_details(
            node,
            details,
            0,
            trace.at_start == TriBool::False,
            RECURSION_BUDGET,
        );
        if details.cannot_match() || !details.rationalize(one_byte) {
            return false;
        }
        let characters = details.characters();
        debug_assert!(characters == 1 || self.masm.can_read_unaligned());
        let mut mask = details.mask();
        let value = details.value();

        if trace.characters_preloaded != characters {
            debug_assert_eq!(trace.cp_offset, bounds_check_trace.cp_offset);
            // The bounds check uses what every alternative eats: if it fails, none can
            // match, so it backtracks at once.
            let eats_at_least =
                program.eats_at_least(predecessor, bounds_check_trace.at_start == TriBool::False);
            debug_assert!(eats_at_least as usize >= characters);
            let cp_offset = trace.cp_offset;
            let bounds_check_offset = self
                .masm
                .calculate_bounds_check_offset(cp_offset, eats_at_least);
            self.masm.load_current_character(
                cp_offset,
                bounds_check_trace.backtrack,
                !preload_has_checked_bounds,
                characters as u32,
                Some(bounds_check_offset),
            );
        }

        // One character, not exact: a membership table may do better than the mask.
        if characters == 1 && !details.position(0).determines_perfectly {
            let not_at_start = trace.at_start == TriBool::False;
            if let Some(table) = self.try_build_first_character_table(node, mask, not_at_start) {
                // The table proved membership, not the mask equation: publish no mask.
                details.forget_first_mask();
                if fall_through_on_failure {
                    self.masm
                        .check_bit_in_table(&table, Some(on_possible_success));
                } else {
                    let matched = self.masm.new_label();
                    self.masm.check_bit_in_table(&table, Some(matched));
                    self.masm.go_to(trace.backtrack);
                    self.masm.bind(matched);
                }
                return true;
            }
        }

        let mut need_mask = true;
        if characters == 1 {
            // A one-character load is masked already.
            let char_mask = char_mask(one_byte);
            if mask & char_mask == char_mask {
                need_mask = false;
            }
            mask &= char_mask;
        } else if characters == 2 && one_byte {
            // A 16-bit load with zero extend.
            if mask & 0xffff == 0xffff {
                need_mask = false;
            }
        } else if mask == u32::MAX {
            need_mask = false;
        }

        if fall_through_on_failure {
            if need_mask {
                self.masm
                    .check_character_after_and(value, mask, Some(on_possible_success));
            } else {
                self.masm.check_character(value, Some(on_possible_success));
            }
        } else if need_mask {
            self.masm
                .check_not_character_after_and(value, mask, trace.backtrack);
        } else {
            self.masm.check_not_character(value, trace.backtrack);
        }
        true
    }

    /// V8 `TryBuildFirstCharacterTable`: a table of the first characters, if it is more
    /// selective than the mask.
    fn try_build_first_character_table(
        &self,
        node: NodeId,
        mask: u32,
        not_at_start: bool,
    ) -> Option<[u8; TABLE_SIZE]> {
        let program = self.program;
        if program.eats_at_least(node, not_at_start) < 1 {
            return None;
        }
        let mut lookahead = BoyerMooreLookahead::new(1, program.one_byte(), self.arena);
        program.fill_in_bm_info(node, 0, RECURSION_BUDGET, &mut lookahead, not_at_start);
        let count = lookahead.at(0).map_count();
        if count == 0 {
            // The set is not known.
            return None;
        }
        // Each table entry stands for (char_mask + 1) / 128 code units.
        let char_mask = char_mask(program.one_byte());
        let alias_factor = (char_mask + 1) / TABLE_SIZE as u32;
        let mask_accepts = 1u32 << (!mask & char_mask).count_ones();
        if count * alias_factor >= mask_accepts {
            return None;
        }
        let (table, _, _) = lookahead.skip_table(0, 0);
        Some(table)
    }
}
