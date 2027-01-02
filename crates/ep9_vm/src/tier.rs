//! The tier hooks (T1 stage S4a; H38 R14, the S4 design §3): how a tier manager outside
//! `ep9_vm` hears that a function is hot and installs code for it. In every build, with no
//! feature gate (R14): `ep9_vm` cannot link a compiler, so the compiler side comes in as a
//! `&'static` table of `fn` pointers in [`ExecOptions`](crate::ExecOptions) (doc 13 seam S-2,
//! the `CompilerHooks` pattern). `ep9_vm` names no type of the tier crate.
//!
//! ```text
//! ExecOptions::tier_hooks(&TABLE, start) ──> Isolate::new_with ──> Runtime::exec (the table)
//!                                                               └─> Cx::feedback_threshold
//!                                                                   (0 with TierStart::FirstEntry)
//! cold sample points (no `ep9h__` handler symbol):
//!   slow::interrupt_at   after feedback::ensure     HotReason::LoopPoll
//!   slow::call           the call poll, after ensure HotReason::CallPoll or DispatchCall
//!   slow::call           the last budget unit        the same, for the callee (sample_callee)
//!   slow::call forward   the last budget unit        callee_reason: the target of f.call, f.apply
//!   call::call_bytecode  the poll or the last unit   HotReason::DispatchCall
//!   feedback::make       the vector is linked        HotReason::VectorMade
//!   slow::count_entry    TierStart::FirstEntry only  HotReason::Forced
//!   slow::after_loop_poll   the loop goes on in the code: on_osr ([`loop_entry`])
//!        │ no table: 1 null test, nothing else
//!        v
//!   on_hot(&mut TierCx, FunctionRef, reason) ── TierCx::register ──> native::register_code
//!                                            │  then Registered::commit (the slot, last)
//!                                            │  (TierCx::install = the 2 steps)
//!                                            ├─ TierCx::refuse, TierCx::state (the isolate slot)
//!                                            └─ TierCx::runs_on: in a server, does the function run
//!                                               often in 1 request? (`Look`, at the end of this file)
//! ```
//!
//! | Rule (S4 design §3) | Where |
//! |---|---|
//! | No table: each sample is 1 null test in cold code | `sample` |
//! | A jitless isolate installs no table (doc 13 §3.4 S-2 note) | `exec::install` refuses it |
//! | T1 compiles only a function with a vector (H38 R10) | the sample skips one without; [`TierCx::install`] refuses it |
//! | No compile while a breakpoint needs T0 | the same two places (the code set's breakpoint bit) |
//! | Hotness resets after a refusal; the cause stays (MC-w27-9) | [`TierCx::refuse`] |
//! | The slot write is the last publish step (R4) | [`TierCx::register`]: the tier word, then the registry entry; [`Registered::commit`]: the slot, last ([`TierCx::install`] is the 2 steps) |
//!
//! The per-function state is the end field `FunctionInfo::tier` ([`TierWord`]). The
//! per-isolate state is one opaque slot, `Runtime::tier_state`, reached only through
//! [`TierCx::state`]: empty until the tier manager fills it, and dropped with the isolate,
//! after `Cx`, when no code of the isolate runs. v1 compiles on the isolate's own thread, so
//! there is no queue state (H38:54).
//!
//! Also here: `CxWords`, the last `Cx` field (VM_LAYOUT 2): the words T1 code reads through
//! the isolate register (`layout::CX_OUT_ACC`, `CX_HEAP`, `CX_TIER_OPS`, `CX_RT_INLINE`).

use core::any::Any;
use core::cell::Cell;
use core::ops::Range;

use ep9_heap::Heap;

use crate::dispatch::{CodeEntry, CodeRegistry, DispatchKind};
use crate::exec::Feedback;
use crate::frame::{UNDEFINED, int32_of, slot};
use crate::layout::RuntimeTable;
use crate::runtime::Runtime;
use crate::unit::FunctionInfo;

pub use crate::native::InstallError;

/// The hook table of a tier manager (doc 13 seam S-2). `fn` pointers with no captured state:
/// the per-run state lives in the isolate ([`TierCx::state`]). Each hook runs on the isolate's
/// thread, inside a cold sample point, with the running frame recorded; it may not run JS (a
/// [`TierCx`] gives no way to).
#[derive(Debug)]
pub struct TierHooks {
    /// A function is hot, or got its vector, or is entered under [`TierStart::FirstEntry`].
    pub on_hot: fn(&mut TierCx<'_>, FunctionRef<'_>, HotReason),
    /// A T0 frame of a function with form T code polls at the end of a pass: where it goes on in the code,
    /// for the loop whose header is at bytecode offset `u32`, or 0 to stay in T0 (`loop_entry`).
    ///
    /// The address is the resume marker R of an entry of the code in the slot of the function, and
    /// [`TierCx::receiver_is_cell`] and [`TierCx::has_context`] said yes to all that the code behind it takes
    /// for true. The contract of [`TierCx::register_form`] has this too.
    pub on_osr: fn(&mut TierCx<'_>, FunctionRef<'_>, u32) -> usize,
    /// A check in the code `CodeEntry` failed, and its frame goes on in T0 (RuntimeTable entry 33): each
    /// exit calls it, after the frame is right again. The hook can give the function other code
    /// ([`TierCx::register_opt`], [`TierCx::restore`]). [`TierCx::exits`] has the counts.
    pub on_invalidate: fn(&mut TierCx<'_>, CodeEntry),
}

/// Why a sample calls [`TierHooks::on_hot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotReason {
    /// The budget poll at a `JumpLoop` (`slow::interrupt_at`), after the frame's function got
    /// its vector.
    LoopPoll,
    /// The budget poll at a call (`slow::call`): the caller, with its vector, then the callee.
    /// Also the callee of the call that takes the last budget unit. The function is called from
    /// form T code, which calls form T code directly: at a plain call, a construct, a getter and a setter.
    /// `f.call` and `f.apply` of that code count too, though they enter `f` through the dispatch: a callee
    /// in T0 costs that code as much. Else (a spread call too) the reason is `DispatchCall`.
    CallPoll,
    /// The function just got its feedback vector (`feedback::make`).
    VectorMade,
    /// An entry from Rust of a function under [`TierStart::FirstEntry`] (`slow::count_entry`).
    Forced,
    /// As [`HotReason::CallPoll`], for each other call: the caller is a T0 function or Rust (an
    /// accessor, a callback of a builtin; `call::call_bytecode`), or form T code that has no direct
    /// call for it. Such a call enters T1 code through the dispatch and its ENTER stub, so a small
    /// function gains nothing from T1 code.
    DispatchCall,
}

/// When the tier manager starts to compile (S4 design §10).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TierStart {
    /// The default: the samples count hotness and the tier manager picks the functions.
    #[default]
    Sampled,
    /// The forced tier (`--force-tier=baseline`): the isolate's feedback threshold is 0, so
    /// each function gets its vector at its first call, and an entry from Rust samples with
    /// [`HotReason::Forced`].
    FirstEntry,
    /// The forced tier of code that needs records (`--force-tier=opt`): the feedback threshold is 0, and
    /// each budget unit polls, so each call and each pass of a loop is a sample. Tests only: T0 is slow.
    EachUnit,
}

/// The tier hooks of [`ExecOptions`](crate::ExecOptions): a `&'static` table (equal by its
/// address) and a [`TierStart`]. `repr(packed)` so that the field sits after the options'
/// one-byte fields and moves none of them: T0 handlers read the feedback mode byte at a fixed
/// offset of `Runtime::exec` (`profile::records`), and a moved byte would change them.
#[derive(Clone, Copy)]
#[repr(C, packed)]
pub(crate) struct TierSeat {
    table: Option<&'static TierHooks>,
    /// [`TierStart`] as a byte, and [`TierSeat::HIGHER`] (no niche, so the seat keeps its place in the
    /// options).
    start: u8,
}

impl TierSeat {
    /// No table: every preset constructor starts with it.
    pub(crate) const NONE: TierSeat = TierSeat {
        table: None,
        start: 0,
    };

    pub(crate) const fn new(table: &'static TierHooks, start: TierStart) -> TierSeat {
        TierSeat {
            table: Some(table),
            start: start as u8,
        }
    }

    /// The bit of `start` for a table that makes a second code for a function: its samples go on after the
    /// first one.
    const HIGHER: u8 = 0x80;

    /// The same seat with the bit [`TierSeat::HIGHER`].
    pub(crate) const fn higher(self) -> TierSeat {
        TierSeat {
            start: self.start | Self::HIGHER,
            ..self
        }
    }

    /// True if a function with code is sampled too.
    pub(crate) const fn is_higher(self) -> bool {
        self.start & Self::HIGHER != 0
    }

    /// The table, if one is set.
    #[inline(always)]
    pub(crate) const fn table(self) -> Option<&'static TierHooks> {
        self.table
    }

    pub(crate) const fn start(self) -> TierStart {
        const FIRST: u8 = TierStart::FirstEntry as u8;
        const EACH: u8 = TierStart::EachUnit as u8;
        match self.start & !Self::HIGHER {
            FIRST => TierStart::FirstEntry,
            EACH => TierStart::EachUnit,
            _ => TierStart::Sampled,
        }
    }
}

impl PartialEq for TierSeat {
    /// The same table (by address), the same start and the same bit.
    fn eq(&self, other: &TierSeat) -> bool {
        let (a, b) = (self.table, other.table);
        let same = match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => core::ptr::eq(a, b),
            _ => false,
        };
        same && { self.start } == other.start
    }
}

impl Eq for TierSeat {}

impl core::fmt::Debug for TierSeat {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let table = self.table.map(core::ptr::from_ref);
        f.debug_struct("TierSeat")
            .field("table", &table)
            .field("start", &self.start())
            .finish()
    }
}

/// The tier word of a function (`FunctionInfo::tier`): bits 0-15 the hotness (the polls
/// that sampled the function; after [`HOTNESS_MAX`] it goes on at half of it), bits 16-23 the direct
/// calls from T1 code in a row ([`TierWord::direct`]), bits 24-25 the state, bits 26-31 the cause of the
/// last refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TierWord(u32);

/// The highest hotness. The next sample gives 32,768, the highest power of 2, so a hook that asks a
/// question at the powers of 2 asks 1 time in each 32,768 samples from there on.
pub const HOTNESS_MAX: u32 = (1 << 16) - 1;
/// The highest refusal cause (6 bits).
pub const CAUSE_MAX: u8 = 63;

const DIRECT_SHIFT: u32 = 16;
const STATE_SHIFT: u32 = 24;
const CAUSE_SHIFT: u32 = 26;

/// The tier state of a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TierState {
    /// No tier code, no refusal.
    Idle,
    /// [`TierCx::install`] installed code for it.
    Installed,
    /// The tier manager refused it ([`TierCx::refuse`]); the cause is in the word.
    Refused,
    /// The tier manager wants code for it, but the function did not run often enough in 1 request of
    /// the host yet ([`TierCx::runs_on`]).
    Waiting,
}

impl TierWord {
    /// The hotness.
    pub const fn hotness(self) -> u32 {
        self.0 & HOTNESS_MAX
    }

    /// The samples in a row, up to the last one, where T1 code called the function directly
    /// ([`HotReason::CallPoll`]), at most 255. A sample in a loop of the function does not count.
    pub const fn direct(self) -> u32 {
        (self.0 >> DIRECT_SHIFT) & 0xff
    }

    /// The word after a sample for `reason`.
    const fn sampled(self, reason: HotReason) -> TierWord {
        let (n, d) = (self.hotness(), self.direct());
        let d = match reason {
            HotReason::CallPoll if d < 0xff => d + 1,
            HotReason::DispatchCall => 0,
            _ => d,
        };
        let n = if n < HOTNESS_MAX {
            n + 1
        } else {
            HOTNESS_MAX / 2 + 1
        };
        TierWord((self.0 & !((1 << STATE_SHIFT) - 1)) | (d << DIRECT_SHIFT) | n)
    }

    /// The state.
    pub const fn state(self) -> TierState {
        match (self.0 >> STATE_SHIFT) & 3 {
            1 => TierState::Installed,
            2 => TierState::Refused,
            3 => TierState::Waiting,
            _ => TierState::Idle,
        }
    }

