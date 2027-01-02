//! The second code of a function (T2): what a tier manager that has code for a function already, or that
//! makes optimized code at once, asks of the VM. The manager owns the memory and the policy (`ep9_tier`,
//! `t2.rs`); this file reads the facts, and changes the slot.
//!
//! ```text
//! T0 ──T1 code──> Installed ──TierCx::register_opt, commit──> Installed, the slot has T2 code
//!                    ^                                             │  a check fails: RuntimeTable entry 33
//!                    │                                             v
//!                    │                                        TierHooks::on_invalidate
//!                    ├──TierCx::restore: the T1 code again─────────┤
//!                    └──TierCx::register_opt: other T2 code────────┤
//! T0 <──TierCx::to_t0: no code that is still there─────────────────┘
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | O1 | Only the slot changes. The code that lost the slot stays in the registry and in memory, with its deopt records: a frame can still run it, and it still leaves by them. A round (`end.rs`) takes it out when nothing names it |
//! | O2 | Optimized code has the kind `Baseline` in the slot and in the registry: a call enters it as T1 code, by its form |
//! | O3 | The deopt records are there before the slot (R4): the first run can leave |
//! | O4 | [`TierCx::restore`] takes only code that is still in the registry, and of this function |
//! | O6 | Baseline code of a unit is the code before the T2 code as T1 code is, and it keeps its kind, `AotBaseline`. Optimized code of a unit never comes here: `unit_hot.rs` counts its exits |
//! | O5 | Code for a frame that is in a loop has no slot ([`Registered::keep`]): only [`TierCx::go_on_at`] and `TierHooks::on_osr` name it. A round ends it as code that lost its slot |
//!
//! A loop that polls and goes on in other code of its function (form T):
//!
//! ```text
//! T1 text ──poll_loop──> the sample: go_on_at(R) ──> 0, as for a throw ──> unwind: nothing pending, `moved` ──┐
//! T0 ──its poll──> the sample: go_on_at(R) ──> loop_entry ────────────────────────────────────────────────────┤
//!                                                              cx.table[*R] = resume_site ──> behind R <───────┘
//! ```

use core::cell::Cell;
use core::ops::Range;

use ep9_facts::FactSnapshot;

pub use crate::facts_export::live::{
    ARRAY_NEXT, CellRoots, LiveAccess, LiveCells, LiveNew, LiveRow, LiveRows, LiveTarget, TargetIs,
};

use super::{
    CodeForm, FunctionRef, InstallError, InstallRefused, Registered, TierCx, TierState, TierWord,
    breakpoint, set_word,
};
use crate::deopt::CodeMeta;
use crate::dispatch::{CodeEntry, CodeRegistry as _, DispatchKind, FORM_THREADED};
use crate::runtime::Runtime;
use crate::unit::FunctionInfo;

/// The code that a slot had ([`TierCx::slot`]): what [`TierCx::restore`] puts back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotCode {
    kind: DispatchKind,
    start: usize,
    form: CodeForm,
}

impl SlotCode {
    /// The address of the first byte of the code.
    pub fn start(&self) -> usize {
        self.start
    }
}

impl<'t> FunctionRef<'t> {
    pub(crate) fn info(self) -> &'t FunctionInfo {
        self.fi
    }

    /// The kind of each of its feedback slots.
    pub fn slot_kinds(self) -> &'t [ep9_bytecode::FeedbackSlotKind] {
        self.fi.loaded_unit().map_or(&[], |u| {
            let f = u.unit.functions.get(self.fi.function_id as usize);
            f.map_or(&[], |f| &f.feedback_slots[..])
        })
    }
}

impl Registered<'_> {
    /// The last step for code with no slot (rule O5): the registry and the deopt records have it, and the
    /// calls of the function go where they went.
    pub fn keep(mut self) -> CodeEntry {
        self.live = None;
        set_word(self.rt, self.fi, self.word);
        self.pending.set(0);
        self.entry
    }
}

