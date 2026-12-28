// Copyright 2019 the V8 project authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Ported for ep9 from V8 src/regexp/regexp-compiler.h (class Trace, SpecialLoopState,
// PreloadState, the Compiler work list) and src/regexp/regexp-compiler.cc (Compiler::Assemble,
// the Trace methods, Node::LimitVersions, KeepRecursing, and the Emit methods of EndNode,
// NegativeSubmatchSuccess, ActionNode, AssertionNode, BackReferenceNode,
// UnanchoredAdvanceNode and TextNode) at 40f4b69c3bc25f2a9c1c4137e27c545b6b1183d0.
// The V8 licence text is in THIRD-PARTY-LICENSE (entry "V8 (BSD-3-Clause)").

//! The code generator (port step 4): it walks the node graph and calls a
//! [`MacroAssembler`] (V8 `Compiler::Assemble` and the `Emit` method of each node).
//!
//! ```text
//! start node, trivial Trace
//!   -> node.Emit(trace): code for the node, then the successor with a new Trace
//!      Trace = what the code knows here and has not done yet: the deferred register
//!      writes (actions), the position offset, the preloaded characters, the quick check
//!      already passed, the backtrack target
//!   -> Flush: does the deferred work, pushes an undo place, then the node with a
//!      trivial trace (its code can be reused: a GoTo to its label)
//!   -> work list: nodes that got a GoTo but no code yet
//! ```
//!
//! A node gets its own code up to 10 times (V8 `kMaxCopiesCodeGenerated`), then a generic
//! copy that the others jump to. The emit recursion is bounded by V8's depth (100); a deeper
//! node goes to the work list.
//!
//! Port gaps, by V8 flag (each an optimization; none changes what a pattern matches): RX1
//! emits what V8 emits with `--no-regexp-atomic-loop` (no `AtomicLoopKind`, `DrainMode`,
//! `ParkedGrant`: every fixed-length loop gets the full drain), `--no-regexp-masked-dispatch`
//! (no `TryEmitMaskedValueDispatch`) and `--no-regexp-simd-in-rc` (no `EmitOneOfMasked3Search`,
//! `MaybeEmitFixedLengthConsumeScan`, `EmitSkipUntilOneOfMaskedSearch`,
//! `EmitSkipUntilSearchPrelude`: the scan bytecodes come from the peephole pass, as in V8
//! with that flag). V8 also caches a Boyer-Moore lookahead on a node (`bm_info`) and may read
//! a lookahead made for a wider walk (a superset); RX1 makes a new one each time, so a `\b`
//! may know more about the next character, never less.

#![allow(clippy::too_many_arguments)]

mod choice;
mod class;

use ep9_mem::{AVec, Arena};

use crate::bytecode::{
    BytecodeGenerator, Code, MAX_CP_OFFSET, MIN_CP_OFFSET, StackCheck, StandardCharacterSet,
};
use crate::error::Error;
use crate::flags::Flags;
use crate::macro_assembler::{
    LEAD_SURROGATE_END, LEAD_SURROGATE_START, Label, MacroAssembler, TRAIL_SURROGATE_END,
    TRAIL_SURROGATE_START, Target,
};

use super::boyer_moore::{BoyerMooreLookahead, FrequencyCollator};
use super::node::{Action, AssertionKind, End, NodeId, NodeKind, TextElementKind, TextNode};
use super::quick_check::QuickCheckDetails;
use super::{MAX_LOOKAHEAD_FOR_BOYER_MOORE, Program, RECURSION_BUDGET};

/// V8 `Compiler::kMaxRecursion` (the Linux and Windows value; V8 on macOS uses 50).
pub(crate) const MAX_RECURSION: u32 = 100;
/// V8 `Node::kMaxCopiesCodeGenerated`.
const MAX_COPIES_CODE_GENERATED: u32 = 10;
/// V8 `Trace::kCPOffsetSlack`.
const CP_OFFSET_SLACK: i32 = 1;
/// The initial flush budget of a trace (V8 `flush_budget_(100)`).
const FLUSH_BUDGET: i32 = 100;

/// The program needs more than the bytecode can hold (V8 `SetRegExpTooBig`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TooBig;

type EmitResult = Result<(), TooBig>;

/// V8 `Trace::TriBool`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TriBool {
    False,
    True,
    Unknown,
}

/// One deferred action of a trace chain, newest first (V8 keeps a `next_` pointer from each
/// trace to the one it was copied from; only the traces with an action matter).
#[derive(Debug)]
struct Deferred<'a> {
    action: Action,
    /// The position offset where the action was deferred (V8 `trace->next()->cp_offset()`).
    cp_offset: i32,
    next: Option<&'a Deferred<'a>>,
}

/// V8 `ActionNode::register_from` and `register_to` (simple actions only).
fn register_span(action: Action) -> (u32, u32) {
    match action {
        Action::SetRegisterForLoop { register, .. }
        | Action::IncrementRegister { register }
        | Action::StorePosition { register, .. }
        | Action::RestorePosition { register } => (register, register),
        Action::ClearCaptures { from, to } => (from, to),
        _ => unreachable!("only simple actions are deferred"),
    }
}

fn mentions(action: Action, register: u32) -> bool {
    let (from, to) = register_span(action);
    (from..=to).contains(&register)
}

/// Which fixed-length loop form a [`SpecialLoop`] trace is emitting inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpecialLoopKind {
    /// V8 greedy unbounded fixed-length loop (back edge at `ChoiceNode`).
    GreedyUnbounded,
    /// Backtrack-free exact counted `{N}` / `{N}?` loop over pure fixed-length text
    /// (back edge at `Action::IncrementRegister { register }` -> `node`).
    ExactCounted {
        increment_node: NodeId,
        register: u32,
        count: i32,
        step: i32,
    },
}

/// The state of a fixed-length loop the code is in (V8 `SpecialLoopState`, the part a
/// trace reads).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SpecialLoop {
    /// The loop choice node.
    node: NodeId,
    /// The top of the loop body.
    loop_top: Label,
    /// Unbounded greedy fixed-length loop or exact counted loop.
    kind: SpecialLoopKind,
}

/// V8 `Trace`.
#[derive(Clone, Debug)]
pub(crate) struct Trace<'a> {
    cp_offset: i32,
    flush_budget: i32,
    at_start: TriBool,
    actions: Option<&'a Deferred<'a>>,
    backtrack: Target,
    special_loop: Option<SpecialLoop>,
    characters_preloaded: usize,
    bound_checked_up_to: i32,
    quick_check_performed: QuickCheckDetails,
}