    /// The cause of the last refusal (0 if none).
    pub const fn cause(self) -> u8 {
        (self.0 >> CAUSE_SHIFT) as u8
    }

    const fn with_state(self, s: TierState) -> TierWord {
        let bits = match s {
            TierState::Idle => 0,
            TierState::Installed => 1,
            TierState::Refused => 2,
            TierState::Waiting => 3,
        };
        TierWord((self.0 & !(3 << STATE_SHIFT)) | (bits << STATE_SHIFT))
    }
}

/// A function the tier manager sees: a read-only view of one bytecode function of the
/// isolate, for the length of a hook call.
#[derive(Clone, Copy)]
pub struct FunctionRef<'t> {
    fi: &'t FunctionInfo,
}

impl<'t> FunctionRef<'t> {
    /// The view of `fi` (a sample's function).
    pub(crate) const fn of(fi: &'t FunctionInfo) -> FunctionRef<'t> {
        FunctionRef { fi }
    }

    /// The function's verified bytecode.
    pub fn bytecode(self) -> &'t [u8] {
        // SAFETY: a sample names a bytecode function (`sample`); its code is `code_len`
        // bytes that its loaded unit owns, and units live until the isolate drops.
        unsafe { core::slice::from_raw_parts(self.fi.code, self.fi.code_len as usize) }
    }

    /// The function's id in its unit (0: the unit's entry code).
    pub fn function_id(self) -> u32 {
        self.fi.function_id
    }

    /// Registers of its frame.
    pub fn register_count(self) -> u32 {
        self.fi.register_count
    }

    /// Declared parameters.
    pub fn parameter_count(self) -> u32 {
        self.fi.parameter_count
    }

    /// The FunctionInfo flag bits (H14: 1 strict, 2 constructor, 4 bytecode, 32 arrow, 64
    /// class constructor, 128 derived, 256 generator, 512 async, 1024 async generator).
    pub fn flags(self) -> u32 {
        self.fi.flags
    }

    /// Calls counted while it had no vector (`FunctionInfo::invocations`).
    pub fn calls(self) -> u32 {
        self.fi.invocations.get()
    }

    /// Its tier word: hotness, state and refusal cause.
    pub fn tier(self) -> TierWord {
        TierWord(self.fi.tier.get())
    }

    /// Its handler table (try, catch and finally ranges).
    pub fn handlers(self) -> &'t [ep9_bytecode::Handler] {
        self.fi.loaded_unit().map_or(&[], |u| {
            &u.unit.functions[self.fi.function_id as usize].handlers[..]
        })
    }

    /// True if it has a feedback vector.
    pub fn has_vector(self) -> bool {
        !self.fi.feedback.get().is_null()
    }

    /// The address of its FunctionInfo: the id of [`CodeEntry::function`] (to compare, never
    /// to read).
    pub fn id(self) -> usize {
        core::ptr::from_ref(self.fi).addr()
    }
}

impl core::fmt::Debug for FunctionRef<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("FunctionRef")
            .field("function_id", &self.fi.function_id)
            .field("name", &self.fi.name)
            .finish()
    }
}

/// Why [`TierCx::install`] refused: before the tier word, the registry or the slot changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallRefused {
    /// A breakpoint needs T0 for the function (its code set has one).
    Breakpoint,
    /// The deopt bytes of the code are not good (H29).
    Deopt,
    /// The function has no feedback vector (H38 R10).
    NoVector,
    /// `native::install_code` refused.
    Install(InstallError),
}

/// What a hook may do: the narrow view of the isolate (S4 design §3). It names the running
/// frame only as an id and gives no way to run JS or allocate on the JS heap.
pub struct TierCx<'t> {
    rt: &'t Runtime,
    frame: usize,
    offset: u32,
    state: &'t mut Option<Box<dyn Any>>,
    /// The pending mark of the hook call: the FunctionInfo address of the function whose
    /// [`Registered`] is not committed or dropped yet, 0 if none. [`TierCx::register`] refuses
    /// while it is set; [`TierCx::refuse`] does not clear it.
    pending: &'t Cell<usize>,
    /// The look of this function just ended with yes ([`TierCx::runs_on`]).
    yes: bool,
    /// `FunctionInfo::records` in the period that this sample ends.
    mark: u8,
}

impl TierCx<'_> {
    /// The address of the running frame at the sample (the frame `Runtime::enter` recorded:
    /// the polling frame, the caller at a call, the new frame at an entry): an id to compare,
    /// never to read. 0 if none.
    pub fn frame(&self) -> usize {
        self.frame
    }

    /// The bytecode offset of the sample in [`TierCx::frame`] (its header slot 7).
    pub fn offset(&self) -> u32 {
        self.offset
    }

    /// The isolate's tier slot: empty until the tier manager fills it; it drops with the
    /// isolate.
    pub fn state(&mut self) -> &mut Option<Box<dyn Any>> {
        self.state
    }

    /// Installs the code `code` of kind `kind` for `f`: [`TierCx::register`] (the checks, the
    /// tier word, the registry entry), then [`Registered::commit`] (the slot write, last). The
    /// tier word says `Installed` before the slot changes; a refusal leaves it as it was.
    ///
    /// # Safety
    /// As `native::install_code`: `code.start` is the entry of a function with the
    /// `NativeEntry` ABI that runs the bytecode of `f` and follows the `RuntimeTable` rules,
    /// and the code stays mapped and unchanged until it is uninstalled or the isolate drops.
    pub unsafe fn install(
        &mut self,
        f: FunctionRef<'_>,
        kind: DispatchKind,
        code: Range<usize>,
    ) -> Result<CodeEntry, InstallRefused> {
        // SAFETY: the caller's contract, which is the contract of `register`.
        unsafe { self.register(f, kind, code) }.map(Registered::commit)
    }

    /// Refuses `f` with the cause `cause` (the tier manager's number, at most [`CAUSE_MAX`]):
    /// the word says `Refused` with that cause, and the hotness starts again from 0, so a
    /// hot trigger does not retry it at once (MC-w27-9).
    pub fn refuse(&mut self, f: FunctionRef<'_>, cause: u8) {
        let cause = u32::from(cause.min(CAUSE_MAX));
        let word = TierWord(cause << CAUSE_SHIFT).with_state(TierState::Refused);
        set_word(self.rt, f.fi, word.0);
    }
}

// ---- the 2 steps of an install (T1 PR 3, route TIER-JITDUMP-SEAT; H38 D6) ------------------
//
// ```text
// TierCx::register(f, kind, code) ──> Registered      checks, tier word Installed, registry entry
//   (the profiler step of the tier manager: jitdump and perf map, advisory)
//   Registered::commit() ──> CodeEntry                the slot write, last (R4)
//   or drop with no commit                            the registry entry and the word go back
// ```
//
// A second impl block, so the lines of the block above keep their text (the H20 golden).

impl<'t> TierCx<'t> {
    /// Step 1 of an install: the checks of [`TierCx::install`], the tier word says `Installed`,
    /// and the registry entry of `code` (`native::register_code`). The slot does not change:
    /// [`Registered::commit`] writes it, last (H38 D6, R4); between the 2 steps the tier
    /// manager writes its profiler records. A refusal changes nothing. Refused also when the
    /// word says `Installed` (`Install(AlreadyNative)`): a registration that is not committed
    /// yet leaves the slot on T0, so the slot test of `install_code` cannot see it. And
    /// refused (`Install(AlreadyNative)`) while a registration of this hook call is not
    /// committed or dropped (the pending mark): one registration is pending at a time, and a
    /// [`TierCx::refuse`] between the 2 steps, which writes the word, does not open the guard.
    ///
    /// # Safety
    /// As [`TierCx::install`].
    pub unsafe fn register<'r>(
        &mut self,
        f: FunctionRef<'r>,
        kind: DispatchKind,
        code: Range<usize>,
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
        let word = fi.tier.get();
        if TierWord(word).state() == TierState::Installed {
            return Err(InstallRefused::Install(InstallError::AlreadyNative));
        }
        let installed = TierWord(word).with_state(TierState::Installed);
        set_word(self.rt, fi, installed.0);
        // SAFETY: the caller's contract.
        match unsafe { crate::native::register_code(self.rt, fi, kind, code) } {
            Ok(entry) => {
                self.pending.set(f.id());
                Ok(Registered {
                    rt: self.rt,
                    fi,
                    entry,
                    word,
                    live: Some(CodeForm::Nested),
                    pending: self.pending,
                })
            }
            Err(e) => {
                set_word(self.rt, fi, word);
                Err(InstallRefused::Install(e))
            }
        }
    }
}

/// A registry entry whose slot is not written yet ([`TierCx::register`]): the seat of the
/// D6 profiler step (H38 D6). [`Registered::commit`] writes the slot, the last publish step
/// (R4). A drop with no commit takes the registry entry back and puts the tier word back, so
/// no entry without a slot outlives the hook. It holds no borrow of the [`TierCx`]; it
/// shares the pending mark of the hook call with it, so while it lives each
/// [`TierCx::register`] is refused, and the commit or the drop clears the mark.
#[must_use = "commit writes the slot; a drop takes the registry entry back"]
pub struct Registered<'r> {
    rt: &'r Runtime,
    fi: &'r FunctionInfo,
    entry: CodeEntry,
    /// The tier word before the registration.
    word: u32,
    /// Not committed yet: `Some` of the code form that the commit writes.
    live: Option<CodeForm>,
    /// The pending mark of the hook call ([`TierCx`]): set while this token is live.
    pending: &'r Cell<usize>,
}

impl Registered<'_> {
    /// The registry entry.
    pub fn entry(&self) -> CodeEntry {
        self.entry
    }

    /// The slot write: the last publish step (H38 R4). From here on calls of the function
    /// enter the code. It cannot fail.
    pub fn commit(mut self) -> CodeEntry {
        self.write_slot();
        self.live = None;
        self.pending.set(0);
        self.entry
    }
}

impl Drop for Registered<'_> {
    /// Not committed: takes the registry entry back, puts the tier word back and clears the
    /// pending mark. Optimized code has deopt records already (`opt.rs`): they go too.
    fn drop(&mut self) {
        if self.live.is_some() {
            self.rt.registry.borrow_mut().unregister(self.entry.start);
            self.rt.deopt.remove(self.entry.start);
            set_word(self.rt, self.fi, self.word);
            self.pending.set(0);
        }
    }
}

impl core::fmt::Debug for Registered<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Registered")
            .field("entry", &self.entry)
            .field("live", &self.live)
            .finish()
    }
}

/// True if a breakpoint needs T0 for `fi` (its unit code set has the bit, H24-Q3).
fn breakpoint(fi: &FunctionInfo) -> bool {
    fi.code_set.get().is_some_and(|u| u.set.breakpoint)
}

/// A sample of `fi` for `reason`: the 1 null test, then [`sample_slow`]. The caller is a cold
/// sample point that recorded its frame (`Runtime::enter`); every Value it still needs is in
/// a frame, a root or a Rust local (a hook allocates no JS cell, so this is no GC point).
#[inline(always)]
pub(crate) fn sample(rt: &Runtime, fi: &FunctionInfo, reason: HotReason) {
    // `sample_callee` comes next at a call poll. A new vector is no part of a poll.
    rt.look.caller.set(reason != HotReason::VectorMade);
    sample_as(rt, fi, reason, Role::Caller, false);
}

/// The sample of a budget poll whose result is `r` (0: the isolate terminates, no sample),
/// for the function `fi` of the polling frame. Gives `r` back.
#[inline(always)]
pub(crate) fn poll(rt: &Runtime, fi: &FunctionInfo, r: u64, reason: HotReason) -> u64 {
    if r != 0 {
        sample_as(rt, fi, reason, Role::Loop, false);
    }
    r
}

/// The sample of an entry from Rust of `fi` (`slow::count_entry`): [`HotReason::Forced`],
/// only under [`TierStart::FirstEntry`].
#[inline(always)]
pub(crate) fn entry(rt: &Runtime, fi: &FunctionInfo) {
    let exec = rt.exec.get();
    if let Some(table) = exec.tier_table()
        && exec.tier_start() == TierStart::FirstEntry
    {
        sample_slow(rt, table, fi, HotReason::Forced, Use::Count);
    }
}