/// The bit of the slot argument of `poll_loop` that optimized text sets ([`crate::layout::POLL_OPTIMIZED`]).
const OPTIMIZED: u64 = crate::layout::POLL_OPTIMIZED;

/// The slot argument `slot` of a loop poll of text: the slot.
pub(crate) fn text_polls(rt: &Runtime, slot: u64) -> u64 {
    rt.look.optimized.set(slot & OPTIMIZED != 0);
    rt.look.text.set(true);
    slot & !OPTIMIZED
}

/// A loop poll of text in the frame `fp` gave `r`. If the tier manager said where the loop goes on, the text
/// leaves for it as for a throw, and [`moved`] knows that there is none.
#[inline(always)]
pub(crate) fn after_text_poll(cx: &mut crate::interp::Cx, fp: *mut u64, r: u64) -> u64 {
    let look = &cx.rt().look;
    look.optimized.set(false);
    look.text.set(false);
    let to = look.go_on.take();
    if to == 0 || r == 0 {
        return r;
    }
    look.moved.set(fp.addr());
    cx.out_pc = core::ptr::with_exposed_provenance(to);
    cx.out_fp = fp;
    cx.tier.out_acc = crate::frame::UNDEFINED;
    0
}

/// The unwind entry with no exception: the accumulator of the state in `Cx::out_*`, if [`after_text_poll`]
/// made it for the frame `fp`. Nothing ran since.
#[cold]
#[inline(never)]
pub(crate) fn moved(cx: &crate::interp::Cx, fp: *mut u64) -> Option<u64> {
    let was = cx.rt().look.moved.replace(0);
    (was == fp.addr() && cx.out_fp == fp).then_some(cx.tier.out_acc)
}

impl<'t> TierCx<'t> {
    /// True if the sample is a loop poll of optimized code.
    pub fn in_optimized(&self) -> bool {
        self.rt.look.optimized.get()
    }

    /// True if the sample is a loop poll of text: of T1 code or of optimized code. T0 leaves few records of the
    /// types in the feedback mode `window`; a step of T1 text leaves each one that is new.
    pub fn in_text(&self) -> bool {
        self.rt.look.text.get()
    }

    /// The header of the loop of `f` whose poll this sample is, if it is one: the frame is one of `f`.
    pub fn loop_header(&self, f: FunctionRef<'_>) -> Option<u32> {
        let at = ep9_bytecode::decode_at(f.bytecode(), self.offset).ok()?;
        let frame = self.rt.stack().fp();
        let its =
            frame.addr() == self.frame && core::ptr::eq(crate::error::FrameRef(frame).info(), f.fi);
        (its && at.opcode == ep9_bytecode::Opcode::JumpLoop)
            .then(|| at.jump_target())
            .flatten()
    }

    /// True if the code that starts at `start` is there, and of `f`.
    pub fn has_code(&self, f: FunctionRef<'_>, start: usize) -> bool {
        let known = self.rt.registry.borrow().lookup(start);
        known.is_some_and(|e| e.start == start && e.function == f.id())
    }

    /// The loop whose poll this sample is goes on at the marker `at` of code of its function, in form T.
    ///
    /// # Safety
    /// `at` is a resume marker (0xFB) in text of the function of the frame, with the contract of
    /// [`TierCx::register_form`] for such a place, that goes on at the header of the loop with the frame as it
    /// is.
    pub unsafe fn go_on_at(&mut self, at: usize) {
        self.rt.look.go_on.set(at);
    }