impl Default for Trace<'_> {
    fn default() -> Self {
        Trace {
            cp_offset: 0,
            flush_budget: FLUSH_BUDGET,
            at_start: TriBool::Unknown,
            actions: None,
            backtrack: None,
            special_loop: None,
            characters_preloaded: 0,
            bound_checked_up_to: 0,
            quick_check_performed: QuickCheckDetails::new(0),
        }
    }
}

impl<'a> Trace<'a> {
    /// V8 `has_any_actions`.
    fn has_any_actions(&self) -> bool {
        self.actions.is_some()
    }

    /// V8 `is_trivial`: no state that changes the code; its code can be reused.
    fn is_trivial(&self) -> bool {
        self.backtrack.is_none()
            && !self.has_any_actions()
            && self.cp_offset == 0
            && self.characters_preloaded == 0
            && self.bound_checked_up_to == 0
            && self.quick_check_performed.characters() == 0
            && self.at_start == TriBool::Unknown
    }

    /// The deferred actions, newest first.
    fn deferred(&self) -> impl Iterator<Item = &'a Deferred<'a>> + use<'a> {
        std::iter::successors(self.actions, |d| d.next)
    }

    /// V8 `mentions_reg`.
    fn mentions_reg(&self, register: u32) -> bool {
        self.deferred().any(|d| mentions(d.action, register))
    }

    /// V8 `GetStoredPosition`: the offset a deferred position store to `register` holds.
    fn stored_position(&self, register: u32) -> Option<i32> {
        let d = self.deferred().find(|d| mentions(d.action, register))?;
        match d.action {
            Action::StorePosition { .. } | Action::RestorePosition { .. } => Some(d.cp_offset),
            _ => None,
        }
    }

    /// V8 `InvalidateCurrentCharacter`.
    fn invalidate_current_character(&mut self) {
        self.characters_preloaded = 0;
    }

    /// V8 `AdvanceCurrentPositionInTrace`.
    fn advance_current_position_in_trace(&mut self, by: i32) -> EmitResult {
        // No shift of the current character register: forget the preload.
        self.characters_preloaded = 0;
        // What the quick check proved moves with the position.
        match usize::try_from(by) {
            Ok(by) => self.quick_check_performed.advance(by),
            Err(_) => self.quick_check_performed.clear(),
        }
        self.cp_offset += by;
        self.bound_checked_up_to = (self.bound_checked_up_to - by).max(0);
        if self.cp_offset.abs() + CP_OFFSET_SLACK > MAX_CP_OFFSET {
            self.cp_offset = 0;
            return Err(TooBig);
        }
        Ok(())
    }
}

/// V8 `Trace::FlushMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlushMode {
    Full,
    /// The match succeeded: no undo, no position update.
    Success,
}

/// V8 `DeferredActionUndoType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Undo {
    Ignore,
    Restore,
    Clear,
}

/// V8 `RegisterFlushInfo`.
#[derive(Clone, Copy, Debug)]
struct FlushInfo {
    undo: Undo,
    value: i32,
    absolute: bool,
    clear: bool,
    store_position: Option<i32>,
}

/// V8 `Node::LimitResult` (`FAILED` is the error of the result).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limit {
    Done,
    Continue,
}

/// The code generator state of a node (V8 `Node::label_`, `on_work_list_`, `trace_count_`).
#[derive(Clone, Copy, Debug, Default)]
struct NodeState {
    label: Option<Label>,
    on_work_list: bool,
    trace_count: u32,
}

/// V8 `TextNode::TextEmitPassType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextPass {
    NonLatin1,
    SimpleCharacter,
    NonLetterCharacter,
    CaseCharacter,
    CharacterClass,
}

/// V8 `AssertionNode::IfPrevious`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IfPrevious {
    IsNonWord,
    IsWord,
}

/// The code generator (the code-generating part of V8 `Compiler`).
pub(crate) struct Emitter<'a> {
    program: &'a Program<'a>,
    arena: &'a Arena,
    masm: &'a mut dyn MacroAssembler,
    frequencies: &'a FrequencyCollator,
    states: AVec<'a, NodeState>,
    work_list: AVec<'a, NodeId>,
    recursion_depth: u32,
    limiting_recursion: bool,
    /// What the traces that are open now do to registers on backtrack: a flush adds its part at
    /// the end, and takes it off when the code of its successor is there.
    undos: AVec<'a, (u32, Undo)>,
    /// A buffer of [`Emitter::perform_deferred_actions`].
    affected: AVec<'a, u32>,
    /// V8 `RegExpMacroAssembler::global()`: the pattern has `g`.
    global: bool,
}