#[cold]
#[inline(never)]
fn sample_slow(
    rt: &Runtime,
    table: &'static TierHooks,
    fi: &FunctionInfo,
    reason: HotReason,
    used: Use,
) {
    // No code is made while a debugger is connected (`debug/park.rs`).
    if crate::debug::connected(rt) {
        return;
    }
    if !fi.is_bytecode() || fi.host.is_some() || fi.code.is_null() {
        return;
    }
    let mut word = TierWord(fi.tier.get());
    let mark = fi.records.get();
    // Each writer of the word is `set_word`, or the mark for the records is out of date.
    debug_assert!(
        crate::exec::feedback_mode(rt) != Feedback::WINDOW
            || mark & AGAIN != 0
            || mark & !MISSED == mark_of(word)
    );
    if used == Use::Count
        && matches!(
            reason,
            HotReason::LoopPoll | HotReason::CallPoll | HotReason::DispatchCall
        )
    {
        word = word.sampled(reason);
        set_word(rt, fi, word.0);
        // A poll in a loop is no call, so the question that waits for one goes on waiting.
        if mark & AGAIN != 0 && reason == HotReason::LoopPoll {
            fi.records.set(mark);
        }
    }
    let done = word.state() == TierState::Installed
        && (!rt.exec.get().tier_higher() || crate::unit_hot::optimized(fi));
    if done || fi.feedback.get().is_null() || breakpoint(fi) {
        return;
    }
    if used == Use::Ask && word.state() != TierState::Waiting {
        return;
    }
    let fp = rt.stack().fp();
    let (frame, offset) = if fp.is_null() {
        (0, 0)
    } else {
        // SAFETY: the recorded top frame is live; header slot 7 holds its int32 offset.
        let off = unsafe { *fp.offset(slot::BYTECODE_OFFSET) };
        (fp.addr(), int32_of(off) as u32)
    };
    let mut state = rt.tier_state.take();
    let pending = Cell::new(0);
    let mut cx = TierCx {
        rt,
        frame,
        offset,
        state: &mut state,
        pending: &pending,
        yes: used == Use::Yes,
        mark,
    };
    // Clear stale code/registry pointers left below this frame (e.g. by earlier `enter_native`
    // or `CodeRegistry::register` calls) before `on_hot` may run a conservative-stack code-end round.
    if rt.native_limit != 0 {
        // SAFETY: `rt.native_limit` lies above the low end of this thread's stack (`isolate.rs`).
        unsafe { ep9_platform::clear_dead_stack(rt.native_limit) };
    }
    (table.on_hot)(&mut cx, FunctionRef::of(fi), reason);
    rt.tier_state.set(state);
}

/// The entries of the inline RuntimeTable copy in `Cx` (`CxWords::rt_inline`): room for
/// appends (S4 design §2: 128 words, 1 KiB per isolate).
pub const RT_INLINE_CAP: usize = 128;

const RT_ENTRIES: usize = size_of::<RuntimeTable>() / size_of::<usize>();
/// The words of the inline copy after the entries, from the end: the 2 of the stub cache, the exit of
/// [`FarJumps`], `t1_call::leave_site` (or its copy), `t1_call::call_site_realms`, with [`FarJumps`] the
/// handler of stub 0xFD that every other isolate has, and `t1_call::LIMIT_WORD` (`t1_call::way_in`).
const EXIT_WORD: usize = RT_INLINE_CAP - 3;
pub(crate) const LEAVE_WORD: usize = RT_INLINE_CAP - 4;
pub(crate) const REALMS_WORD: usize = RT_INLINE_CAP - 5;
pub(crate) const ENTER_WORD: usize = RT_INLINE_CAP - 6;
/// The address of the root table, and the one of the "pending message" (`layout::CX_ROOTS`).
pub(crate) const ROOTS_WORD: usize = RT_INLINE_CAP - 7;
pub(crate) const MESSAGE_WORD: usize = RT_INLINE_CAP - 8;
const _: () = assert!(RT_ENTRIES <= MESSAGE_WORD && MESSAGE_WORD < ENTER_WORD);
const _: () = assert!(size_of::<RuntimeTable>() == RT_ENTRIES * size_of::<usize>());

/// The last field of `Cx` (VM_LAYOUT 2, S4 design §11 row 1): the words that T1 code reads
/// through the isolate register. `repr(C)`; T0 reads none of them.
#[repr(C)]
pub(crate) struct CxWords {
    /// The accumulator of the next T0 state, when an entry gives one back next to
    /// `Cx::out_fp` and `Cx::out_pc` (stage S4b). Value bits; UNDEFINED until then.
    pub out_acc: u64,
    /// The isolate heap's hot block (`ep9_heap::Heap` at offset 0): the barrier threshold,
    /// the TLAB cursor and limit at `layout::HEAP_*`.
    pub heap: *const u8,
    /// 4 counters that T1 code adds to when its compile request asks (S4 design §10).
    pub tier_ops: [u64; 4],
    /// A copy of the process RuntimeTable (`native::RUNTIME_TABLE`), entry `i` at word `i`, so
    /// a table call is 1 load from the isolate register (S4 design §2, K4). Made once, with
    /// the `Cx`; only a second realm writes 2 words later (`t1_call::more_realms`). Words past the
    /// table are 0, but 4 words of the texts of a site (`t1_call::way_in`), `t1_call::LIMIT_WORD`,
    /// [`MESSAGE_WORD`] to [`EXIT_WORD`], and the stub cache entries of the loads, and of the stores and
    /// defines (`layout::CX_STUB_LOADS`). With [`FarJumps`] each entry is a stub that goes to it.
    pub rt_inline: [usize; RT_INLINE_CAP],
}

impl CxWords {
    /// The words of a new `Cx` of the isolate `rt`.
    pub(crate) fn new(rt: &Runtime) -> CxWords {
        let heap: &Heap = &rt.heap;
        let mut rt_inline = [0usize; RT_INLINE_CAP];
        let table: *const RuntimeTable = &crate::native::RUNTIME_TABLE;
        // SAFETY: `RuntimeTable` is `repr(C)` and holds `RT_ENTRIES` function pointers (the
        // asserts above), each one word, so it reads as that many `usize` words.
        let words = unsafe { core::slice::from_raw_parts(table.cast::<usize>(), RT_ENTRIES) };
        rt_inline[..RT_ENTRIES].copy_from_slice(words);
        rt_inline[RT_INLINE_CAP - 2..].copy_from_slice(&rt.stub_cache.tables());
        [rt_inline[REALMS_WORD], rt_inline[LEAVE_WORD]] = crate::t1_call::site_words();
        [rt_inline[ROOTS_WORD], rt_inline[MESSAGE_WORD]] = rt.root_addresses();
        if let Some(jumps) = rt.exec.get().jumps() {
            jumps.write(&mut rt_inline);
        }
        CxWords {
            out_acc: UNDEFINED,
            heap: core::ptr::from_ref(heap).cast(),
            tier_ops: [0; 4],
            rt_inline,
        }
    }
}

// ---- T1 stage S4b PR 4a (the S4 design §4, §10 and §11 rows 4c and 5) ------------------------
// At the end of the file, so no line above moves.

/// True in a `tier-stats` build (the S4 design §10 and §11 row 4c): the T0 dispatch adds 1 to
/// `tier_ops[`[`OPS_T0`]`]` per instruction, in the arm head of each expansion
/// (`interp::dsl::arm_head` and the match loop's `op_at`). A report build only: off in every
/// shipped build, and never in the `ep9` graph (dep-guards check 11). With it off, no T0
/// handler has a byte more (the R-C job of PR 4a). T1 code adds to the other 3 words per basic
/// block when its compile request asks (data, not this feature). The feature test itself is
/// `interp::dsl::TIER_STATS`: this file names no build feature (R14).
pub const STATS: bool = crate::interp::dsl::TIER_STATS;
/// True in a `tier-stress` build: a poll each 300 units, and each function that asks at a sample gets
/// code whatever it gains. Tests only.
pub const STRESS: bool = crate::interp::dsl::TIER_STRESS;

/// The index in `Cx.tier_ops` (`layout::CX_TIER_OPS`, 4 u64 words) of the instructions that
/// T1 code ran inline (class I).
pub const OPS_I: usize = 0;
/// The index in `Cx.tier_ops` of the instructions that T1 code ran through a family entry
/// (class F).
pub const OPS_F: usize = 1;
/// The index in `Cx.tier_ops` of the instructions that T1 code ran through `step1` (class S).
pub const OPS_S: usize = 2;
/// The index in `Cx.tier_ops` of the instructions that the T0 dispatch ran ([`STATS`] builds
/// only; the leaves to T0 are in it too).
pub const OPS_T0: usize = 3;

/// The class F families of T1 stage S4b (the S4 design §4): each one has one RuntimeTable
/// entry (`layout::RT_FAMILY_NUMBER`, `layout::RT_FAMILY_ACCESS`) that runs an instruction of
/// the family as `step1` does, and refuses any other opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    /// The int32 arithmetic and the compares: the 12 binary opcodes `Add`..`ShiftRightLogical`,
    /// their 12 `Smi` forms, `Inc`, `Dec`, `Negate`, `BitwiseNot`, and the 6 compares
    /// `TestEqual`..`TestGreaterThanOrEqual`.
    Number,
    /// The named loads and stores, the global load, the context slots and `LdaConstant`.
    Access,
}

/// The family of `op`, or `None` (the opcode has no family entry).
/// The family entries test it (`native::step_entry`). The T1 translator has its own class table
/// with no wildcard arm (rule T-1); a test there compares that table with this list. `None` is
/// the safe value: class S (`step1`) is correct for every opcode.
pub const fn family_of(op: ep9_bytecode::Opcode) -> Option<Family> {
    use ep9_bytecode::Opcode as O;
    match op {
        O::Add
        | O::Sub
        | O::Mul
        | O::Div
        | O::Mod
        | O::Exp
        | O::BitwiseOr
        | O::BitwiseXor
        | O::BitwiseAnd
        | O::ShiftLeft
        | O::ShiftRight
        | O::ShiftRightLogical
        | O::AddSmi
        | O::SubSmi
        | O::MulSmi
        | O::DivSmi
        | O::ModSmi
        | O::ExpSmi
        | O::BitwiseOrSmi
        | O::BitwiseXorSmi
        | O::BitwiseAndSmi
        | O::ShiftLeftSmi
        | O::ShiftRightSmi
        | O::ShiftRightLogicalSmi
        | O::Inc
        | O::Dec
        | O::Negate
        | O::BitwiseNot
        | O::TestEqual
        | O::TestEqualStrict
        | O::TestLessThan
        | O::TestGreaterThan
        | O::TestLessThanOrEqual
        | O::TestGreaterThanOrEqual => Some(Family::Number),
        O::LdaConstant
        | O::LdaGlobal
        | O::LdaGlobalInsideTypeof
        | O::LdaContextSlot
        | O::LdaImmutableContextSlot
        | O::LdaCurrentContextSlot
        | O::LdaImmutableCurrentContextSlot
        | O::StaContextSlot
        | O::StaCurrentContextSlot
        | O::LdaCurrentContextSlotStar
        | O::LdaContextSlotStar
        | O::GetNamedProperty
        | O::GetNamedPropertyStar
        | O::SetNamedProperty
        | O::DefineNamedOwnProperty => Some(Family::Access),
        _ => None,
    }
}

// ---- the code form (the T1 CALL car; the S4 design section 5, plan D-1) ---------------------
//
// At the end of the file, so no cited line above moves.

/// The form of native code: how T0 enters it and how it calls, returns and leaves.
///
/// ```text
/// Nested    NativeEntry (cx, fp) -> acc     a T0 call enters it by a Rust call (call_any
///                                           and the other entries nest); it returns by `ret`
/// Threaded  the T0 handler ABI              T0 jumps to it from the handler of byte 0xFD
///           (cx, pc, fp, acc) -> u64        (the ENTER stub); it calls by RuntimeTable entry
///                                           22 call_push and leaves, returns and resumes by
///                                           jumps through Cx.table; it never nests
/// ```
///
/// Form T needs the threaded dispatch of T0 (`Dispatch::Sibling` or `Become`): under the
/// match loop the ENTER stub runs the bytecode instead (a correct fallback, no native code).
/// Refused (`InstallError::Form`): form T with a kind other than `Baseline` (unit code is form N,
/// open item O-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeForm {
    /// Form N: the `NativeEntry` ABI.
    Nested,
    /// Form T: the T0 handler ABI.
    Threaded,
}