    pub(crate) fn runtime(&self) -> &'t Runtime {
        self.rt
    }

    /// The facts of the feedback vector of `f`, for a compile in this isolate; `None` for a function of no unit.
    pub fn facts(&self, f: FunctionRef<'_>) -> Option<FactSnapshot> {
        crate::facts_export::function_snapshot(self.rt, f.fi)
    }

    /// The feedback slots of `f` whose check failed in one of its codes, sorted, each with the count of its
    /// speculation exits in all of them.
    pub fn exited_slots(&self, f: FunctionRef<'_>) -> Vec<(u32, u64)> {
        let mut counts = std::collections::BTreeMap::<u32, u64>::new();
        for ((_, slot), site) in self.rt.deopt.exit_sites(f.id()) {
            if let (Some(slot), n @ 1..) = (slot, site.exits[0]) {
                *counts.entry(slot).or_default() += n;
            }
        }
        counts.into_iter().collect()
    }

    /// How often the code that starts at `start` left by one of its records.
    pub fn exits(&self, start: usize) -> u64 {
        let counts = self.rt.deopt.counters(start).unwrap_or_default();
        counts.iter().fold(0, |a, &n| a.saturating_add(n))
    }

    /// The function of the code `code`, as long as the registry has it.
    pub fn function_of(&self, code: &CodeEntry) -> Option<FunctionRef<'t>> {
        let known = self.rt.registry.borrow().lookup(code.start);
        if known != Some(*code) || code.kind != DispatchKind::Baseline {
            return None;
        }
        // SAFETY: an entry of the kind Baseline has the address of a live FunctionInfo of a unit of this
        // isolate (`native::register_code`, `register_opt`). Units are boxed and never freed while the isolate
        // lives.
        let fi = unsafe { &*core::ptr::with_exposed_provenance::<FunctionInfo>(code.function) };
        Some(FunctionRef::of(fi))
    }

    /// The code in the slot of `f`, of the JIT or of its unit; `None` if it runs its bytecode.
    pub fn slot(&self, f: FunctionRef<'_>) -> Option<SlotCode> {
        let slot = &f.fi.slot;
        let machine =
            |k: &DispatchKind| matches!(k, DispatchKind::Baseline | DispatchKind::AotBaseline);
        slot.kind().filter(machine).map(|kind| SlotCode {
            kind,
            start: slot.entry(),
            form: if slot.form() == FORM_THREADED {
                CodeForm::Threaded
            } else {
                CodeForm::Nested
            },
        })
    }

    /// Step 1 of an install of optimized code for `f`, which can have code already: the checks of
    /// [`TierCx::register`], but for that one, the deopt records in `deopt` (the H29 bytes), the registry entry,
    /// and the tier word says `Installed`. [`Registered::commit`] writes the slot, last; a drop with no commit
    /// takes the rest back. A refusal changes nothing.
    ///
    /// # Safety
    /// As [`TierCx::register_form`]. And each exit of the code calls RuntimeTable entry 33 with an offset that
    /// `deopt` has a record for, and the values of that record are where it says.
    pub unsafe fn register_opt<'r>(
        &mut self,
        f: FunctionRef<'r>,
        form: CodeForm,
        code: Range<usize>,
        deopt: &[u8],
    ) -> Result<Registered<'r>, InstallRefused>
    where
        't: 'r,
    {
        let fi = f.fi;
        if breakpoint(fi) {
            return Err(InstallRefused::Breakpoint);
        }
        if fi.feedback.get().is_null() {
            return Err(InstallRefused::NoVector);
        }
        if self.pending.get() != 0 {
            return Err(InstallRefused::Install(InstallError::AlreadyNative));
        }
        if fi.host.is_some() || !fi.is_bytecode() || fi.code.is_null() {
            return Err(InstallRefused::Install(InstallError::NotBytecode));
        }
        if fi.is_generator() || fi.is_async_generator() {
            return Err(InstallRefused::Install(InstallError::Generator));
        }
        let len = code.end.saturating_sub(code.start);
        let starts: Vec<u32> = f.instructions().map(|i| i.offset).collect();
        let meta = CodeMeta::read(len, f.id(), deopt, |o| starts.binary_search(&o).is_ok());
        let meta = meta.map_err(|e| {
            debug_assert!(false, "deopt bytes: {e}");
            InstallRefused::Deopt
        })?;
        let entry = CodeEntry {
            kind: DispatchKind::Baseline,
            start: code.start,
            len,
            function: f.id(),
        };
        let r = self.rt.registry.borrow_mut().register(entry);
        r.map_err(|e| InstallRefused::Install(InstallError::Registry(e)))?;
        self.rt.deopt.insert(code.start, meta);
        let word = fi.tier.get();
        set_word(
            self.rt,
            fi,
            TierWord(word).with_state(TierState::Installed).0,
        );
        self.pending.set(f.id());
        Ok(Registered {
            rt: self.rt,
            fi,
            entry,
            word,
            live: Some(form),
            pending: self.pending,
        })
    }

    /// Puts the code `old` back into the slot of `f`: its calls enter it from now on. False, and nothing
    /// changes, if that code is gone (rule O4) or a breakpoint needs T0.
    pub fn restore(&mut self, f: FunctionRef<'_>, old: SlotCode) -> bool {
        let known = self.rt.registry.borrow().lookup(old.start);
        let is_its =
            |e: CodeEntry| e.start == old.start && e.function == f.id() && e.kind == old.kind;
        if !known.is_some_and(is_its) || breakpoint(f.fi) {
            return false;
        }
        f.fi.install(old.kind, old.start, old.form.byte());
        true
    }

    /// `f` runs its bytecode again, and it is Idle with no hotness. Its code stays where it is (rule O1).
    pub fn to_t0(&mut self, f: FunctionRef<'_>) {
        f.fi.install_bytecode();
        set_word(self.rt, f.fi, 0);
    }
}