impl<'a> Emitter<'a> {
    pub(crate) fn new(
        program: &'a Program<'a>,
        masm: &'a mut dyn MacroAssembler,
        frequencies: &'a FrequencyCollator,
    ) -> Emitter<'a> {
        debug_assert_eq!(masm.one_byte(), program.one_byte());
        let arena = program.arena;
        let mut states = Vec::with_capacity_in(program.nodes().len(), arena);
        states.extend(program.nodes().iter().map(|n| NodeState {
            // V8 `SetDoNotInline`: act as if the copies were all made.
            trace_count: match &n.kind {
                NodeKind::Choice(c) if c.do_not_inline => MAX_COPIES_CODE_GENERATED,
                _ => 0,
            },
            ..NodeState::default()
        }));
        Emitter {
            program,
            arena,
            masm,
            frequencies,
            states,
            work_list: Vec::new_in(arena),
            recursion_depth: 0,
            limiting_recursion: false,
            undos: Vec::new_in(arena),
            affected: Vec::new_in(arena),
            global: program.flags().contains(Flags::GLOBAL),
        }
    }

    /// V8 `Compiler::Assemble` up to `GetCode`.
    pub(crate) fn assemble(&mut self) -> EmitResult {
        let program = self.program;
        let fail = self.masm.new_label();
        // The fail place is the bottom of the backtrack stack.
        self.masm.push_backtrack(fail);
        let flags = program.flags();
        let may_step_back = !program.one_byte()
            && flags.either_unicode()
            && (flags.contains(Flags::GLOBAL) || flags.contains(Flags::STICKY));
        let check_lead_surrogate = self.masm.new_label();
        let not_in_surrogate_pair = self.masm.new_label();
        if may_step_back {
            // Start at the lead surrogate of a pair, not in its middle.
            self.masm
                .load_current_character(0, Some(not_in_surrogate_pair), true, 1, None);
            self.masm.check_character_in_range(
                TRAIL_SURROGATE_START,
                TRAIL_SURROGATE_END,
                Some(check_lead_surrogate),
            );
            self.masm.bind(not_in_surrogate_pair);
        }
        let mut new_trace = Trace::default();
        self.emit(program.start(), &mut new_trace)?;
        self.masm.bind_jump_target(fail);
        self.masm.fail();
        if may_step_back {
            self.masm.bind(check_lead_surrogate);
            self.masm
                .load_current_character(-1, Some(not_in_surrogate_pair), true, 1, None);
            self.masm.check_character_not_in_range(
                LEAD_SURROGATE_START,
                LEAD_SURROGATE_END,
                Some(not_in_surrogate_pair),
            );
            self.masm.advance_current_position(-1);
            self.masm.go_to(Some(not_in_surrogate_pair));
        }
        while let Some(id) = self.work_list.pop() {
            self.states[id.index()].on_work_list = false;
            if !self.label_is_bound(id) {
                self.emit(id, &mut new_trace)?;
            }
        }
        Ok(())
    }

    // ---- node bookkeeping ----------------------------------------------------------------

    /// V8 `Node::label` (made on first use).
    fn label(&mut self, id: NodeId) -> Label {
        if let Some(l) = self.states[id.index()].label {
            return l;
        }
        let l = self.masm.new_label();
        self.states[id.index()].label = Some(l);
        l
    }

    fn label_is_bound(&self, id: NodeId) -> bool {
        self.states[id.index()]
            .label
            .is_some_and(|l| self.masm.is_bound(l))
    }

    /// V8 `Compiler::AddWork`.
    fn add_work(&mut self, id: NodeId) {
        if !self.states[id.index()].on_work_list && !self.label_is_bound(id) {
            self.states[id.index()].on_work_list = true;
            self.work_list.push(id);
        }
    }

    /// V8 `Node::KeepRecursing`.
    fn keep_recursing(&self) -> bool {
        !self.limiting_recursion && self.recursion_depth <= MAX_RECURSION
    }

    /// V8 `Node::LimitVersions`.
    fn limit_versions(&mut self, id: NodeId, trace: &Trace<'_>) -> Result<Limit, TooBig> {
        // In a fixed-length loop: no reuse.
        if trace.special_loop.is_some() {
            return Ok(Limit::Continue);
        }
        if trace.is_trivial() {
            if self.label_is_bound(id)
                || self.states[id.index()].on_work_list
                || !self.keep_recursing()
            {
                // A generic copy exists or is queued: jump there.
                let l = self.label(id);
                self.masm.go_to(Some(l));
                self.add_work(id);
                return Ok(Limit::Done);
            }
            // This is the generic copy.
            let l = self.label(id);
            self.masm.bind(l);
            return Ok(Limit::Continue);
        }
        // A copy for this trace only; not too many of them.
        self.states[id.index()].trace_count += 1;
        if self.keep_recursing()
            && self.program.optimize()
            && self.states[id.index()].trace_count < MAX_COPIES_CODE_GENERATED
        {
            return Ok(Limit::Continue);
        }
        // Too many copies or too deep: flush and use the generic copy.
        let was_limiting = self.limiting_recursion;
        self.limiting_recursion = true;
        let result = self.flush(trace, id, FlushMode::Full);
        self.limiting_recursion = was_limiting;
        result.map(|()| Limit::Done)
    }

    /// Runs `f` one level deeper (V8 `RecursionCheck`).
    fn deeper(&mut self, f: impl FnOnce(&mut Self) -> EmitResult) -> EmitResult {
        self.recursion_depth += 1;
        let r = f(self);
        self.recursion_depth -= 1;
        r
    }

    // ---- flush -----------------------------------------------------------------------------

    /// V8 `Trace::FindAffectedRegisters`: each register once, in order.
    fn find_affected_registers(trace: &Trace<'_>, affected: &mut AVec<'a, u32>) {
        affected.clear();
        for d in trace.deferred() {
            let (from, to) = register_span(d.action);
            affected.extend(from..=to);
        }
        affected.sort_unstable();
        affected.dedup();
    }

    /// V8 `Trace::ScanDeferredActions`: for `register`, the last action (newest first in the
    /// chain) and the undo on backtrack.
    fn scan_deferred_actions(trace: &Trace<'_>, register: u32) -> FlushInfo {
        let mut info = FlushInfo {
            undo: Undo::Ignore,
            value: 0,
            absolute: false,
            clear: false,
            store_position: None,
        };
        for d in trace.deferred() {
            if !mentions(d.action, register) {
                continue;
            }
            match d.action {
                Action::SetRegisterForLoop { value, .. } => {
                    if !info.absolute {
                        info.value += value as i32;
                        info.absolute = true;
                    }
                    // A loop counter may have a value from an outer iteration.
                    info.undo = Undo::Restore;
                }
                Action::IncrementRegister { .. } => {
                    if !info.absolute {
                        info.value += 1;
                    }
                    info.undo = Undo::Restore;
                }
                Action::StorePosition { .. } | Action::RestorePosition { .. } => {
                    if !info.clear && info.store_position.is_none() {
                        info.store_position = Some(d.cp_offset);
                    }
                    // Capture 0 is always set on success: no undo.
                    info.undo = if register <= 1 {
                        Undo::Ignore
                    } else if matches!(d.action, Action::StorePosition { .. }) {
                        Undo::Clear
                    } else {
                        Undo::Restore
                    };
                }
                Action::ClearCaptures { .. } => {
                    // A later store (seen first) wins over an earlier clear.
                    if info.store_position.is_none() {
                        info.clear = true;
                    }
                    info.undo = Undo::Restore;
                }
                _ => unreachable!("only simple actions are deferred"),
            }
        }
        info
    }

    /// V8 `Trace::PerformDeferredActions`: puts the registers to pop and to clear on undo on
    /// [`Emitter::undos`], in order. Returns where they start there.
    fn perform_deferred_actions(&mut self, trace: &Trace<'_>) -> usize {
        let start = self.undos.len();
        let mut affected = std::mem::replace(&mut self.affected, Vec::new_in(self.arena));
        Self::find_affected_registers(trace, &mut affected);
        // A push checks the stack limit now and then.
        let mut pushes = 0;
        for &register in &affected {
            let info = Self::scan_deferred_actions(trace, register);
            match info.undo {
                Undo::Restore => {
                    pushes += 1;
                    let mut check = StackCheck::No;
                    if pushes == self.masm.stack_limit_slack_slot_count() {
                        check = StackCheck::Check;
                        pushes = 0;
                    }
                    self.masm.push_register(register, check);
                    self.undos.push((register, Undo::Restore));
                }
                Undo::Clear => self.undos.push((register, Undo::Clear)),
                Undo::Ignore => {}
            }
            // The last action (or the sum of the increments).
            if let Some(store) = info.store_position {
                self.masm
                    .write_current_position_to_register(register, store);
            } else if info.clear {
                self.masm.clear_registers(register, register);
            } else if info.absolute {
                self.masm.set_register(register, info.value);
            } else if info.value != 0 {
                self.masm.advance_register(register, info.value);
            }
        }
        self.affected = affected;
        start
    }

    /// V8 `Trace::RestoreAffectedRegisters`: takes the registers from `start` on off
    /// [`Emitter::undos`], highest register first; runs of cleared registers become one clear.
    fn restore_affected_registers(&mut self, start: usize) {
        while self.undos.len() > start {
            let Some((clear_to, undo)) = self.undos.pop() else {
                break;
            };
            if undo == Undo::Restore {
                self.masm.pop_register(clear_to);
                continue;
            }
            let mut from = clear_to;
            while from > 0 && self.undos[start..].last() == Some(&(from - 1, Undo::Clear)) {
                self.undos.pop();
                from -= 1;
            }
            self.masm.clear_registers(from, clear_to);
        }
    }

    /// V8 `Trace::Flush`: does the deferred work of `trace` (with its undo), then emits
    /// `successor` with a trivial trace.
    fn flush(&mut self, trace: &Trace<'_>, successor: NodeId, mode: FlushMode) -> EmitResult {
        debug_assert!(!trace.is_trivial());
        // On success the position matters only to restart a global match.
        let update_current_position =
            trace.cp_offset != 0 && (mode != FlushMode::Success || self.global);
        if !trace.has_any_actions() && (trace.backtrack.is_none() || mode == FlushMode::Success) {
            // Only a position advance to do.
            if update_current_position {
                self.masm.advance_current_position(trace.cp_offset);
            }
            let mut new_state = Trace::default();
            return self.emit(successor, &mut new_state);
        }
        if trace.backtrack.is_some() && mode != FlushMode::Success {
            // A choice set the backtrack place: it expects the position saved.
            self.masm.push_current_position();
        }
        let undo_start = self.perform_deferred_actions(trace);
        if update_current_position {
            self.masm.advance_current_position(trace.cp_offset);
        }
        if mode == FlushMode::Success {
            self.undos.truncate(undo_start);
            let mut new_state = Trace::default();
            return self.emit(successor, &mut new_state);
        }
        let undo = self.masm.new_label();
        self.masm.push_backtrack(undo);
        if self.keep_recursing() {
            let mut new_state = Trace::default();
            self.emit(successor, &mut new_state)?;
        } else {
            self.add_work(successor);
            let l = self.label(successor);
            self.masm.go_to(Some(l));
        }
        // On backtrack: undo, then go on backtracking.
        self.masm.bind_jump_target(undo);
        self.restore_affected_registers(undo_start);
        if trace.backtrack.is_none() {
            self.masm.backtrack();
        } else {
            self.masm.pop_current_position();
            self.masm.go_to(trace.backtrack);
        }
        Ok(())
    }

    // ---- the node kinds --------------------------------------------------------------------

    /// V8 `Node::Emit`.
    fn emit(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        let program = self.program;
        match &program.node(id).kind {
            NodeKind::End(End::NegativeSubmatchSuccess { .. }) => {
                self.emit_negative_submatch_success(id);
                Ok(())
            }
            NodeKind::End(_) => self.emit_end(id, trace),
            NodeKind::Action(_) => self.emit_action(id, trace),
            NodeKind::Text(_) => self.emit_text(id, trace),
            NodeKind::Assertion(_) => self.emit_assertion(id, trace),
            NodeKind::BackReference(_) => self.emit_back_reference(id, trace),
            NodeKind::UnanchoredAdvance { .. } => self.emit_unanchored_advance(id, trace),
            NodeKind::Choice(_) => self.emit_choice_node(id, trace),
        }
    }

    /// V8 `NegativeSubmatchSuccess::Emit`: the trace does not matter (the frame is thrown
    /// away), so this code is generic.
    fn emit_negative_submatch_success(&mut self, id: NodeId) {
        let NodeKind::End(End::NegativeSubmatchSuccess {
            stack_pointer_register,
            position_register,
            clear_capture_count,
            clear_capture_start,
        }) = self.program.node(id).kind
        else {
            unreachable!("a negative submatch success")
        };
        if !self.label_is_bound(id) {
            let l = self.label(id);
            self.masm.bind(l);
        }
        // Drop the backtrack stack of the body and restore the position.
        self.masm
            .read_current_position_from_register(position_register);
        self.masm
            .read_stack_pointer_from_register(stack_pointer_register);
        if clear_capture_count > 0 {
            // The body's captures, set while it matched.
            self.masm.clear_registers(
                clear_capture_start,
                clear_capture_start + clear_capture_count - 1,
            );
        }
        // The top of the stack is the backtrack BeginNegativeSubmatch pushed.
        self.masm.backtrack();
    }

    /// V8 `EndNode::Emit`.
    fn emit_end(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        if self.program.node(id).is_backtrack() {
            if trace.is_trivial() && !self.label_is_bound(id) {
                // Only reached from the work list (a deep recursion).
                let l = self.label(id);
                self.masm.bind(l);
            }
            self.masm.go_to(trace.backtrack);
            return Ok(());
        }
        if !trace.is_trivial() {
            return self.flush(trace, id, FlushMode::Success);
        }
        if !self.label_is_bound(id) {
            let l = self.label(id);
            self.masm.bind(l);
        }
        self.masm.succeed();
        Ok(())
    }

    /// V8 `ActionNode::Emit`.
    fn emit_action(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        if let Some(special) = trace.special_loop
            && let SpecialLoopKind::ExactCounted {
                increment_node,
                register,
                count,
                step,
            } = special.kind
            && id == increment_node
        {
            debug_assert_eq!(trace.cp_offset, step);
            debug_assert!(!trace.has_any_actions());
            self.masm.advance_register(register, 1);
            self.masm.advance_current_position(step);
            self.masm
                .if_register_lt(register, count, Some(special.loop_top));
            return Ok(());
        }
        if self.limit_versions(id, trace)? == Limit::Done {
            return Ok(());
        }
        self.deeper(|e| e.emit_action_body(id, trace))
    }

    fn emit_action_body(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        let NodeKind::Action(a) = self.program.node(id).kind else {
            unreachable!("an action")
        };
        let on_success = a.on_success;
        match a.action {
            // Deferred: recorded in the trace, no code now (and no undo if we backtrack).
            Action::StorePosition { .. }
            | Action::RestorePosition { .. }
            | Action::IncrementRegister { .. }
            | Action::SetRegisterForLoop { .. }
            | Action::ClearCaptures { .. } => {
                // V8 `add_action`. No trace lives longer than the call that made it, so the action needs
                // no memory but this frame.
                let deferred = Deferred {
                    action: a.action,
                    cp_offset: trace.cp_offset,
                    next: trace.actions,
                };
                let mut new_trace = Trace {
                    actions: Some(&deferred),
                    ..trace.clone()
                };
                self.emit(on_success, &mut new_trace)
            }
            Action::EatsAtLeast { .. } => self.emit(on_success, trace),
            Action::BeginPositiveSubmatch {
                stack_pointer_register,
                position_register,
                ..
            }
            | Action::BeginNegativeSubmatch {
                stack_pointer_register,
                position_register,
            } => {
                if !trace.is_trivial() {
                    // Flush, then the generic copy of this node.
                    return self.flush(trace, id, FlushMode::Full);
                }
                self.masm
                    .write_current_position_to_register(position_register, 0);
                self.masm
                    .write_stack_pointer_to_register(stack_pointer_register);
                self.emit(on_success, trace)
            }
            Action::EmptyMatchCheck {
                start_register,
                repetition_register,
                repetition_limit,
            } => {
                let has_minimum = repetition_register.is_some();
                let stored = trace.stored_position(start_register);
                match stored {
                    // No advance since the loop start and no minimum: backtrack now.
                    Some(pos) if !has_minimum && pos == trace.cp_offset => {
                        self.masm.go_to(trace.backtrack);
                        Ok(())
                    }
                    // An advance: the body was not empty.
                    Some(pos) if pos < trace.cp_offset => self.emit(on_success, trace),
                    _ if !trace.is_trivial() => self.flush(trace, id, FlushMode::Full),
                    _ => {
                        let skip_empty_check = self.masm.new_label();
                        if let Some(rep) = repetition_register {
                            // Below the minimum count: no empty check.
                            self.masm.if_register_lt(
                                rep,
                                repetition_limit as i32,
                                Some(skip_empty_check),
                            );
                        }
                        // An empty match fails here.
                        self.masm
                            .if_register_eq_pos(start_register, trace.backtrack);
                        self.masm.bind(skip_empty_check);
                        self.emit(on_success, trace)
                    }
                }
            }
            Action::PositiveSubmatchSuccess {
                stack_pointer_register,
                position_register,
                clear_register_count,
                clear_register_from,
            } => {
                if !trace.is_trivial() {
                    return self.flush(trace, id, FlushMode::Success);
                }
                self.masm
                    .read_current_position_from_register(position_register);
                self.masm
                    .read_stack_pointer_from_register(stack_pointer_register);
                if clear_register_count == 0 {
                    return self.emit(on_success, trace);
                }
                // The rest fails: clear the captures of the look-ahead, then backtrack.
                let clear_registers_backtrack = self.masm.new_label();
                let mut new_trace = trace.clone();
                new_trace.backtrack = Some(clear_registers_backtrack);
                self.emit(on_success, &mut new_trace)?;
                self.masm.bind(clear_registers_backtrack);
                self.masm.clear_registers(
                    clear_register_from,
                    clear_register_from + clear_register_count - 1,
                );
                debug_assert!(trace.backtrack.is_none());
                self.masm.backtrack();
                Ok(())
            }
        }
    }

    /// V8 `UnanchoredAdvanceNode::Emit`.
    fn emit_unanchored_advance(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        if !trace.is_trivial() {
            return self.flush(trace, id, FlushMode::Full);
        }
        let node = self.program.node(id);
        let NodeKind::UnanchoredAdvance { on_success } = node.kind else {
            unreachable!("an unanchored advance")
        };
        self.masm
            .unanchored_advance(node.flags.either_unicode(), trace.backtrack);
        let mut successor_trace = trace.clone();
        successor_trace.invalidate_current_character();
        successor_trace.at_start = TriBool::False;
        self.emit(on_success, &mut successor_trace)
    }

    /// V8 `BackReferenceNode::Emit`.
    fn emit_back_reference(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        if !trace.is_trivial() {
            return self.flush(trace, id, FlushMode::Full);
        }
        if self.limit_versions(id, trace)? == Limit::Done {
            return Ok(());
        }
        self.deeper(|e| {
            let node = e.program.node(id);
            let NodeKind::BackReference(b) = node.kind else {
                unreachable!("a back reference")
            };
            debug_assert_eq!(b.start_register + 1, b.end_register);
            if node.flags.ignore_case() {
                e.masm.check_not_back_reference_ignore_case(
                    b.start_register,
                    b.read_backward,
                    node.flags.either_unicode(),
                    trace.backtrack,
                );
            } else {
                e.masm
                    .check_not_back_reference(b.start_register, b.read_backward, trace.backtrack);
            }
            // A backward reference may end at the start.
            if b.read_backward {
                trace.at_start = TriBool::Unknown;
            }
            // The reference may not end inside a surrogate pair.
            if node.flags.either_unicode() && !e.program.one_byte() {
                e.masm
                    .check_not_in_surrogate_pair(trace.cp_offset, trace.backtrack);
            }
            e.emit(b.on_success, trace)
        })
    }

    /// V8 `AssertionNode::Emit`.
    fn emit_assertion(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        let NodeKind::Assertion(a) = self.program.node(id).kind else {
            unreachable!("an assertion")
        };
        match a.kind {
            AssertionKind::AtEnd => {
                let ok = self.masm.new_label();
                self.masm.check_position(trace.cp_offset, Some(ok));
                self.masm.go_to(trace.backtrack);
                self.masm.bind(ok);
            }
            AssertionKind::AtStart => match trace.at_start {
                TriBool::False => {
                    self.masm.go_to(trace.backtrack);
                    return Ok(());
                }
                TriBool::Unknown => {
                    self.masm
                        .check_not_at_start(trace.cp_offset, trace.backtrack);
                    let mut at_start_trace = trace.clone();
                    at_start_trace.at_start = TriBool::True;
                    return self.emit(a.on_success, &mut at_start_trace);
                }
                TriBool::True => {}
            },
            AssertionKind::AfterNewline => return self.emit_hat(a.on_success, trace),
            AssertionKind::AtBoundary | AssertionKind::AtNonBoundary => {
                return self.emit_boundary_check(id, trace);
            }
        }
        self.emit(a.on_success, trace)
    }

    /// V8 `EmitHat`: `^` with `m` (the start, or a line terminator before).
    fn emit_hat(&mut self, on_success: NodeId, trace: &Trace<'_>) -> EmitResult {
        // The previous character goes into the current character register.
        let mut new_trace = trace.clone();
        new_trace.invalidate_current_character();
        // An offset above 0 follows a match of width > 0: not at or before the start.
        let may_be_at_or_before_start = new_trace.cp_offset <= 0;
        let ok = self.masm.new_label();
        if may_be_at_or_before_start {
            // The start counts as a newline.
            self.masm.check_at_start(new_trace.cp_offset, Some(ok));
        }
        // V8 passes this value as the bounds-check flag.
        let can_skip_bounds_check = !may_be_at_or_before_start;
        self.masm.load_current_character(
            new_trace.cp_offset - 1,
            new_trace.backtrack,
            can_skip_bounds_check,
            1,
            None,
        );
        self.masm
            .check_special_class_ranges(StandardCharacterSet::LineTerminator, new_trace.backtrack);
        self.masm.bind(ok);
        self.emit(on_success, &mut new_trace)
    }

    /// V8 `EmitWordCheck`: `[0-9A-Z_a-z]`.
    fn emit_word_check(&mut self, word: Target, non_word: Target, fall_through_on_word: bool) {
        let set = if fall_through_on_word {
            StandardCharacterSet::Word
        } else {
            StandardCharacterSet::NotWord
        };
        let target = if fall_through_on_word { non_word } else { word };
        self.masm.check_special_class_ranges(set, target);
    }

    /// V8 `AssertionNode::EmitBoundaryCheck`: `\b` and `\B`.
    fn emit_boundary_check(&mut self, id: NodeId, trace: &Trace<'_>) -> EmitResult {
        let program = self.program;
        let NodeKind::Assertion(a) = program.node(id).kind else {
            unreachable!("an assertion")
        };
        let not_at_start = trace.at_start == TriBool::False;
        // What can follow: maybe the next character is known to be a word character or not.
        let mut next_is_word_character = TriBool::Unknown;
        let eats = MAX_LOOKAHEAD_FOR_BOYER_MOORE.min(program.eats_at_least(id, not_at_start));
        if eats >= 1 {
            let mut bm = BoyerMooreLookahead::new(eats as usize, program.one_byte(), self.arena);
            program.fill_in_bm_info(id, 0, RECURSION_BUDGET, &mut bm, not_at_start);
            if bm.at(0).is_non_word() {
                next_is_word_character = TriBool::False;
            }
            if bm.at(0).is_word() {
                next_is_word_character = TriBool::True;
            }
        }
        let at_boundary = a.kind == AssertionKind::AtBoundary;
        let (word_side, non_word_side) = if at_boundary {
            (IfPrevious::IsWord, IfPrevious::IsNonWord)
        } else {
            (IfPrevious::IsNonWord, IfPrevious::IsWord)
        };
        match next_is_word_character {
            TriBool::Unknown => {
                let before_non_word = self.masm.new_label();
                let before_word = self.masm.new_label();
                if trace.characters_preloaded != 1 {
                    self.masm.load_current_character(
                        trace.cp_offset,
                        Some(before_non_word),
                        true,
                        1,
                        None,
                    );
                }
                // Fall through on a non-word character.
                self.emit_word_check(Some(before_word), Some(before_non_word), false);
                // The next character is not a word character.
                self.masm.bind(before_non_word);
                let ok = self.masm.new_label();
                self.backtrack_if_previous(a.on_success, trace, non_word_side)?;
                self.masm.go_to(Some(ok));
                self.masm.bind(before_word);
                self.backtrack_if_previous(a.on_success, trace, word_side)?;
                self.masm.bind(ok);
                Ok(())
            }
            TriBool::True => self.backtrack_if_previous(a.on_success, trace, word_side),
            TriBool::False => self.backtrack_if_previous(a.on_success, trace, non_word_side),
        }
    }

    /// V8 `AssertionNode::BacktrackIfPrevious`.
    fn backtrack_if_previous(
        &mut self,
        on_success: NodeId,
        trace: &Trace<'_>,
        backtrack_if_previous: IfPrevious,
    ) -> EmitResult {
        let mut new_trace = trace.clone();
        new_trace.invalidate_current_character();
        let fall_through = self.masm.new_label();
        let (non_word, word) = if backtrack_if_previous == IfPrevious::IsNonWord {
            (new_trace.backtrack, Some(fall_through))
        } else {
            (Some(fall_through), new_trace.backtrack)
        };
        // An offset above 0 follows a match of width > 0: not at or before the start.
        let may_be_at_or_before_start = new_trace.cp_offset <= 0;
        if may_be_at_or_before_start {
            // The start counts as a non-word character.
            self.masm.check_at_start(new_trace.cp_offset, non_word);
        }
        // V8 passes this value as the bounds-check flag.
        let can_skip_bounds_check = !may_be_at_or_before_start;
        self.masm.load_current_character(
            new_trace.cp_offset - 1,
            non_word,
            can_skip_bounds_check,
            1,
            None,
        );
        self.emit_word_check(
            word,
            non_word,
            backtrack_if_previous == IfPrevious::IsNonWord,
        );
        self.masm.bind(fall_through);
        self.emit(on_success, &mut new_trace)
    }

    // ---- text ------------------------------------------------------------------------------

    /// V8 `TextNode::Emit`: the elements in passes (cheap checks first), each pass from right
    /// to left so one bounds check covers the node.
    fn emit_text(&mut self, id: NodeId, trace: &mut Trace<'_>) -> EmitResult {
        if self.limit_versions(id, trace)? == Limit::Done {
            return Ok(());
        }
        let program = self.program;
        let node = program.node(id);
        let NodeKind::Text(t) = &node.kind else {
            unreachable!("a text node")
        };
        let length = t.length() as i32;
        let max_offset = if t.read_backward {
            trace.cp_offset - length
        } else {
            trace.cp_offset + length
        };
        if !(MIN_CP_OFFSET..=MAX_CP_OFFSET).contains(&max_offset) {
            return Err(TooBig);
        }
        if program.one_byte() {
            let mut dummy = 0;
            self.text_emit_pass(
                t,
                node.flags,
                TextPass::NonLatin1,
                false,
                trace,
                false,
                &mut dummy,
            );
        }
        let mut first_elt_done = false;
        let mut bound_checked_to = trace.cp_offset - CP_OFFSET_SLACK + trace.bound_checked_up_to;
        // A preloaded character is checked first, so it is not loaded again.
        for twice in 0..2 {
            let is_preloaded_pass = twice == 0;
            if is_preloaded_pass && trace.characters_preloaded != 1 {
                continue;
            }
            if node.flags.ignore_case() {
                self.text_emit_pass(
                    t,
                    node.flags,
                    TextPass::NonLetterCharacter,
                    is_preloaded_pass,
                    trace,
                    first_elt_done,
                    &mut bound_checked_to,
                );
                self.text_emit_pass(
                    t,
                    node.flags,
                    TextPass::CaseCharacter,
                    is_preloaded_pass,
                    trace,
                    first_elt_done,
                    &mut bound_checked_to,
                );
            } else {
                self.text_emit_pass(
                    t,
                    node.flags,
                    TextPass::SimpleCharacter,
                    is_preloaded_pass,
                    trace,
                    first_elt_done,
                    &mut bound_checked_to,
                );
            }
            self.text_emit_pass(
                t,
                node.flags,
                TextPass::CharacterClass,
                is_preloaded_pass,
                trace,
                first_elt_done,
                &mut bound_checked_to,
            );
            first_elt_done = true;
        }
        let mut successor_trace = trace.clone();
        // A backward read may end at the start.
        successor_trace.advance_current_position_in_trace(if t.read_backward {
            -length
        } else {
            length
        })?;
        successor_trace.at_start = if t.read_backward {
            TriBool::Unknown
        } else {
            TriBool::False
        };
        let on_success = t.on_success;
        self.deeper(|e| e.emit(on_success, &mut successor_trace))
    }

    /// V8 `TextNode::TextEmitPass`.
    fn text_emit_pass(
        &mut self,
        t: &TextNode,
        flags: Flags,
        pass: TextPass,
        preloaded: bool,
        trace: &Trace<'_>,
        first_element_checked: bool,
        checked_up_to: &mut i32,
    ) {
        let program = self.program;
        let one_byte = program.one_byte();
        let backtrack = trace.backtrack;
        let quick_check = &trace.quick_check_performed;
        let determined_already = |offset: u32| {
            (offset as usize) < quick_check.characters()
                && quick_check.position(offset as usize).determines_perfectly
        };
        let backward_offset = if t.read_backward {
            -(t.length() as i32)
        } else {
            0
        };
        let count = t.elements.len();
        let first = if preloaded { 0 } else { count - 1 };
        for i in (0..=first).rev() {
            let elm = &t.elements[i];
            let cp_offset = trace.cp_offset + elm.cp_offset as i32 + backward_offset;
            match &elm.kind {
                TextElementKind::Atom(quarks) => {
                    let first_j = if preloaded { 0 } else { quarks.len() - 1 };
                    for j in (0..=first_j).rev() {
                        if first_element_checked && i == 0 && j == 0 {
                            continue;
                        }
                        if determined_already(elm.cp_offset + j as u32) {
                            continue;
                        }
                        let quark = quarks[j];
                        let at = cp_offset + j as i32;
                        let needs_bounds_check = *checked_up_to < at || t.read_backward;
                        let mut bounds_checked = false;
                        match pass {
                            TextPass::NonLatin1 => {
                                debug_assert!(one_byte);
                                let cannot_match = if flags.ignore_case() {
                                    // No case variant in Latin-1.
                                    program.case_independent_letters(quark, flags).is_empty()
                                } else {
                                    quark > 0xff
                                };
                                if cannot_match {
                                    self.masm.go_to(backtrack);
                                    return;
                                }
                            }
                            TextPass::NonLetterCharacter => {
                                bounds_checked = self.emit_atom_non_letter(
                                    quark,
                                    flags,
                                    backtrack,
                                    at,
                                    needs_bounds_check,
                                    preloaded,
                                );
                            }
                            TextPass::SimpleCharacter => {
                                bounds_checked = self.emit_simple_character(
                                    quark,
                                    backtrack,
                                    at,
                                    needs_bounds_check,
                                    preloaded,
                                );
                            }
                            TextPass::CaseCharacter => {
                                bounds_checked = self.emit_atom_letter(
                                    quark,
                                    flags,
                                    backtrack,
                                    at,
                                    needs_bounds_check,
                                    preloaded,
                                );
                            }
                            TextPass::CharacterClass => {}
                        }
                        if bounds_checked {
                            *checked_up_to = (*checked_up_to).max(at);
                        }
                    }
                }
                TextElementKind::Class(cr) => {
                    if pass != TextPass::CharacterClass {
                        continue;
                    }
                    if first_element_checked && i == 0 {
                        continue;
                    }
                    if determined_already(elm.cp_offset) {
                        continue;
                    }
                    let bounds_check = *checked_up_to < cp_offset || t.read_backward;
                    let known = ((elm.cp_offset as usize) < quick_check.characters())
                        .then(|| quick_check.position(elm.cp_offset as usize));
                    class::emit_class_ranges(
                        &mut *self.masm,
                        cr,
                        flags,
                        one_byte,
                        backtrack,
                        cp_offset,
                        bounds_check,
                        preloaded,
                        known,
                        self.arena,
                    );
                    *checked_up_to = (*checked_up_to).max(cp_offset);
                }
            }
        }
    }

    /// V8 `TextNode::EmitSimpleCharacter`.
    fn emit_simple_character(
        &mut self,
        c: u16,
        on_failure: Target,
        cp_offset: i32,
        check: bool,
        preloaded: bool,
    ) -> bool {
        let mut bound_checked = false;
        if !preloaded {
            self.masm
                .load_current_character(cp_offset, on_failure, check, 1, None);
            bound_checked = true;
        }
        self.masm.check_not_character(u32::from(c), on_failure);
        bound_checked
    }

    /// V8 `TextNode::EmitAtomNonLetter`: a character with no case variant (`i` only).
    fn emit_atom_non_letter(
        &mut self,
        c: u16,
        flags: Flags,
        on_failure: Target,
        cp_offset: i32,
        check: bool,
        preloaded: bool,
    ) -> bool {
        let letters = self.program.case_independent_letters(c, flags);
        if letters.is_empty() {
            // A one-byte subject and no Latin-1 variant: the one-byte pass handled it.
            assert!(self.program.one_byte());
            return false;
        }
        let mut checked = false;
        // More than one variant: a later pass.
        if letters.len() == 1 {
            if !preloaded {
                self.masm
                    .load_current_character(cp_offset, on_failure, check, 1, None);
                checked = check;
            }
            self.masm
                .check_not_character(u32::from(letters[0]), on_failure);
        }
        checked
    }

    /// V8 `TextNode::EmitAtomLetter`: a character with case variants (`i` only).
    fn emit_atom_letter(
        &mut self,
        c: u16,
        flags: Flags,
        on_failure: Target,
        cp_offset: i32,
        check: bool,
        preloaded: bool,
    ) -> bool {
        let letters = self.program.case_independent_letters(c, flags);
        // 0 and 1 variants: earlier passes.
        if letters.len() <= 1 {
            return false;
        }
        if !preloaded {
            self.masm
                .load_current_character(cp_offset, on_failure, check, 1, None);
        }
        let ok = self.masm.new_label();
        if letters.len() == 2 {
            if !short_cut_emit_character_pair(
                &mut *self.masm,
                self.program.one_byte(),
                letters[0],
                letters[1],
                on_failure,
            ) {
                self.masm.check_character(u32::from(letters[0]), Some(ok));
                self.masm
                    .check_not_character(u32::from(letters[1]), on_failure);
                self.masm.bind(ok);
            }
        } else {
            // V8 has 3 or 4 variants here: the 4th first, then the 1st and 2nd, then not the
            // 3rd.
            let (last, rest) = if letters.len() == 4 {
                self.masm.check_character(u32::from(letters[3]), Some(ok));
                (letters[2], &letters[..2])
            } else {
                let (last, rest) = letters.split_last().expect("3 or more variants");
                (*last, rest)
            };
            for &l in rest {
                self.masm.check_character(u32::from(l), Some(ok));
            }
            self.masm.check_not_character(u32::from(last), on_failure);
            self.masm.bind(ok);
        }
        true
    }
}