impl CodeForm {
    /// The form byte of the dispatch slot.
    pub(crate) const fn byte(self) -> u8 {
        match self {
            CodeForm::Nested => crate::dispatch::FORM_NESTED,
            CodeForm::Threaded => crate::dispatch::FORM_THREADED,
        }
    }
}

impl Registered<'_> {
    /// The slot write of [`Registered::commit`]: the kind, the entry and the code form (form N
    /// unless [`TierCx::register_form`] set another).
    fn write_slot(&self) {
        let form = self
            .live
            .map_or(crate::dispatch::FORM_NESTED, CodeForm::byte);
        self.fi.install(self.entry.kind, self.entry.start, form);
    }
}

impl<'t> TierCx<'t> {
    /// [`TierCx::register`] for code of the form `form`. [`TierCx::register`] is this with
    /// [`CodeForm::Nested`]. Refused (`Install(InstallError::Form(form))`) before anything
    /// changes when code of the kind cannot have the form (`native::form_ok`).
    ///
    /// # Safety
    /// As [`TierCx::install`], with the ABI of `form`: for [`CodeForm::Threaded`], `code.start`
    /// is the entry of a function with the T0 handler ABI (`(cx, pc, fp, acc) -> u64`, jumped to
    /// from byte 0xFD with `pc` = ENTER stub, `fp` = frame of `f`) that runs `f`'s bytecode,
    /// leaves only per S4 §5 (a jump through `Cx.table`, a direct form T jump, or a return to a site),
    /// has a valid DE pad at `code.start + direct_entry_off`, behind which it writes all its registers
    /// before any GC point, and goes on after a return at `R + layout::SITE_MARK` for each 0xFB resume
    /// marker R. Each address that [`TierHooks::on_osr`] gives for `f` later is such a marker, whose code goes
    /// on at the loop header that was asked for, with the registers of the frame as they are.
    pub unsafe fn register_form<'r>(
        &mut self,
        f: FunctionRef<'r>,
        kind: DispatchKind,
        form: CodeForm,
        code: Range<usize>,
    ) -> Result<Registered<'r>, InstallRefused>
    where
        't: 'r,
    {
        crate::native::form_ok(kind, form).map_err(InstallRefused::Install)?;
        // SAFETY: the caller's contract.
        let mut r = unsafe { self.register(f, kind, code) }?;
        r.live = Some(form);
        Ok(r)
    }
}

// ---- T1 S6 head 2: the steps of T1 code by opcode -------------------------------------------
//
// At the end of the file, so no cited line above moves.

/// The steps and calls that T1 code made through the RuntimeTable entries 14, 18, 19, 20 and
/// 22, by the first byte of the instruction (a prefixed instruction counts at its prefix): the
/// totals of the process. A [`STATS`] build only; zeros in every other build. It ranks the
/// opcodes that T1 text does not run inline.
pub fn step_counts() -> [u64; 256] {
    crate::interp::dsl::step_counts()
}

// ---- T1 S6 head 3b: the named steps of T1 code by IC state -----------------------------------

/// The named loads, stores and defines in [`step_counts`] (in this order; the opcode after a
/// prefix counts too) by the IC state that the step found: the totals of the process. Zeros in
/// each build that is not a [`STATS`] build.
///
/// | State | The site for the shape of the object |
/// |---|---|
/// | 0 | no case (or no object, no vector) |
/// | 1, 2 | a plain field: in the object, out of line |
/// | 3, 4 | a field with a checked representation: in the object, out of line |
/// | 5, 6 | the length of an Array, of a string |
/// | 7, 8 | a field of a prototype: of an object, of a string |
/// | 9 | a key that no object has |
/// | 10 | an add of a property |
/// | 11 | another handler (an accessor, a dictionary, the slow path) |
/// | 12 | a case of a polymorphic site |
/// | 13 | a megamorphic site |
pub fn named_step_counts() -> [[u64; 14]; 3] {
    crate::interp::dsl::named_step_counts()
}

// ---- T1 S6 head 3: the direct calls of T1 code ------------------------------------------------

/// What the RuntimeTable entry 23 `call_frame` did, as the totals of the process: the direct
/// calls; the calls of a callee that runs in T0; then the calls that it left to entry 22: the
/// callee is no function, has no code that the entry pushes, gets its vector at this call, is of
/// another realm, needs a receiver object, the budget (the call polls, is in the record window, or
/// is in the 0 to 127 units between a poll and that window, where T0 records nothing), the frame
/// does not fit. A [`STATS`] build only; zeros in every other build.
pub fn call_frame_counts() -> [u64; 9] {
    crate::native::call_frame_counts()
}

/// What the RuntimeTable entry 30 `construct_site` did, as the totals of the process: the constructs
/// of form T code by the leaf; the ones with a receiver from the heap or a first shape from the site;
/// those of a constructor that runs in T0; and the ones that it left to entry 22. A [`STATS`] build
/// only; zeros in every other build.
pub fn construct_frame_counts() -> [u64; 4] {
    crate::native::construct_frame_counts()
}

// ---- T1 async functions and inline switches: function constant table -------------------------
//
// At the end of the file, so no cited line above moves.

impl<'t> FunctionRef<'t> {
    /// Its bytecode constant table (for compile-time jump tables of `SwitchOnSmi` and
    /// `SwitchOnGeneratorState`).
    pub fn constants(self) -> &'t [ep9_bytecode::Constant] {
        self.fi.loaded_unit().map_or(&[], |u| {
            u.unit
                .functions
                .get(self.fi.function_id as usize)
                .map_or(&[], |f| &f.constants[..])
        })
    }
}

// ---- the samples of the last budget unit (T1, H38 D8) -----------------------------------------
//
// ```text
// units of a loop with 1 call:  .. call  loop  call  loop  [reset] ..
//   the call takes the last unit      -> the poll comes at the loop: it samples the loop function
//   the loop takes the last unit      -> the same
//   so a call poll never comes, and the callee, which has no poll of its own, stays in T0
// ```
//
// So the call that takes the last unit is a sample of its callee too. Each unit of a function
// entry then gives a sample with the same chance, wherever the poll after it lands. The direct
// frames of `slow::construct`, `slow::call_spread` and `call::forward_frame` leave the last unit to
// `slow::call`.
//
// A callee with no vector gets no sample: nothing can be decided, and the first sample that the
// tier manager sees with a vector must not count as the second one.

/// The sample of the callee of the call or construct at `pc` of the frame `fp`: the call polls, or
/// it takes the last budget unit. A host callee takes no unit: `sample` skips it. With no tier table
/// nothing is decoded. No GC point, and nothing else changes.
#[cold]
#[inline(never)]
pub(crate) fn sample_callee(rt: &Runtime, fp: *mut u64, pc: *const u8) {
    let role = if rt.look.caller.replace(false) {
        Role::Callee
    } else {
        Role::Last
    };
    if rt.exec.get().tier_table().is_none() || rt.heap.gc_asked() {
        return;
    }
    let site = crate::call::decode_call(fp, pc);
    if crate::object::is_function(site.callee) {
        let callee = crate::object::function_info(site.callee);
        // T1 text enters the callee of a plain call or of a construct from its own way back, and the
        // others through the dispatch.
        let reason = if site.spread {
            HotReason::DispatchCall
        } else {
            callee_reason(fp, callee)
        };
        // A self-recursive call poll already sampled `callee` as the caller with no bytecode in between.
        let same_as_caller =
            role == Role::Callee && core::ptr::eq(crate::error::FrameRef(fp).info(), callee);
        sample_called(rt, callee, reason, role, same_as_caller);
    }
    // With 1 unit in each period no call is in the window of the records (`profile::record_call`).
    if rt.exec.get().polls_each_unit() && !site.construct {
        let fi = crate::error::FrameRef(fp).info();
        crate::profile::record_call_now(rt, fi, pc, site.callee);
    }
}

/// The sample of `fi`, called with the last budget unit, if it has a vector; no sample of another one.
pub(crate) fn sample_with_vector(rt: &Runtime, fi: &FunctionInfo, reason: HotReason) {
    sample_called(rt, fi, reason, Role::Last, false);
}

/// The sample of `fi`, called from Rust: the call `polled`, or it takes the last budget unit.
pub(crate) fn sample_from_rust(rt: &Runtime, fi: &FunctionInfo, polled: bool) {
    let role = if polled { Role::Callee } else { Role::Last };
    sample_called(rt, fi, HotReason::DispatchCall, role, false);
}

fn sample_called(
    rt: &Runtime,
    fi: &FunctionInfo,
    reason: HotReason,
    role: Role,
    same_as_caller: bool,
) {
    // As `slow::call::sample_call_poll`: no sample while a GC waits for a loop poll.
    if !fi.feedback.get().is_null() && !rt.heap.gc_asked() {
        sample_as(rt, fi, reason, role, same_as_caller);
    }
}

/// The reason of a sample of `callee`, which the live frame `fp` calls with a plain call, the construct
/// of a class, `f.call`, `f.apply` or an accessor access: with form T code of the caller the call is direct, and a call of
/// the function itself is direct once it has code.
pub(crate) fn callee_reason(fp: *mut u64, callee: &FunctionInfo) -> HotReason {
    let caller = crate::error::FrameRef(fp).info();
    if crate::native::is_threaded(caller) || core::ptr::eq(caller, callee) {
        HotReason::CallPoll
    } else {
        HotReason::DispatchCall
    }
}

/// The same for the function of the live frame `fp`, which polls at a call of its own: its return
/// pc names its caller. (The marker of form T code is also the return pc of a frame that a spread
/// call or a forwarded call of that code pushed: such a function counts as called directly.)
pub(crate) fn caller_reason(fp: *mut u64) -> HotReason {
    let f = crate::error::FrameRef(fp);
    // SAFETY: the return pc of a frame that runs points to an instruction of its caller, to a
    // resume marker or to a stub byte.
    let from = |frame: crate::error::FrameRef| unsafe { *frame.return_pc() };
    // The caller of a constructor is the stub frame of its construct, whose caller is the function
    // with the construct.
    let below = if from(f) == crate::interp::OP_CONSTRUCT_RETURN {
        f.caller()
    } else {
        f
    };
    match from(below) {
        crate::interp::OP_RESUME_NATIVE => HotReason::CallPoll,
        crate::interp::OP_EXIT => HotReason::DispatchCall,
        _ => callee_reason(below.caller().0, f.info()),
    }
}

// ---- the feedback of a site, for the choice of the sampled tier (T1, H38 D8) ------------------