/// True if the code that starts at `start` is one of a unit.
pub(crate) fn is_unit_code(rt: &Runtime, start: usize) -> bool {
    let known = rt.registry.borrow().lookup(start);
    known.is_some_and(|e| e.kind == DispatchKind::AotBaseline)
}

/// The code of `fi` that starts at `start` left by one of its records, and its frame is right again: the tier
/// manager hears of it ([`super::TierHooks::on_invalidate`]). No GC point.
#[cold]
#[inline(never)]
pub(crate) fn exited(rt: &Runtime, fi: &FunctionInfo, start: usize) {
    let Some(table) = rt.exec.get().tier_table() else {
        return;
    };
    let Some(code) = rt.registry.borrow().lookup(start) else {
        return;
    };
    // No code is made while a debugger is connected (`debug/park.rs`).
    if crate::debug::connected(rt) {
        return;
    }
    let fp = rt.stack().fp();
    let mut state = rt.tier_state.take();
    let pending = Cell::new(0);
    let mut cx = TierCx {
        rt,
        frame: fp.addr(),
        offset: crate::error::FrameRef(fp).saved_offset(),
        state: &mut state,
        pending: &pending,
        yes: false,
        mark: fi.records.get(),
    };
    (table.on_invalidate)(&mut cx, code);
    rt.tier_state.set(state);
}

impl super::Look {
    /// The isolate gets one more realm (`t1_call::more_realms`).
    pub(crate) fn more_realms(&self) {
        self.realms.set(true);
    }

    /// True if the isolate has, or had, more than 1 realm.
    pub(crate) fn has_realms(&self) -> bool {
        self.realms.get()
    }

    /// The units to the next poll when each unit polls (`TierStart::EachUnit`). A poll of Rust code
    /// (`rust`: no frame) is no sample. The first 1,024 in a row take 1 unit each, so that the bytecode
    /// behind a short builtin is sampled at once; then the steps grow, or a walk over the holes of an array
    /// of length 2^32 - 1 would poll 2^32 times.
    pub(crate) fn each_unit(&self, rust: bool) -> i64 {
        let polls = if rust {
            self.rust_polls.get().saturating_add(1)
        } else {
            0
        };
        self.rust_polls.set(polls);
        i64::from(polls >> 10).max(1)
    }
}