/// How [`Program::assemble`] makes the bytecode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssembleOptions {
    /// Run the peephole pass (V8 `--regexp-peephole-optimization`, on by default).
    pub peephole: bool,
    /// V8 `SetCurrentPositionFromEnd(max_length)`: a pattern anchored at the end and not at
    /// the start, not sticky, with a longest match under 1024 code units, starts its search
    /// `max_length` units before the end (V8 decides it from the tree in `regexp.cc`; the
    /// caller gives it here).
    pub position_from_end: Option<i32>,
}

impl Default for AssembleOptions {
    fn default() -> AssembleOptions {
        AssembleOptions {
            peephole: true,
            position_from_end: None,
        }
    }
}

impl<'a> Program<'a> {
    /// The bytecode of the program (V8 `Compiler::Assemble` with a `BytecodeGenerator`,
    /// then `GetCode`). `frequencies` drives the Boyer-Moore skip of the search loop (V8
    /// counts the sample subject; [`FrequencyCollator::default`] is V8 with no sample).
    ///
    /// # Errors
    ///
    /// [`Error::TooLarge`] when a position offset does not fit the bytecode (V8
    /// `RegExpTooBig`).
    pub fn assemble(
        &self,
        frequencies: &FrequencyCollator,
        options: AssembleOptions,
    ) -> Result<Code<'a>, Error> {
        let mut generator =
            BytecodeGenerator::with_node_hint(self.one_byte(), self.nodes.len(), self.arena);
        if let Some(by) = options.position_from_end {
            generator.set_current_position_from_end(by);
        }
        self.assemble_into(&mut generator, frequencies)?;
        Ok(generator.finish(
            self.register_count(),
            self.capture_count(),
            options.peephole,
        ))
    }

    /// Runs the code generator into any backend (V8 `Compiler::Assemble` up to `GetCode`).
    ///
    /// # Errors
    ///
    /// As [`Program::assemble`].
    pub fn assemble_into(
        &self,
        masm: &mut dyn MacroAssembler,
        frequencies: &FrequencyCollator,
    ) -> Result<(), Error> {
        Emitter::new(self, masm, frequencies)
            .assemble()
            .map_err(|TooBig| Error::TooLarge)
    }
}

/// V8 `ShortCutEmitCharacterPair`: two case variants that differ in one bit, or by a power of
/// two, take one masked compare.
fn short_cut_emit_character_pair(
    masm: &mut dyn MacroAssembler,
    one_byte: bool,
    c1: u16,
    c2: u16,
    on_failure: Target,
) -> bool {
    let char_mask = if one_byte { 0xff } else { 0xffff };
    let exor = c1 ^ c2;
    debug_assert!(c2 > c1);
    // One bit set in exor: they differ in one bit.
    if exor & exor.wrapping_sub(1) == 0 {
        let mask = char_mask ^ u32::from(exor);
        masm.check_not_character_after_and(u32::from(c1), mask, on_failure);
        return true;
    }
    let diff = c2 - c1;
    if diff & diff.wrapping_sub(1) == 0 && c1 >= diff {
        // Subtract the difference, then the masked compare.
        let mask = (char_mask ^ u32::from(diff)) as u16;
        masm.check_not_character_after_minus_and(c1 - diff, diff, mask, on_failure);
        return true;
    }
    false
}