impl<'t> FunctionRef<'t> {
    /// Its instructions in order.
    pub fn instructions(self) -> impl Iterator<Item = ep9_bytecode::Instruction<'t>> {
        // Verified bytecode decodes; a sampled function is verified.
        ep9_bytecode::Instructions::new(self.bytecode()).map_while(Result::ok)
    }

    /// What the feedback of the instruction `insn` of this function says about its T1 text. It is a
    /// prediction for the choice of functions, not a fact for code.
    ///
    /// | Slot | [`SiteUse::Step`] |
    /// |---|---|
    /// | LoadKeyed, StoreKeyed | a key that is no index; a receiver that is no Array ([`FunctionRef::private_site`] tells a private name) |
    /// | BinaryOp | an operand that is no number; a double at an operator that is inline for int32 only (`is_int32_only`) |
    /// | CompareOp | equality: BigInts; another compare: operands that are no numbers |
    /// | LoadNamed, StoreNamed, DefineNamedOwn | a case with an accessor ([`FunctionRef::accessor_site`] tells it), a dictionary or another slow handler |
    /// | LoadGlobal, LoadGlobalInsideTypeof | the same, and a site with 2 cases |
    /// | Call | a host function (a construct keeps no record of one) |
    ///
    /// Two records of a LoadKeyed have a use of their own: [`SiteUse::Name`] and [`SiteUse::Char`].
    ///
    /// Only the named and the global sites give [`SiteUse::Megamorphic`] and [`SiteUse::Unused`]: they
    /// record each run whose case an IC can keep. The `JumpLoop` of a loop with a poll gives
    /// [`SiteUse::Inline`].
    pub fn site_use(self, insn: &ep9_bytecode::Instruction<'_>) -> SiteUse {
        use crate::profile::keyed;
        use ep9_bytecode::{FeedbackSlotKind as K, Opcode as O};
        use ep9_facts::{BinaryHint, CompareHint};

        const KEYED: u32 = keyed::NAME
            | keyed::SYMBOL
            | keyed::OTHER_KEY
            | keyed::OBJECT
            | keyed::STRING
            | keyed::PRIMITIVE;
        const ALL: u32 = keyed::INDEX | keyed::ARRAY | KEYED;
        const BINARY: u32 = (BinaryHint::ODDBALL.bits()
            | BinaryHint::STRING.bits()
            | BinaryHint::BIGINT.bits()
            | BinaryHint::OTHER.bits()) as u32;
        const NUMBERS: u32 = (CompareHint::INT32.bits() | CompareHint::NUMBER.bits()) as u32;

        let Some((kind, key, value)) = self.site(insn) else {
            return SiteUse::Plain;
        };
        // The value half of the first 3 kinds is an int32 of bits, or undefined.
        let bits = if value >= crate::frame::int32_bits(0) {
            int32_of(value) as u32
        } else {
            0
        };
        // The record, and whether it names a step.
        let (ran, steps) = match kind {
            K::LoadKeyed if bits & ALL == keyed::NAME | keyed::OBJECT => return SiteUse::Name,
            K::LoadKeyed if bits & ALL == keyed::INDEX | keyed::STRING => return SiteUse::Char,
            K::LoadKeyed | K::StoreKeyed => (bits != 0, bits & KEYED != 0),
            K::BinaryOp if is_int32_only(insn.opcode) => (
                bits != 0,
                bits & (BINARY | BinaryHint::NUMBER.bits() as u32) != 0,
            ),
            K::BinaryOp => (bits != 0, bits & BINARY != 0),
            K::CompareOp if matches!(insn.opcode, O::TestEqual | O::TestEqualStrict) => {
                (bits != 0, bits & CompareHint::BIGINT.bits() as u32 != 0)
            }
            K::CompareOp => (bits != 0, bits & !NUMBERS != 0),
            K::LoadNamed
            | K::StoreNamed
            | K::DefineNamedOwn
            | K::LoadGlobal
            | K::LoadGlobalInsideTypeof => {
                // The state of a new slot (`feedback::make`). A key that died in a GC leaves the
                // handler, so its site ran.
                if key == UNDEFINED && value == crate::frame::int32_bits(0) {
                    return SiteUse::Unused;
                }
                if value == crate::ic::MEGA {
                    return SiteUse::Megamorphic;
                }
                let global = matches!(kind, K::LoadGlobal | K::LoadGlobalInsideTypeof);
                (true, global && is_poly(value) || named_steps(value))
            }
            // It records each constructor with bytecode (the hole: 2 or more), and no host function.
            K::Call if insn.opcode == O::Construct => {
                let ran = key == crate::frame::HOLE || crate::object::is_function(key);
                (ran, false)
            }
            K::Call => {
                let target = crate::external_ref::ExternalRef::<FunctionInfo>::from_word(key);
                // No native word: undefined or the hole.
                let ran = target.addr().is_some();
                // SAFETY: a native word there names a FunctionInfo (`profile::record_call`), which
                // lives as long as the runtime.
                let host = ran && unsafe { &*target.get() }.host.is_some();
                (ran, host)
            }
            K::JumpLoop => (bits != 0, false),
            _ => (false, false),
        };
        match (steps, ran) {
            (true, _) => SiteUse::Step,
            (false, true) => SiteUse::Inline,
            (false, false) => SiteUse::Plain,
        }
    }
}

/// FACT_SCHEMA. Keyed slot, value half: the bit of a string key that is no array index
/// (`profile::keyed::NAME`), for the shared routine of T1 text that asks the stub cache for a key.
pub const KEYED_NAME_BIT: u32 = crate::profile::keyed::NAME.trailing_zeros();
/// IC_LAYOUT. The operation of a load with an atom key (`stub_cache::PrivateOp::Name`).
pub const STUB_OP_NAME_LOAD: u32 = crate::stub_cache::PrivateOp::Name as u32;

/// What the feedback of an instruction says about its T1 text ([`FunctionRef::site_use`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SiteUse {
    /// No record: an instruction with no site, or a site that keeps none of the cases that it saw (an
    /// int32 pair, an int32 index of an Array).
    Plain,
    /// An inline path takes each case of the record.
    Inline,
    /// The text calls a table entry each time: the site has a case with no inline path.
    Step,
    /// A named or global site with more shapes than an IC keeps: the case is in the stub cache, which
    /// a routine of the text asks for a named one.
    Megamorphic,
    /// A named or global site with no record: it never ran, or never with a case that an IC keeps (a
    /// number as the receiver).
    Unused,
    /// A keyed load with names as its keys, from objects only: a routine of the text asks the stub
    /// cache. A hit is cheaper than in T0, a miss is a step after 2 probes.
    Name,
    /// A keyed load from strings only: a routine of the text reads the character.
    Char,
}

/// The BinaryOp sites that T1 text runs inline for int32 operands only. The others have a path for
/// doubles: the arithmetic of 2 registers, `MulSmi` and `Negate`, and each bit operator and shift
/// whose result is an int32 for every operand (not `>>>`).
fn is_int32_only(op: ep9_bytecode::Opcode) -> bool {
    use ep9_bytecode::Opcode as O;
    matches!(
        op,
        O::AddSmi
            | O::SubSmi
            | O::Inc
            | O::Dec
            | O::ToNumeric
            | O::ToNumber
            | O::ShiftRightLogical
            | O::ShiftRightLogicalSmi
    )
}

/// The LoadNamed, StoreNamed and DefineNamedOwn row of [`FunctionRef::site_use`] for the value
/// half `h` of the site: the handler of its one case, or its POLY_IC cell with 2 to 4 cases.
fn named_steps(h: u64) -> bool {
    use crate::ic::{POLY_CASES, pc};
    if !is_poly(h) {
        return handler_steps(h);
    }
    let handler = |i: usize| pc::CASES + i * pc::CASE + pc::HANDLER;
    (0..POLY_CASES).any(|i| handler_steps(crate::object::rd(crate::object::cell(h), handler(i))))
}

/// True for the value half of a site with 2 to 4 cases.
fn is_poly(h: u64) -> bool {
    crate::kinds::is_cell_bits(h) && crate::kinds::cell_kind(h) == crate::kinds::POLY_IC.get()
}

/// True for a handler (`ic.rs`) that no inline path of T1 text takes; false for no handler.
fn handler_steps(h: u64) -> bool {
    use crate::ic::{hc, hk, smi};
    if h >= crate::frame::int32_bits(0) {
        return int32_of(h) & smi::KIND_MASK == smi::SLOW;
    }
    crate::kinds::is_cell_bits(h)
        && crate::kinds::cell_kind(h) == crate::kinds::IC_HANDLER.get()
        && !matches!(
            crate::object::rd_i32(crate::object::cell(h), hc::KIND),
            hk::PROTO_LOAD | hk::MISSING | hk::ADD | hk::GLOBAL
        )
}

// ---- the sites whose table entry is no whole step in form T (T1-ACCESS, T1-STUB) ---------------

/// The last operand of each opcode that names a feedback slot, and the kind of the slot. The choice of a
/// function reads the site of each of its instructions, and the search in the operands took longer than
/// the reads.
pub(crate) static SLOT_OPERAND: [Option<(u8, ep9_bytecode::FeedbackSlotKind)>;
    ep9_bytecode::OPCODE_COUNT] = {
    let mut table = [None; ep9_bytecode::OPCODE_COUNT];
    let mut op = 0;
    while op < table.len() {
        let operands = ep9_bytecode::OPCODES[op].operands;
        let mut i = 0;
        while i < operands.len() {
            if let ep9_bytecode::OperandParam::Slot(kind) = operands[i].param {
                table[op] = Some((i as u8, kind));
            }
            i += 1;
        }
        op += 1;
    }
    table
};

impl FunctionRef<'_> {
    /// The kind, the key half and the value half of the last feedback slot that `insn` names; `None`
    /// with no vector or no slot.
    fn site(
        self,
        insn: &ep9_bytecode::Instruction<'_>,
    ) -> Option<(ep9_bytecode::FeedbackSlotKind, u64, u64)> {
        let (operand, kind) = SLOT_OPERAND[insn.opcode as usize]?;
        let v = crate::feedback::vector(self.fi)?;
        let slot = insn.operand(usize::from(operand)) as u32;
        (slot < crate::feedback::slot_count(v)).then(|| {
            let (key, value) = (
                crate::feedback::key(v, slot),
                crate::feedback::value(v, slot),
            );
            (kind, key, value)
        })
    }

    /// The samples of this function at the back edge `insn`, a `JumpLoop`, since it has its vector; 0 for
    /// another instruction. (`profile::record_jump_loop` counts the back edges that poll.)
    pub fn loop_polls(self, insn: &ep9_bytecode::Instruction<'_>) -> u32 {
        match self.site(insn) {
            Some((ep9_bytecode::FeedbackSlotKind::JumpLoop, _, n))
                if n >= crate::frame::int32_bits(0) =>
            {
                int32_of(n) as u32
            }
            _ => 0,
        }
    }

    /// True for a [`SiteUse::Step`] site of `GetNamedProperty`, `GetNamedPropertyStar` or
    /// `SetNamedProperty` whose slow cases are all getters or setters with bytecode: form T pushes
    /// their frames (`native::rt_access_push`), as for a call.
    pub fn accessor_site(self, insn: &ep9_bytecode::Instruction<'_>) -> bool {
        use crate::ic::{POLY_CASES, pc};
        use ep9_bytecode::FeedbackSlotKind as K;
        let Some((kind @ (K::LoadNamed | K::StoreNamed), _, h)) = self.site(insn) else {
            return false;
        };
        let load = kind == K::LoadNamed;
        let one = |h: u64| !handler_steps(h) || accessor_code(h, load);
        if !is_poly(h) {
            return handler_steps(h) && one(h);
        }
        let handler = |i: usize| pc::CASES + i * pc::CASE + pc::HANDLER;
        named_steps(h)
            && (0..POLY_CASES).all(|i| one(crate::object::rd(crate::object::cell(h), handler(i))))
    }

    /// True for a site that the code of T2 runs inline and T1 text does not: a keyed load or store whose keys
    /// were indexes and whose receivers were typed arrays of 1 element type with a plain form, or a named load
    /// whose one case is the `length` of typed arrays.
    pub fn view_site(self, insn: &ep9_bytecode::Instruction<'_>) -> bool {
        use crate::ic::{self, hk};
        use crate::profile::keyed;
        use ep9_bytecode::FeedbackSlotKind as K;
        match self.site(insn) {
            Some((K::LoadKeyed | K::StoreKeyed, _, value))
                if value >= crate::frame::int32_bits(0) =>
            {
                let bits = int32_of(value) as u32;
                let views = keyed::view_set(bits);
                bits & !keyed::VIEW_MANY == keyed::INDEX | keyed::OBJECT
                    && !views.is_empty()
                    && views != ep9_facts::ViewSet::MANY
            }
            Some((K::LoadNamed, _, h)) if crate::kinds::is_cell_bits(h) && !is_poly(h) => {
                let c = crate::object::cell(h);
                let getter = crate::object::rd_i32(c, ic::hc::KIND) == hk::GETTER;
                let id = getter.then(|| ic::holder_pair(c)).flatten();
                let id = id.map(crate::accessor::getter);
                let id = id.filter(|&f| crate::object::is_function(f));
                let id = id.map(|f| crate::object::function_info(f).function_id);
                id == Some(
                    crate::layout::FUNCTION_ID_BUILTIN | crate::layout::BUILTIN_TYPED_ARRAY_LENGTH,
                )
            }
            _ => false,
        }
    }

    /// True for a [`SiteUse::Step`] site of a keyed load, store or define whose keys were symbols on
    /// objects that are no Array, in a function inside a class with a private name: the access to a
    /// private name, which a routine of T1 text finds in the stub cache. (The symbol of a public key
    /// in such a class counts too. Elsewhere most symbol keys name a property of a prototype or a
    /// store, which the text does not have.)
    pub fn private_site(self, insn: &ep9_bytecode::Instruction<'_>) -> bool {
        use crate::profile::keyed;
        use ep9_bytecode::FeedbackSlotKind as K;
        const KEY: u32 = keyed::INDEX | keyed::NAME | keyed::SYMBOL | keyed::OTHER_KEY;
        const RECEIVER: u32 = keyed::ARRAY | keyed::OBJECT | keyed::STRING | keyed::PRIMITIVE;
        let Some((K::LoadKeyed | K::StoreKeyed | K::DefineKeyedOwn, _, bits)) = self.site(insn)
        else {
            return false;
        };
        bits >= crate::frame::int32_bits(0)
            && int32_of(bits) as u32 & (KEY | RECEIVER) == keyed::SYMBOL | keyed::OBJECT
            && self.sees_private_names()
    }

    /// True for a [`SiteUse::Step`] site of an `Add` that saw a string with a string or with a number, and no
    /// other pair but numbers: its step has a short body for them (`t1_step`).
    pub fn text_site(self, insn: &ep9_bytecode::Instruction<'_>) -> bool {
        use ep9_facts::BinaryHint;
        const OTHER: u8 =
            BinaryHint::ODDBALL.bits() | BinaryHint::BIGINT.bits() | BinaryHint::OTHER.bits();
        let Some((ep9_bytecode::FeedbackSlotKind::BinaryOp, _, bits)) = self.site(insn) else {
            return false;
        };
        insn.opcode == ep9_bytecode::Opcode::Add
            && bits >= crate::frame::int32_bits(0)
            && int32_of(bits) as u32 & u32::from(OTHER | BinaryHint::STRING.bits())
                == u32::from(BinaryHint::STRING.bits())
    }

    /// True if a scope around the function has a private name: `#x`. (No variable has such a name, and
    /// the hidden slots of a class are `#.brand`, `#.class-field-0` and so on.)
    fn sees_private_names(self) -> bool {
        let Some(u) = self.fi.loaded_unit() else {
            return false;
        };
        let unit = &u.unit;
        let first = unit.functions.get(self.fi.function_id as usize);
        let first = first.and_then(|f| f.outer_scope);
        let mut scopes = core::iter::successors(first, |s| unit.scopes[s.index()].outer);
        scopes.any(|s| {
            let mut slots = unit.scopes[s.index()].slots.iter();
            slots.any(|slot| {
                let name = &unit.strings[slot.name.index()];
                name.len() > 1
                    && name.code_unit(0) == u16::from(b'#')
                    && name.code_unit(1) != u16::from(b'.')
            })
        })
    }
}

/// True for the GETTER or SETTER handler `h` of an accessor with bytecode. The pair of an own accessor
/// is in the receiver, which the site does not keep: it counts as one with bytecode.
fn accessor_code(h: u64, load: bool) -> bool {
    use crate::ic::{hc, hk};
    if !crate::kinds::is_cell_bits(h)
        || crate::kinds::cell_kind(h) != crate::kinds::IC_HANDLER.get()
    {
        return false;
    }
    let c = crate::object::cell(h);
    if crate::object::rd_i32(c, hc::KIND) != if load { hk::GETTER } else { hk::SETTER } {
        return false;
    }
    crate::ic::holder_pair(c).is_none_or(|pair| {
        let f = if load {
            crate::accessor::getter(pair)
        } else {
            crate::accessor::setter(pair)
        };
        crate::object::is_function(f) && {
            let fi = crate::object::function_info(f);
            fi.is_bytecode() || (load && fi.leaf_key & !crate::leaf::GC_BIT == crate::leaf::GETTER)
        }
    })
}

// ---- the steps that run the T0 body (T1, H38 D8) ----------------------------------------------
//
// At the end of the file, so no cited line above moves.

macro_rules! lean_steps {
    ( []
      $( $(#[$doc:meta])* $name:ident = $code:literal, $snake:ident, acc: $acc:ident,
         flags: [$($flag:ident),*],
         operands: ($($oname:ident : $okind:ident $(($oparam:tt))?),*); )*
    ) => {
        /// True if a step of T1 code runs the T0 fast body of `op` with nothing around it
        /// (`interp::dsl::if_hot`). The step of another opcode is the whole generic one, which costs
        /// about 120 instructions more than T0.
        pub fn is_lean_step(op: ep9_bytecode::Opcode) -> bool {
            $( crate::interp::dsl::if_hot!($name {
                if op == ep9_bytecode::Opcode::$name {
                    return true;
                }
            } else {}); )*
            false
        }
    };
}
ep9_bytecode::for_each_opcode!(lean_steps[]);

// ---- the requests of a server, for the choice of the sampled tier (T1, H38 D8) ------------------
//
// A server runs a little JS for each request, then the kernel, the parser and the runtime. On some
// processors these fill the caches and the branch predictor, so the T1 text of a function has to come
// back from memory for each request. It pays only if the function runs often in 1 request. The host says
// where a request ends (`Isolate::request_ended`). In an isolate whose host never says so, nothing here
// does anything.
//
// A sample comes about each 10,000 units, that is once in some hundred requests, so the samples do not
// say how often a function runs in 1 request. A *look* counts it:
//
// ```text
// units      1111111111111111111111111111111111111       a call or a pass of a loop
// requests   |-----|--|---|------------|--|----|--|      (some hundred in a period)
// polls      ^period              ^^^^^^          ^
//                                 a look: from 1 poll to the end of the request each unit polls, and
//                                 each sample of the function is 1 run of it
//   it ran often enough before the end   -> the tier manager is asked again, and `runs_on` says yes
//   the request ends first               -> no; the next look comes some periods later
//   no request ended for QUIET units     -> the work is long: `runs_on` says yes, with no look
// ```
//
// A poll lands in a long request more often than in a short one, by their units, and a look says
// something about the request that runs now, not about the past. Only samples count as runs: units of
// the library (`Cx::poll_interrupt`) give none (H23, "Budget units and polls"). So a look cannot see a
// function whose runs are far apart, with very much work of the library between them. In long work the
// clock does: it counts each unit.

/// The units of 1 look after which the work counts as long: no request ended, so the next run of the
/// function is enough. The look ends after twice as many.
const LONG: u32 = 1000;
/// The polls of 1 look with no sample after which it ends: work of the library runs. It is enough for 16
/// runs with 64 units of the library in each. (With 512 a function that searches 2 short lists got no code
/// in a request with 100 calls of it: 14% fewer requests on a Neoverse N2. 4,096 won nothing more.)
const SILENT: u32 = 1024;
/// The units of the periods that began since the last end of a request, above which the work is long:
/// each function that the tier manager wants gets its code, with no look. The period of the poll itself
/// is one of them, so at least 1 whole period had no end of a request. (With 15,000 and with 40,000 the
/// same 8 handlers answered as many requests.)
const QUIET: i64 = 20_000;
/// The units after a look that said no before the next one, about 8 periods: a unit of a look costs some
/// times as much as another one.
const PAUSE: i64 = 80_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// No look.
    Off,
    /// The poll of a period came. If it samples a waiting function, or the call after it calls one,
    /// the look is for this function.
    Open,
    /// The look counts.
    On,
    /// The look is over. The next poll gives a full period, and it is no sample.
    Over,
}

/// The part of a sampled function at its sample. All but the last one come right after a poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// It polls at a call that it makes.
    Caller,
    /// It is called, and the call polled: 1 unit.
    Callee,
    /// It polls at the end of a pass of a loop: 1 unit.
    Loop,
    /// It is called with the last unit of a period: 1 unit. In a look a call that polled has 1 unit left,
    /// so it samples its callee a second time in this role (`slow::call`).
    Last,
}

/// What a sample does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    /// It adds to the hotness, and the tier manager sees it.
    Count,
    /// The tier manager sees it if the function waits.
    Ask,
    /// The function that the look is for ran often enough.
    Yes,
}

/// The state of the looks of an isolate.
#[derive(Debug)]
pub(crate) struct Look {
    /// The host names the ends of its requests.
    served: Cell<bool>,
    /// A function waits ([`TierState::Waiting`]).
    waits: Cell<bool>,
    phase: Cell<Phase>,
    /// The call that polls now sampled its caller, so the callee that comes next is its callee.
    caller: Cell<bool>,
    /// The poll that came last sampled a callee.
    callee: Cell<bool>,
    /// The poll that came last ended a look, so it is no sample.
    skip: Cell<bool>,
    /// The function of the look: the address of its FunctionInfo, 0 for none.
    function: Cell<usize>,
    /// The runs that it needs.
    runs: Cell<u32>,
    /// The units of the look, and its polls with no sample.
    units: Cell<u32>,
    silent: Cell<u32>,
    /// A clock: the units of all periods that began. (Periods are shorter when a GC is near, so their
    /// number says little.) The units of looks are not in it.
    clock: Cell<i64>,
    /// The clock at the last end of a request.
    ended: Cell<i64>,
    /// No look comes before this time.
    next: Cell<i64>,
    /// Where the loop that polls goes on (`opt.rs`); 0: as it is.
    go_on: Cell<usize>,
    /// The frame whose text left for that; 0: none.
    moved: Cell<usize>,
    /// The poll is one of optimized text.
    optimized: Cell<bool>,
    /// The poll is one of text.
    text: Cell<bool>,
    /// The polls of Rust code since the last poll of bytecode or text ([`Look::each_unit`]).
    rust_polls: Cell<u32>,
    /// The isolate has more than 1 realm.
    realms: Cell<bool>,
}

impl Look {
    pub(crate) const fn new() -> Look {
        Look {
            served: Cell::new(false),
            waits: Cell::new(false),
            phase: Cell::new(Phase::Off),
            caller: Cell::new(false),
            callee: Cell::new(false),
            skip: Cell::new(false),
            function: Cell::new(0),
            runs: Cell::new(0),
            units: Cell::new(0),
            silent: Cell::new(0),
            clock: Cell::new(0),
            ended: Cell::new(0),
            next: Cell::new(0),
            go_on: Cell::new(0),
            moved: Cell::new(0),
            optimized: Cell::new(false),
            text: Cell::new(false),
            rust_polls: Cell::new(0),
            realms: Cell::new(false),
        }
    }

    /// The host ends a request.
    pub(crate) fn request_ended(&self) {
        self.served.set(true);
        self.ended.set(self.clock.get());
        if matches!(self.phase.get(), Phase::Open | Phase::On) {
            self.end();
        }
    }

    /// The look ends, and the function did not run often enough.
    fn end(&self) {
        if self.phase.replace(Phase::Over) == Phase::On {
            self.next.set(self.clock.get() + PAUSE);
        }
    }

    /// No request ended for so long that the work is not a short request.
    fn long(&self) -> bool {
        self.clock.get() - self.ended.get() > QUIET
    }

    /// A period of `units` begins: gives `units`.
    #[inline(always)]
    pub(crate) fn period(&self, units: i64) -> i64 {
        self.clock.set(self.clock.get() + units);
        units
    }

    /// A poll: the units until the next one, or `None` for a period.
    #[inline(always)]
    pub(crate) fn poll(&self) -> Option<i64> {
        if self.served.get() {
            self.poll_served()
        } else {
            None
        }
    }

    #[cold]
    #[inline(never)]
    fn poll_served(&self) -> Option<i64> {
        self.callee.set(false);
        self.skip.set(false);
        match self.phase.get() {
            Phase::Off => {
                if !self.waits.get() || self.clock.get() < self.next.get() {
                    return None;
                }
                self.function.set(0);
                self.phase.set(Phase::Open);
                return Some(1);
            }
            Phase::Open if self.function.get() != 0 => {
                self.units.set(0);
                self.silent.set(0);
                self.phase.set(Phase::On);
                return Some(1);
            }
            Phase::On => {
                // A sample of this poll takes it back (`unit`).
                let silent = self.silent.get() + 1;
                self.silent.set(silent);
                if silent <= SILENT {
                    return Some(1);
                }
                self.end();
            }
            Phase::Open | Phase::Over => {}
        }
        self.phase.set(Phase::Off);
        self.skip.set(true);
        None
    }

    /// What the sample of `fi` in the part `role` does.
    fn sampled(&self, fi: &FunctionInfo, role: Role) -> Option<Use> {
        if !self.served.get() {
            return Some(Use::Count);
        }
        if role == Role::Callee {
            self.callee.set(true);
        }
        let last = role == Role::Last;
        match self.phase.get() {
            Phase::Off if self.skip.get() && !last => None,
            Phase::Off => Some(Use::Count),
            // The second sample of the callee of 1 call.
            Phase::Open | Phase::On if last && self.callee.get() => None,
            Phase::Open if last => Some(Use::Ask),
            Phase::Open => Some(Use::Count),
            Phase::On if role != Role::Caller => self.unit(fi),
            Phase::On | Phase::Over => None,
        }
    }

    /// 1 unit of the look: a call of `fi`, or a pass of a loop of it.
    fn unit(&self, fi: &FunctionInfo) -> Option<Use> {
        self.silent.set(self.silent.get().saturating_sub(1));
        let units = self.units.get() + 1;
        self.units.set(units);
        if core::ptr::from_ref(fi).addr() == self.function.get() {
            let runs = self.runs.get().saturating_sub(1);
            self.runs.set(runs);
            if runs == 0 || units > LONG {
                self.phase.set(Phase::Over);
                return Some(Use::Yes);
            }
        }
        if units >= 2 * LONG {
            self.end();
        }
        None
    }
}

/// The sample of `fi` in the part `role`: nothing but 1 test with no tier table.
///
/// When `same_as_caller` is true, the caller half of this same call poll already counted `fi` with no
/// bytecode in between, so a second `Use::Count` sample is skipped (it would consume an `AGAIN` wait or
/// skip a recording period before `fi` ran under the mark). `Look::sampled` still runs so server looks
/// keep `callee` and count `Phase::On` units (`Use::Yes`).
#[inline(always)]
fn sample_as(rt: &Runtime, fi: &FunctionInfo, reason: HotReason, role: Role, same_as_caller: bool) {
    if let Some(table) = rt.exec.get().tier_table()
        && (!crate::unit_hot::looks(rt) || rt.exec.get().polls_each_unit())
        && let Some(used) = rt.look.sampled(fi, role)
        && !(same_as_caller && used == Use::Count)
    {
        sample_slow(rt, table, fi, reason, used);
    }
}

impl TierCx<'_> {
    /// Asks if `f` runs `runs` more times before the request of the host ends (a call of it is 1 run,
    /// and a pass of a loop in it).
    ///
    /// Always yes in an isolate whose host never named the end of a request
    /// ([`Isolate::request_ended`](crate::Isolate::request_ended)). In a server the answer needs a
    /// look, so the first one is no: the state of `f` is [`TierState::Waiting`] from then on, and when a
    /// look finds the runs, the hook is called for `f` again and the answer is yes. In long work (no
    /// request ended for some time: a timer, a computation, a large request) the answer is yes too.
    pub fn runs_on(&self, f: FunctionRef<'_>, runs: u32) -> bool {
        let look = &self.rt.look;
        if self.yes || !look.served.get() || look.long() {
            return true;
        }
        let word = TierWord(f.fi.tier.get());
        set_word(self.rt, f.fi, word.with_state(TierState::Waiting).0);
        look.waits.set(true);
        if look.phase.get() == Phase::Open {
            look.function.set(f.id());
            look.runs.set(runs);
        }
        false
    }
}

/// (`debug/park.rs`) Whether a tier installed code for `fi`.
pub(crate) fn installed(fi: &FunctionInfo) -> bool {
    TierWord(fi.tier.get()).state() == TierState::Installed
}

/// (`unit_hot.rs`) The slot of `fi` has code of its unit now. With a tier manager that counts as T1 code.
pub(crate) fn got_unit_code(rt: &Runtime, fi: &FunctionInfo) {
    if rt.exec.get().tier_table().is_some() {
        let word = TierWord(fi.tier.get()).with_state(TierState::Installed);
        set_word(rt, fi, word.0);
    }
}

/// (`unit_hot.rs`) `fi` lost the code of its unit for good and runs its bytecode: with a tier manager it starts
/// as a function of no unit.
pub(crate) fn lost_unit_code(rt: &Runtime, fi: &FunctionInfo) {
    if rt.exec.get().tier_table().is_some() {
        set_word(rt, fi, 0);
    }
}

/// (`debug/park.rs`) The code of `fi` is out of its slot for good: it can get hot again.
pub(crate) fn forget(rt: &Runtime, fi: &FunctionInfo) {
    let word = TierWord(fi.tier.get()).with_state(TierState::Idle);
    set_word(rt, fi, word.0);
}

// ---- T1 code that ends (H38-Q4) -----------------------------------------------------------------

mod end;
pub use end::{CodeUse, ENDED, ENDS_MAX, Round};

// ---- the second code of a function (T2) ---------------------------------------------------------

mod opt;
pub(crate) use opt::exited;
pub use opt::{
    ARRAY_NEXT, CellRoots, LiveAccess, LiveCells, LiveNew, LiveRow, LiveRows, LiveTarget, SlotCode,
    TargetIs,
};
pub(crate) use opt::{after_text_poll, is_unit_code, moved, text_polls};

// ---- the jumps out of the code range (`ep9_tier` `far.rs`) ------------------------------------
// At the end of the file, so no line above moves.

/// A text next to T1 text, which goes on to the program text through 1 branch: the table calls, the exits
/// and the leaves of T1 text take it in an isolate with
/// [`ExecOptions::far_jumps`](crate::ExecOptions::far_jumps).
///
/// | At | Text |
/// |---|---|
/// | 0 | the exit: the 1 branch |
/// | [`STUB_LEN`](Self::STUB_LEN) `* (1 + i)` | a stub for table entry `i` |
/// | [`REALMS`](Self::REALMS) | a stub for the entry of a site in an isolate with more realms |
/// | [`LEAVE`](Self::LEAVE) | the leave of a site to T0 (`t1_call.rs`) |
#[derive(Debug, PartialEq, Eq)]
pub struct FarJumps {
    text: usize,
}

impl FarJumps {
    /// The entries of the RuntimeTable.
    pub const ENTRIES: usize = RT_ENTRIES;
    /// The bytes of the exit, and of each stub.
    pub const STUB_LEN: usize = 16;
    /// The place of the stub for `layout::CX_SITE_REALMS`.
    pub const REALMS: usize = Self::STUB_LEN * (1 + RT_ENTRIES);
    /// The place of the leave of a site to T0.
    pub const LEAVE: usize = Self::REALMS + Self::STUB_LEN;
    /// The bytes of the text.
    pub const LEN: usize = Self::LEAVE + 4 * Self::STUB_LEN;

    /// The table with the text at `text`.
    ///
    /// # Safety
    /// The exit jumps to the address in x17. Stub `i` jumps to entry `i` of the table at
    /// `layout::CX_RUNTIME_TABLE` of the isolate register, and the stub at [`REALMS`](Self::REALMS) to the
    /// address in the word `layout::CX_SITE_REALMS`; both change x17 only, and not the stack. The other one is
    /// the text of [`FarJumps::site_text`], and a jump to the address in x16 that changes x17 only. The text
    /// stays mapped and unchanged for as long as the process runs.
    pub const unsafe fn new(text: usize) -> FarJumps {
        FarJumps { text }
    }

    /// The text for [`LEAVE`](Self::LEAVE), without the jump at its end; empty but on aarch64.
    pub fn site_text() -> &'static [u32] {
        crate::t1_call::far_text()
    }

    /// The stub that the sites call in an isolate with more realms.
    pub(crate) const fn realms(&self) -> usize {
        self.text + Self::REALMS
    }

    /// Puts the addresses of this text into the words of [`CxWords::rt_inline`].
    fn write(&self, words: &mut [usize; RT_INLINE_CAP]) {
        // `RT_STEPS` holds a data pointer (`&step_op::TABLE`), not a function pointer,
        // so unit-style `step_stub` code (compiled with `cx_far_exit == 0`) dereferences it directly.
        const STEPS: usize = crate::layout::RT_STEPS / size_of::<usize>();
        for (i, word) in words[..RT_ENTRIES].iter_mut().enumerate() {
            if i != STEPS {
                *word = self.text + Self::STUB_LEN * (1 + i);
            }
        }
        words[LEAVE_WORD] = self.text + Self::LEAVE;
        words[EXIT_WORD] = self.text;
    }
}

impl TierCx<'_> {
    /// True if the isolate has [`FarJumps`]: then an exit of T1 text goes through the word
    /// `layout::CX_FAR_EXIT`. (The options of an isolate are written once, before its `Cx` is made.)
    pub fn far_jumps(&self) -> bool {
        self.rt.exec.get().jumps().is_some()
    }
}

// ---- the records of T0 under the feedback mode `window` (H16, the part "recording policy") -------
//
// In a run with T1 two readers use the type records of a site: the question for code
// (`FunctionRef::site_use`), which comes at the samples 2, 4, 8 and so on of a function and once more when its
// calls become direct ones, and T1 text, which runs a case in line only when its site has the record of it.
// With `Feedback::FULL` T0 pays for each record of each function in the whole run. With `Feedback::WINDOW` it
// has the handlers with no record code, and the cold bodies record in a function while one of the two needs that:
//
// ```text
// samples of the function    0     1     2     3     4 to 6   7     8 to 14   15   ..   with code
// the cold bodies record     no    yes   no    yes   no       yes   no        yes       yes, in T0 and in the
//                                    question    question        question     question  steps of T1 text
// ```
//
// So the records are from the time right before a question at a power of 2, and a function that stays in T0
// pays for 1 period in 2, in 4, in 8 and so on, 16 at most until its count goes on at the half. A hot function
// has the more of these records, as each unit of its runs is in one of its periods.
//
// One question comes at any sample: the calls of the function became direct ones (`Ask::Direct` in the tier).
// The period before it can have no mark. If a cold body had a case in that period, the case is not in the records
// (`MISSED`, `profile::case_records_at`), and a function that would get code waits: it records for 1 period, and
// the next direct call asks again ([`TierCx::waits_for_records`]). If none had, the records that are there
// answer, also old ones: a site that found its new case in an inline cache or in the stub cache went on in the
// fast body, and nothing says that it changed. (Without the wait, a helper that compares the elements of arrays
// and then, from T1 code, the characters of texts gets the code of the old records, and that is slower than T0.)
//
// With code: a case that is new for a site leaves the text for a step, and the step records it. So a site
// takes 1 step for each case and then none, however late the case comes, because the record of a site comes to
// an end: an operator, a compare, `typeof` and a keyed access only add bits, and a site has less than 32 of them;
// a call counts, and its key goes from none to a function and from there to the hole (2 or more), as the shape of
// `for-in` does; a closure counts to 2. Without this a case that came after the code would take a step at every
// run. (An earlier form was so, and a program of hash maps lost 13% of its time.)
//
// The fast bodies never record: they are the ones of `ics_only`. What they would record is a number that is
// no int32, a compare of two texts, a callee with bytecode (a host function takes the cold body) and the like.
// For the question almost all of it is a case that runs in line, with a record or without. There are 3 exceptions:
//
// - A double at an operator that T1 text has in line for an int32 only (`x + 1`, `x++`, `x >>> y`). `full` counts
//   such a site as a step, `window` as one that runs in line, so a function of these can get code. That is good for
//   `x + 1` and `x++`. A small function of nothing but `x >>> y` can take longer in its code than in T0, by the
//   processor (H38, "Tuning", has the numbers).
// - The proof that a block ran. A block with named loads from numbers, doubles and calls of functions with bytecode
//   has records under `full` and none here (`FunctionRef::quiet_site`).
// - A store into a typed array of a fixed length (`keyed_ic::set_fixed_view`). T1 text has no form in line for
//   it, so `full` counts such a site as a step and `window` as one that runs in line. A function that fills or
//   copies bytes can get code (in form T first), where `full` leaves it in T0. That is good for most of them (H38,
//   "Tuning").
//
// The inline caches fill as in each mode, and so does the count of the loop polls (`profile::record_jump_loop`).

/// Writes the tier word of `fi`, and under the feedback mode `window` what it says of the records.
pub(crate) fn set_word(rt: &Runtime, fi: &FunctionInfo, word: u32) {
    fi.tier.set(word);
    if crate::exec::feedback_mode(rt) == Feedback::WINDOW {
        fi.records.set(mark_of(TierWord(word)));
    }
}

/// True if a function with this word records under the feedback mode `window` (the table above).
fn needs_records(word: TierWord) -> bool {
    let n = word.hotness();
    match word.state() {
        TierState::Installed => true,
        // The next sample has a question: n + 1 is a power of 2.
        TierState::Idle | TierState::Waiting => n != 0 && n & (n + 1) == 0,
        TierState::Refused => false,
    }
}

// The bits of `FunctionInfo::records`. A function of an `ics_only` isolate has none of them, one of a `full`
// isolate has `RECORDS` only.

/// Its cold bodies and its steps leave records now.
pub(crate) const RECORDS: u8 = 1;
/// The mode is `window`: `RECORDS` comes and goes with the samples.
const WINDOW: u8 = 2;
/// A cold body had a case that is not in the records, in the period that runs now ([`needs_records`] says no).
pub(crate) const MISSED: u8 = 4;
/// The last question for code waits for the records of the period that runs now.
const AGAIN: u8 = 8;

/// The mark of a function with this word under `window`.
fn mark_of(word: TierWord) -> u8 {
    WINDOW | if needs_records(word) { RECORDS } else { 0 }
}

/// The mark of a debug copy whose function has the mark `mark`: a copy has no vector and no sample
/// (`FunctionInfo::debug_twin`).
pub(crate) fn copy_mark(mark: u8) -> u8 {
    mark & WINDOW
}

/// The mark of a new function with bytecode.
pub(crate) fn first_mark(rt: &Runtime) -> u8 {
    match crate::exec::feedback_mode(rt) {
        Feedback::FULL => RECORDS,
        Feedback::WINDOW => WINDOW,
        _ => 0,
    }
}

impl TierCx<'_> {
    /// True if `f` had a case in the period before this sample that its records do not have (the feedback mode
    /// `window`). Then `f` records in the next period, and a later sample says so ([`TierCx::records_came`]).
    pub fn waits_for_records(&self, f: FunctionRef<'_>) -> bool {
        let missed = self.mark & MISSED != 0;
        if missed {
            f.fi.records.set(WINDOW | RECORDS | AGAIN);
        }
        missed
    }

    /// True at the first sample at a call after [`TierCx::waits_for_records`] said yes.
    pub fn records_came(&self) -> bool {
        self.mark & AGAIN != 0
    }
}

impl FunctionRef<'_> {
    /// True for a [`SiteUse::Plain`] site of an operator, a compare or a call under the feedback mode `window`:
    /// it can have run with doubles or with callees with bytecode, of which this mode keeps no record. (Under
    /// `full` such a site is `Plain` only if it never ran, or with int32s only.)
    pub fn quiet_site(self, insn: &ep9_bytecode::Instruction<'_>) -> bool {
        use ep9_bytecode::FeedbackSlotKind as K;
        self.fi.records.get() & WINDOW != 0
            && insn.opcode != ep9_bytecode::Opcode::Construct
            && matches!(
                self.site(insn),
                Some((K::BinaryOp | K::CompareOp | K::Call, ..))
            )
    }
}

/// True if the isolate samples for a tier.
pub(crate) const fn samples(exec: &crate::exec::ExecOptions) -> bool {
    exec.tier_table().is_some() && matches!(exec.tier_start(), TierStart::Sampled)
}

// ---- the loop entry of T1 code (H38 D5; plan 13, T12) -------------------------------------------
//
// A function that is entered once and loops gets its code while it runs. The T0 frame is the frame of T1
// code too, so it goes on there at the header of its loop, and nothing moves:
//
// ```text
// JumpLoop, units out --> slow::interrupt_at      the GC, the interrupts, the debugger, the vector, the
//                                                 sample (it can make the code)
//                     --> slow::after_loop_poll   the copy of a debugger, else loop_entry:
//                           code of a unit (no tier)                 the entry in the unit, if the frame shows
//                                                                    what it needs (`unit_hot::loop_entry`)
//                           no tier table                            the header in T0 (2 tests)
//                           no form T code, a debugger, the match loop    the same
//                           on_osr: no entry for the header, or the frame does not show what it needs
//                                                                    the same; the next poll asks again
//                           else                                     R in the text of the code
//                     --> cx.table[*R] = the handler of stub 0xFB (`t1_call::resume_site`) --> behind R
// ```
//
// - The state is that of a `JumpLoop` in T1 text: each register is in the frame and the accumulator holds
//   nothing that an instruction reads. No GC point comes between the poll and the text.
// - A frame that left the text (a caught throw, a guard) comes back the same way, one poll later.
// - The frame names its function, so a round (`tier/end.rs`) keeps the code while the frame lives.
// - The match loop has no way into a text (`native::resume_pc` reads a call there), and form N has no entry.

/// Where the loop of the T0 frame `fp` goes on after its poll: at `pc`, its header, or at an entry of the T1
/// code of the function (a resume marker).
#[inline(always)]
pub(crate) fn loop_entry(cx: &crate::interp::Cx, fp: *mut u64, pc: *const u8) -> *const u8 {
    let unit = crate::unit_hot::came_with_the_vector(crate::error::FrameRef(fp).info());
    match cx.rt().exec.get().tier_table() {
        _ if unit => into_unit_text(cx, fp, pc),
        None => pc,
        Some(table) => into_text(cx, table, fp, pc),
    }
}

/// [`loop_entry`] for a function with code of a unit (`unit_hot.rs`): the loops are in the unit.
#[cold]
#[inline(never)]
fn into_unit_text(cx: &crate::interp::Cx, fp: *mut u64, pc: *const u8) -> *const u8 {
    let rt = cx.rt();
    let fi = crate::error::FrameRef(fp).info();
    if cx.dispatch == crate::Dispatch::Match || crate::debug::connected(rt) {
        return pc;
    }
    // A frame that runs the debug copy has no code. Its `pc` is no address of `fi`.
    let to = (fi.offset_of(pc)).and_then(|header| crate::unit_hot::loop_entry(rt, fi, header));
    to.map_or(pc, core::ptr::with_exposed_provenance)
}

#[cold]
#[inline(never)]
fn into_text(
    cx: &crate::interp::Cx,
    table: &'static TierHooks,
    fp: *mut u64,
    pc: *const u8,
) -> *const u8 {
    let rt = cx.rt();
    let to = rt.look.go_on.take();
    let fi = crate::error::FrameRef(fp).info();
    if !installed(fi)
        || !crate::native::is_threaded(fi)
        || cx.dispatch == crate::Dispatch::Match
        || crate::debug::connected(rt)
    {
        return pc;
    }
    // A frame that runs the debug copy has no code. Its `pc` is no address of `fi`.
    let Some(header) = fi.offset_of(pc) else {
        return pc;
    };
    if to != 0 {
        return core::ptr::with_exposed_provenance(to);
    }
    let mut state = rt.tier_state.take();
    let pending = Cell::new(0);
    let mut tier = TierCx {
        rt,
        frame: fp.addr(),
        offset: crate::error::FrameRef(fp).saved_offset(),
        state: &mut state,
        pending: &pending,
        yes: false,
        mark: fi.records.get(),
    };
    let to = (table.on_osr)(&mut tier, FunctionRef::of(fi), header);
    rt.tier_state.set(state);
    if to == 0 {
        return pc;
    }
    core::ptr::with_exposed_provenance(to)
}

impl FunctionRef<'_> {
    /// The address of the first byte of the code in its dispatch slot, if that is T1 code.
    pub fn code_start(self) -> Option<usize> {
        installed(self.fi).then(|| self.fi.slot.entry())
    }

    /// True if the code in its slot is the baseline code of its unit: T1 text that another program made. It counts
    /// and records as T1 code.
    pub fn has_unit_code(self) -> bool {
        crate::unit_hot::came_with_the_vector(self.fi) && !crate::unit_hot::optimized(self.fi)
    }
}

impl TierCx<'_> {
    /// True if the frame of the sample runs `f`: `f` polls, at a loop or at a call that it makes. False for
    /// a function that the frame calls (but one that calls itself).
    pub fn runs(&self, f: FunctionRef<'_>) -> bool {
        let fp = self.rt.stack().fp();
        !fp.is_null() && core::ptr::eq(crate::error::FrameRef(fp).info(), f.fi)
    }

    /// Where the running frame, which polls in T0 at the end of a pass of the loop of `f` at `header`, goes on in
    /// the baseline code of the unit of `f`: the address of a resume marker, for [`TierHooks::on_osr`]. 0: the
    /// unit has none, or the frame does not show what the code takes for true.
    pub fn unit_loop(&self, f: FunctionRef<'_>, header: u32) -> usize {
        crate::unit_hot::baseline_loop(self.rt, f.fi, header).unwrap_or(0)
    }

    /// `f` leaves the optimized code of its unit, which writes no records, for its baseline code or its bytecode.
    /// False: it runs other code.
    pub fn leave_unit(&mut self, f: FunctionRef<'_>) -> bool {
        crate::unit_hot::leave(self.rt, f.fi)
    }

    /// True if the receiver of the running frame is a cell.
    pub fn receiver_is_cell(&self) -> bool {
        frame_receiver_is_cell(self.rt)
    }

    /// True if the context `depth` hops out from the register operand `from` of the running frame (`None`: from
    /// its current context) is there, with each one on the way, and has `slots` slots at least.
    pub fn has_context(&self, from: Option<i32>, depth: u32, slots: u32) -> bool {
        frame_has_context(self.rt, from, depth, slots)
    }
}

/// [`TierCx::receiver_is_cell`] of the top frame of `rt`.
pub(crate) fn frame_receiver_is_cell(rt: &Runtime) -> bool {
    operand(rt, -1).is_some_and(crate::kinds::is_cell_bits)
}

/// [`TierCx::has_context`] of the top frame of `rt`.
pub(crate) fn frame_has_context(rt: &Runtime, from: Option<i32>, depth: u32, slots: u32) -> bool {
    let first = match from {
        Some(r) => operand(rt, r),
        None => word(rt, slot::CONTEXT),
    };
    let mut at = first.filter(|&c| crate::object::is_context(c));
    for _ in 0..depth {
        at = at.map(crate::object::context_previous);
        at = at.filter(|&c| crate::object::is_context(c));
    }
    let last = slots.checked_sub(1);
    at.is_some_and(|c| last.is_none_or(|i| crate::object::context_get(c, i).is_some()))
}

/// The register operand `r` of the running frame, if its function has it.
fn operand(rt: &Runtime, r: i32) -> Option<u64> {
    let fi = crate::error::FrameRef(top(rt)?).info();
    // The receiver is -1 and parameter `i` is -2 - i.
    let known = match u32::try_from(r) {
        Ok(r) => r < fi.register_count,
        Err(_) => r.unsigned_abs() <= 1 + fi.parameter_count,
    };
    known.then(|| word(rt, crate::interp::dsl::R::from_operand(r).0))?
}

/// Word `i` of the running frame: a header slot, or a register that the caller tested.
fn word(rt: &Runtime, i: isize) -> Option<u64> {
    let fp = top(rt)?;
    // SAFETY: the top frame of the isolate is live for the whole poll, which runs no JS. Its header,
    // its receiver, the parameters of its function and its registers are written words of the VM stack.
    Some(unsafe { *fp.offset(i) })
}

/// The top frame, if it runs bytecode.
fn top(rt: &Runtime) -> Option<*mut u64> {
    let fp = rt.stack().fp();
    (!fp.is_null() && crate::error::FrameRef(fp).info().is_bytecode()).then_some(fp)
}
