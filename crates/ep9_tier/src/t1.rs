//! The T1 hook tables and the library `on_hot` (the T1 S4 design, section 12: "the TierHooks
//! table: on_hot = request -> translate -> finalize_jit -> publish"; H38 D6, D8, R10, R14).
//! `crate::exec_options` installs one of the 4 tables: sampled or forced, for form N or form T.
//!
//! ```text
//! on_hot (SAMPLED: LoopPoll, CallPoll and DispatchCall only, H38 D8, and only a function that
//!         `crate::choose` picks; FORCED: every offer)
//!   offer: skip a function that is not Idle (installed or refused) or has no vector (R10)
//!   compile:
//!     the process permit has no T1 (crate::permit)                                   13 PERMIT
//!     CompileRequest (the form of the table, DataReg::Vector) -> ep9_baseline::translate  refusal 1-7
//!     Held::take                                                                     8 STATE
//!       unwind rows -> UnwindSpec                                                    11 WRITE
//!       held.reserve_pending                                                         9 SPACE
//!       finalize_jit at the reserved address                                         10 FINALIZE
//!       write + close, register_unwind                                               11 WRITE
//!       publish_form (D6: registry, profiler no-op, slot last)                       12 PUBLISH
//!     held.put_back (on every path after the take)
//!   Ok: COMPILED + 1     Err(cause): TierCx::refuse(f, cause), REFUSED[cause] + 1
//! on_osr (form T, both tiers): the T0 frame of a loop polls and its function has code
//!   enter_loop: the entry for this header, and the frame shows what the text needs -> its address
//! ```
//!
//! The control form (H38 D2; the CALL car). A hook cannot ask the isolate for its dispatch, so
//! the form comes with the table ([`control_for`]):
//!
//! | Host | Dispatch of the isolate | Form | Why |
//! |---|---|---|---|
//! | any | Sibling or Become | T | a JS call from T1 code to T1 code is a frame push and a jump: no native level per JS call |
//! | any | Match | N | form T code never runs under the match loop (`ep9_vm` `tier.rs`) |
//!
//! A wrong pair is safe: a form T table under the match loop runs the bytecode in T0; form N
//! code runs under every dispatch.
//!
//! This module has no panic of its own: a release build aborts on a panic (H23), and a debug
//! build would leak the tier state (`Held`). Every failure it sees is a refusal with a cause;
//! the function runs in T0. The callees still assert facts of the translator and of the D6
//! order: on Windows, `UnwindInfoBuilder` asserts the prolog order and the alloc size; the
//! publish sink (`vm.rs`) asserts the D6 order, and a `Held` deref asserts a held state. The
//! translator of today meets each one (a fixed prolog; `publish` keeps the D6 order).

use core::sync::atomic::Ordering;
use std::sync::OnceLock;

use ep9_baseline::ops::{PolyFacts, SmiField, UnwindReg, UnwindRow};
use ep9_baseline::{
    Arch, CallSiteFacts, CompileRequest, ContextNeed, Control, DataReg, GeneratorFacts, HeapFacts,
    IcFacts, LengthFacts, LoopEntry, ModuleFacts, NumberFacts, ProtoFacts, RtEntries,
    SHARED_ROUTINE_COUNT, SiteTexts, StoreFacts, TestControls, Translation, ValueBits, VmLayout,
    shared_routines, translate, translate_shared,
};
use ep9_masm::{JitEnv, finalize_jit};
use ep9_platform::CodeRange;
use ep9_platform::jit::{OwnedCodeMemory, WxMode};
use ep9_vm::layout;
use ep9_vm::tier::{CodeForm, FunctionRef, HotReason, TierCx, TierHooks, TierState};
use ep9_vm::{Dispatch, Value};

use crate::choose::{RUNS, pays};
use crate::exec::{
    CAUSES, COMPILED, ENTERED, LARGEST_TEXT, LOOPS, REFUSED, REFUSED_TEXT, ROUNDS, TEXT,
    TEXT_BY_CLASS,
};
use crate::space::{Closed, CodeSpace, UnwindSpec};
use crate::vm::{Held, LoopPlace, PendingReserve, publish_form};

/// The target of the code.
#[cfg(target_arch = "aarch64")]
pub(crate) const HOST: Arch = Arch::A64;
/// The target of the code.
#[cfg(target_arch = "x86_64")]
pub(crate) const HOST: Arch = Arch::X64;

/// Refusal: the slot holds the state of another tier manager.
pub(crate) const CAUSE_STATE: u8 = ep9_baseline::Refusal::LAST_CAUSE + 1;
/// No refusal but a delay (`TierCx::later`): no room in the code memory of the isolate or of the
/// process, also after a round (H38-Q4, `crate::end`).
pub(crate) const CAUSE_SPACE: u8 = CAUSE_STATE + 1;
/// Refusal: `finalize_jit` failed.
pub(crate) const CAUSE_FINALIZE: u8 = CAUSE_SPACE + 1;
/// Refusal: the unwind rows have no host form, or the write, the close or the unwind
/// registration failed.
pub(crate) const CAUSE_WRITE: u8 = CAUSE_FINALIZE + 1;
/// Refusal: the publish failed (the VM refused the registry step).
pub(crate) const CAUSE_PUBLISH: u8 = CAUSE_WRITE + 1;
/// Refusal: the process permit has no T1 (doc 13 L-P; `crate::permit`).
pub(crate) const CAUSE_PERMIT: u8 = CAUSE_PUBLISH + 1;

const _: () = assert!((CAUSE_PERMIT as usize) < CAUSES && CAUSE_PERMIT <= ep9_vm::tier::CAUSE_MAX);
// The causes from `ENDED` on count the ends of a function (`TierWord::ends`).
const _: () = assert!(CAUSE_PERMIT < ep9_vm::tier::ENDED);

// The permit has the cfg of this module (doc 13 M-R2): it names T1 and its BUILD allows T1
// here. With the assert of the no-T1 `exec::with_hooks`, a `HAS_T1` (and so a BUILD) with
// another cfg than this module is a build error. A wider cfg on `Permit::T1` alone is not: that
// permit allows no T1 in a build with no T1, because `allows_t1` reads `HAS_T1`.
const _: () =
    assert!(crate::permit::Permit::T1.allows_t1() && crate::permit::Permit::BUILD.allows_t1());

/// The table of `--tier=baseline` (`TierStart::Sampled`) with form N code.
pub(crate) static SAMPLED: TierHooks = TierHooks {
    on_hot: |cx, f, reason| on_hot_sampled(cx, f, reason, Control::Nested),
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// [`SAMPLED`] with form T code.
pub(crate) static SAMPLED_T: TierHooks = TierHooks {
    on_hot: |cx, f, reason| on_hot_sampled(cx, f, reason, Control::Threaded),
    on_osr: enter_loop,
    on_invalidate: |_, _| {},
};

/// The table of `--force-tier=baseline` (`TierStart::FirstEntry`) with form N code. The forced
/// tier takes every offer (the vector at the first call, the first entry).
pub(crate) static FORCED: TierHooks = TierHooks {
    on_hot: |cx, f, _| offer(cx, f, Control::Nested),
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// [`FORCED`] with form T code.
pub(crate) static FORCED_T: TierHooks = TierHooks {
    on_hot: |cx, f, _| offer(cx, f, Control::Threaded),
    on_osr: enter_loop,
    on_invalidate: |_, _| {},
};

/// The control form of the code for an isolate with the dispatch `dispatch` on this host (the
/// table of the module docs).
pub(crate) fn control_for(dispatch: Dispatch) -> Control {
    if dispatch == Dispatch::Match {
        Control::Nested
    } else {
        Control::Threaded
    }
}

/// The hook table of the forced (`force`) or the sampled tier that makes code of the form
/// `control`.
pub(crate) fn hooks(force: bool, control: Control) -> &'static TierHooks {
    match (force, control) {
        (false, Control::Nested) => &SAMPLED,
        (false, Control::Threaded) => &SAMPLED_T,
        (true, Control::Nested) => &FORCED,
        (true, Control::Threaded) => &FORCED_T,
    }
}

/// H38 D8: a function with a vector that runs at a budget poll is hot. It gets T1 code if
/// `crate::choose` finds that the code pays; if not, it stays Idle for the later samples. In a server
/// it also has to run [`RUNS`] times in 1 request: until then it waits, and each look asks again.
pub(crate) fn on_hot_sampled(
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    reason: HotReason,
    control: Control,
) {
    let hot = matches!(
        reason,
        HotReason::LoopPoll | HotReason::CallPoll | HotReason::DispatchCall
    );
    let wanted = match f.tier().state() {
        TierState::Idle => {
            hot && hot_again(f) && f.has_vector() && (chosen(f) || pays(cx, f, reason, control))
        }
        TierState::Waiting => hot,
        TierState::Installed | TierState::Refused => false,
    };
    if wanted && cx.runs_on(f, RUNS) {
        offer(cx, f, control);
    } else {
        #[cfg(target_os = "linux")]
        if let Some(tier) = cx
            .state()
            .as_deref_mut()
            .and_then(|s| s.downcast_mut::<crate::vm::IsolateTier>())
        {
            tier.note_idle_poll(shared_stubs_if_init(control).map(|s| &s.mem));
        }
    }
}

/// `TierHooks::on_osr` of form T (H38 D5): the address of the entry for the loop header at `header` in the
/// code of `f`, whose T0 frame polls there; 0 with no entry, or for a frame that does not show what the text
/// takes for true. Code of form N has no entry (`ep9_baseline`, `templates/loop_entry.rs`).
fn enter_loop(cx: &mut TierCx<'_>, f: FunctionRef<'_>, header: u32) -> usize {
    f.code_start()
        .map_or(0, |start| enter_loop_of(cx, start, header))
}

/// [`enter_loop`] for the code that starts at `start`, which is the T1 code of the function of the frame.
pub(crate) fn enter_loop_of(cx: &mut TierCx<'_>, start: usize, header: u32) -> usize {
    let tier = cx.state().as_deref();
    let tier = tier.and_then(|s| s.downcast_ref::<crate::vm::IsolateTier>());
    let Some(LoopPlace { at, needs, .. }) = tier.and_then(|t| t.loop_at(start, header)).cloned()
    else {
        return 0;
    };
    let context = |c: &ContextNeed| cx.has_context(c.from, c.depth, c.slots);
    if needs.receiver && !cx.receiver_is_cell() || !needs.contexts.iter().all(context) {
        return 0;
    }
    ENTERED.fetch_add(1, Ordering::Relaxed);
    at
}

/// One compile per function: an installed or refused function stays as it is, and a function
/// with no vector waits for the offer of its vector (H38 R10).
fn offer(cx: &mut TierCx<'_>, f: FunctionRef<'_>, control: Control) {
    if !matches!(f.tier().state(), TierState::Idle | TierState::Waiting) || !f.has_vector() {
        return;
    }
    if !hot_again(f) {
        return;
    }
    // The memory is full and no round is due: no translate.
    let ends = f.tier().ends();
    if !crate::vm::asks(cx, ends) {
        cx.later(f, false);
        ROUNDS.later.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let tests = TestControls {
        context_trap: cfg!(debug_assertions),
        ..TestControls::default()
    };
    let mut facts = layout();
    if cx.far_jumps() {
        facts.cx_far_exit = layout::CX_FAR_EXIT as u32;
    }
    match compile(cx, f, facts, control, false, tests) {
        Ok(()) => {
            COMPILED.fetch_add(1, Ordering::Relaxed);
            ROUNDS
                .again
                .fetch_add(u64::from(ends > 0), Ordering::Relaxed);
        }
        // Not for ever: the function asks again when it is hot (`crate::end`).
        Err(CAUSE_SPACE) => {
            cx.later(f, true);
            ROUNDS.later.fetch_add(1, Ordering::Relaxed);
        }
        Err(cause) => {
            cx.refuse(f, cause);
            if let Some(n) = REFUSED.get(usize::from(cause)) {
                n.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// True if [`pays`] said yes to `f` before: it had code or found no room. It is not asked again. It counts
/// the samples since the end only, and the polls in the feedback go on from the start, so it would say no to
/// a function that it said yes to (`choose::loops_run`).
fn chosen(f: FunctionRef<'_>) -> bool {
    f.tier().ends() > 0
}

/// False for a function whose code ended, or that found no room, until it is hot enough again.
fn hot_again(f: FunctionRef<'_>) -> bool {
    let word = f.tier();
    crate::end::again(word.ends(), word.hotness())
}

/// The cause when [`Held::take`] fails: another tier manager holds the slot, or the process code range
/// has no room for the first chunk.
pub(crate) fn no_state(e: std::io::Error) -> u8 {
    match e.kind() {
        std::io::ErrorKind::InvalidData => CAUSE_STATE,
        _ => CAUSE_SPACE,
    }
}

/// One process-wide immutable slab holding every shared `Near::*` routine for a control form,
/// mapped inside `CodeRange::process()` so every isolate's JIT code reaches it with a single
/// direct `bl` / `call rel32` (`RelocKind::Stub`) and `t1-codemem` never evicts it.
struct SharedStubs {
    /// Declared before `mem` so unwind deregisters first if ever dropped (static `OnceLock` keeps
    /// it mapped for the life of the process).
    #[cfg(unix)]
    _unwind: ep9_platform::unwind::ChunkUnwind,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    mem: OwnedCodeMemory<'static>,
    entries: [u64; SHARED_ROUTINE_COUNT],
}

static STUBS_NESTED: OnceLock<Option<SharedStubs>> = OnceLock::new();
static STUBS_THREADED: OnceLock<Option<SharedStubs>> = OnceLock::new();

fn stubs_cell(control: Control) -> &'static OnceLock<Option<SharedStubs>> {
    match control {
        Control::Nested => &STUBS_NESTED,
        Control::Threaded => &STUBS_THREADED,
    }
}

/// Returns the shared routines slab if already initialized (never allocates on an idle poll).
#[cfg(target_os = "linux")]
fn shared_stubs_if_init(control: Control) -> Option<&'static SharedStubs> {
    stubs_cell(control).get().and_then(Option::as_ref)
}

/// Returns (lazily building once) the process-wide shared routines slab for `control`.
fn shared_stubs(control: Control) -> Option<&'static SharedStubs> {
    stubs_cell(control)
        .get_or_init(|| build_shared_stubs(control))
        .as_ref()
}

/// The calls, the accesses and the constructs of a site for the shared slab.
fn site_texts() -> SiteTexts {
    SiteTexts {
        calls: core::array::from_fn(|i| {
            let count = (i < layout::SITE_TEXTS).then_some(i);
            [false, true].map(|receiver| layout::site_text(count, receiver))
        }),
        accesses: [false, true].map(layout::access_text),
        construct: layout::construct_text(),
    }
}

fn build_shared_stubs(control: Control) -> Option<SharedStubs> {
    let routines = shared_routines(HOST, control, layout(), &site_texts()).ok()?;
    let text_len = routines.desc.text.len();
    if text_len == 0 {
        return None;
    }
    let ps = ep9_platform::page_size();
    let chunk_len = text_len.checked_next_multiple_of(ps)?;
    let range = CodeRange::process().ok()?;
    let chunk = range.alloc(chunk_len).ok()?;
    let mut mem = OwnedCodeMemory::commit(chunk, WxMode::DEFAULT).ok()?;
    let base = mem.memory().exec_base();
    let env = Env {
        at: base as u64,
        split: (u32::MAX, 0),
        stubs: None,
        cells: &[],
    };
    let code = finalize_jit(&routines.desc, &env).ok()?;
    let mut w = mem.open_write(0, code.text.len()).ok()?;
    w.bytes().copy_from_slice(&code.text);
    w.close().ok()?;
    // On unix, register a leaf FDE (empty CFI = Cie::host(): LR on aarch64, [RSP] on x86-64) so
    // backtraces step cleanly from any shared routine back to the calling T1 frame. On Windows
    // x64, leaving the slab without a RUNTIME_FUNCTION table activates the Win64 leaf rule, which
    // pops [RSP] into the calling T1 frame before restoring nonvolatile registers.
    #[cfg(unix)]
    let unwind = {
        let mut u =
            // SAFETY: `mem` stays mapped and unchanged in the static `OnceLock` for the life of
            // the process, and `_unwind` is declared before `mem`. No other registration overlaps
            // `[base..base + chunk_len)`.
            unsafe { ep9_platform::unwind::ChunkUnwind::register(base..base + chunk_len) }.ok()?;
        let leaf = ep9_platform::unwind::cfi::CfiProgram::new();
        // SAFETY: every routine in `routines.desc` is a pure leaf (no frame alloc/push, exits via
        // `ret`) described by `Cie::host()`, and nothing executes it before initialization returns.
        unsafe { u.add(base, code.text.len(), &leaf) }.ok()?;
        u
    };
    let entries = routines.entries.map(|off| (base + off as usize) as u64);
    Some(SharedStubs {
        #[cfg(unix)]
        _unwind: unwind,
        mem,
        entries,
    })
}

/// True if `req_layout` matches the production `layout()` on every field that `Near::*` routines
/// can bake into machine code (ignoring per-function/site tuning fields and `cx_far_exit`).
fn layout_matches_shared(req_layout: &VmLayout) -> bool {
    let mut a = *req_layout;
    let mut b = layout();
    a.cx_far_exit = 0;
    b.cx_far_exit = 0;
    a.ic.sites_max = 0;
    b.ic.sites_max = 0;
    a.shared.own_sites = 0;
    b.shared.own_sites = 0;
    a == b
}

/// Translates `f` with the VM facts `layout` to code of the form `control` and publishes it:
/// `Ok` when calls of `f` enter the code, else the refusal cause. The one place that builds the
/// `CompileRequest`; `tests` is the default but in the tests of this module, and
/// `TestControls::context_trap` in a build with debug assertions. With no T1 in the process permit it
/// refuses first: no translate, no tier state.
pub(crate) fn compile(
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    layout: VmLayout,
    control: Control,
    count: bool,
    tests: TestControls,
) -> Result<(), u8> {
    if !crate::permit::permit().allows_t1() {
        return Err(CAUSE_PERMIT);
    }
    let req = CompileRequest {
        bytecode: f.bytecode(),
        handlers: f.handlers(),
        constants: f.constants(),
        register_count: f.register_count(),
        parameter_count: f.parameter_count(),
        flags: f.flags(),
        has_vector: f.has_vector(),
        debug: false,
        arch: HOST,
        control,
        data: DataReg::Vector,
        count,
        layout,
        tests,
    };
    let can_share = req.has_vector
        && !req.debug
        && tests.ic_bias == 0
        && tests.slot_bias == 0
        && !tests.drop_barrier
        && layout_matches_shared(&req.layout);
    let stubs = if can_share {
        shared_stubs(control)
    } else {
        None
    };
    let t = if stubs.is_some() {
        translate_shared(&req)
    } else {
        translate(&req)
    }
    .map_err(|e| e.cause())?;
    let mut held = Held::take(cx).map_err(no_state)?;
    let r = place_code(&mut held, cx, f, &t, control, stubs);
    held.put_back(cx);
    r
}

/// Adds the text of `t` to the counts by class (`crate::exec::detail_lines`).
fn count_text(t: &Translation) {
    let s = &t.share;
    for (row, (n, text)) in TEXT_BY_CLASS.iter().zip(s.sites.iter().zip(&s.text)) {
        for (to, &add) in row.iter().zip([n].into_iter().chain(text)) {
            to.fetch_add(u64::from(add), Ordering::Relaxed);
        }
    }
    LARGEST_TEXT.fetch_max(t.desc.text.len() as u64, Ordering::Relaxed);
}

/// Places the code of `t`, made in the form `control`, in the space of `held` and publishes it
/// for `f` (the D6 order) without shared routine stubs.
#[cfg_attr(not(test), allow(dead_code))]
fn place(
    held: &mut Held,
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    t: &Translation,
    control: Control,
) -> Result<(), u8> {
    place_code(held, cx, f, t, control, None)
}

/// Places the code of `t`, splitting hot and cold regions inside the chunk when eligible, and
/// publishes it for `f` (the D6 order).
fn place_code(
    held: &mut Held,
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    t: &Translation,
    control: Control,
    stubs: Option<&'static SharedStubs>,
) -> Result<(), u8> {
    count_text(t);
    let all = t.desc.text.len();
    #[cfg(unix)]
    let cut = t.share.generator_routines[1] as usize;
    // Hot/cold splitting runs on unix (DWARF CFI describes both regions cleanly). On Windows x64,
    // `RtlVirtualUnwind` classifies any `jmp rel32` targeting outside its `RUNTIME_FUNCTION` bounds
    // as a tail-call epilogue, so split cold-to-hot jumps would mis-unwind if sampled directly;
    // Windows keeps functions contiguous while still sharing the leaf `Near::*` slab via Win64's
    // leaf rule.
    #[cfg(unix)]
    let split_specs = if cut > 0 && cut < all && all - cut >= MIN_SPLIT_COLD {
        // SAFETY: `t.unwind` and `t.desc` come from 1 translation; `cut` is `generator_routines[1]`
        // (the instruction boundary separating hot body+epilogue+leaves from cold blocks+tails).
        unsafe { unwind_spec_split(&t.unwind, cut as u32) }.filter(|(hot_spec, cold_spec)| {
            CodeSpace::min_split_chunk_len(cut, all - cut, hot_spec, cold_spec).is_some()
        })
    } else {
        None
    };
    #[cfg(not(unix))]
    let split_specs: Option<(UnwindSpec, UnwindSpec)> = None;
    let reserved = if let Some((hot_spec, cold_spec)) = split_specs {
        #[cfg(unix)]
        let cold_len = all - cut;
        #[cfg(not(unix))]
        let (cut, cold_len) = (0usize, 0usize);
        held.make_room_split(cx, cut, cold_len, &hot_spec, &cold_spec, f.tier().ends());
        held.reserve_pending_split_or_existing_hot(cut, cold_len, hot_spec, cold_spec, || {
            // SAFETY: the rows and text belong to 1 translation, and this object gets `all`.
            unsafe { unwind_spec(&t.unwind) }
        })
        .map_err(|err| match err {
            None => CAUSE_WRITE,
            Some(_) => {
                REFUSED_TEXT.fetch_add(all as u64, Ordering::Relaxed);
                CAUSE_SPACE
            }
        })?
    } else {
        // SAFETY: the rows and the text are of 1 translation, and the reserved object gets this text.
        let spec = unsafe { unwind_spec(&t.unwind) }.ok_or(CAUSE_WRITE)?;
        reserve(held, cx, all, spec, f.tier().ends())?
    };
    #[cfg(target_os = "linux")]
    let cold_range = reserved.cold_range();
    let env = Env {
        at: reserved.addr() as u64,
        split: reserved.split_gap(),
        stubs: stubs.map(|s| &s.entries),
        cells: &[],
    };
    let code = finalize_jit(&t.desc, &env).map_err(|_| CAUSE_FINALIZE)?;
    // The text of each byte stays at its offset, behind the gap of a split object.
    let (cut, gap) = env.split;
    let place = |l: &LoopEntry| {
        let gap = if l.at < cut { 0 } else { gap as isize };
        LoopPlace {
            off: l.off,
            at: (env.at as usize + l.at as usize).wrapping_add_signed(gap),
            needs: l.needs.clone(),
        }
    };
    let loops: Box<[LoopPlace]> = t.loops.iter().map(place).collect();
    let unwound = reserved
        .write(&code.text)
        .and_then(Closed::register_unwind)
        .map_err(|_| CAUSE_WRITE)?;
    let form = match control {
        Control::Nested => CodeForm::Nested,
        Control::Threaded => CodeForm::Threaded,
    };
    // SAFETY: the translator's code has the ABI of its control form (form N: the NativeEntry
    // ABI; form T: the T0 handler ABI, entered by a jump from the handler of byte 0xFD, leaves
    // only by a jump through `Cx.table`, a direct form T jump or a return to a site, has a valid DE pad at
    // `code.start + direct_entry_off`, behind which it writes all its registers before any GC point, and goes
    // on after a return `SITE_MARK` behind each 0xFB resume marker) and runs
    // the bytecode of `f` (`req.bytecode` is `f.bytecode()`; every instruction goes through its
    // template, a table entry or the leave to T0) and follows the RuntimeTable rules (each table
    // call passes its own cx, frame and offset; no Value in a caller-saved register across a
    // call, H38 R2). It was finalized at the address(es) the space reserved for it (with any
    // `RelocKind::Stub` calls targeting the permanently mapped process-wide `SharedStubs` slab).
    // Its space is in the isolate's tier state, which `compile` puts back into the slot after this
    // call, so the code stays mapped and unchanged while the isolate lives (a put back into a full
    // slot leaks the state, so the space is never freed then either). The one exception is a round
    // (`IsolateTier::round`): it unmaps a chunk only when nothing names its hot or cold regions.
    let published = unsafe { publish_form(unwound, cx, f, "ep9 t1", form, |_, _| {}) };
    held.count(&published);
    let published = published.map_err(|_| CAUSE_PUBLISH)?;
    TEXT.fetch_add(code.text.len() as u64, Ordering::Relaxed);
    LOOPS.fetch_add(loops.len() as u64, Ordering::Relaxed);
    held.set_loops(env.at as usize, loops);
    #[cfg(target_os = "linux")]
    held.note_published(published.range(), cold_range, stubs.map(|s| &s.mem));
    #[cfg(not(target_os = "linux"))]
    let _ = published;
    Ok(())
}

/// Room for one text of `len` bytes that is not split, of a function whose code ended `ends` times.
pub(crate) fn reserve<'h>(
    held: &'h mut Held,
    cx: &mut TierCx<'_>,
    len: usize,
    spec: UnwindSpec,
    ends: u32,
) -> Result<PendingReserve<'h>, u8> {
    let room = if cfg!(unix) && CodeSpace::min_hot_chunk_len(len, &spec).is_some() {
        held.make_room_hot(cx, len, &spec, ends);
        held.reserve_pending_hot(len, spec)
    } else {
        held.make_room(cx, len, &spec, ends);
        held.reserve_pending(len, spec)
    };
    room.map_err(|_| {
        REFUSED_TEXT.fetch_add(len as u64, Ordering::Relaxed);
        CAUSE_SPACE
    })
}

// `exec::TEXT_BY_CLASS` has 1 row per text class.
const _: () = assert!(TEXT_BY_CLASS.len() == ep9_baseline::TextClass::COUNT);

// IC word `c` of a FEEDBACK cell is at `FEEDBACK_SLOTS + 8c`: word `2 * slot` is the key of a
// slot and `2 * slot + 1` its value (`Env::ic_offset`; the templates of `ep9_baseline`).
const _: () = assert!(
    layout::FEEDBACK_SLOT_SIZE == 16 && layout::FEEDBACK_KEY == 0 && layout::FEEDBACK_VALUE == 8
);

/// The last IC word in reach of the data register on both targets: an aarch64 64-bit `ldr`
/// reaches 8 x 4095 bytes.
const IC_CELL_MAX: u32 = (8 * 4095 - layout::FEEDBACK_SLOTS) / 8;
/// The inline sites per function that count for the cap (the named and global loads, the keyed
/// accesses and the double paths, 1 count for all of them), a tuning number: it bounds the text
/// that 1 function takes of the code chunk. It goes up only with `CHUNK_LEN`: 1,024 sites need
/// more than 512 KiB on x86-64 (the test `head_3b_the_site_cap_fits_the_code_space`).
const IC_SITES_MAX: u32 = 256;
/// The sites of 1 kind of a function with a cold block of their own (`SharedFacts::own_sites`): a
/// tuning number. Kept at `16`: paired 49-machine JetStream benchmarks showed lowering to `4`
/// regresses multi-site FP/array hot loops (`navier-stokes` -8.1% x64 / -3.6% arm64, `Sunspider`
/// -3.2%/-1.9%, `ML` -2.5%/-2.0%), whereas hot/cold splitting already moves these blocks out of
/// hot L1I while shared `Near::*` routines eliminate ~20% of T1 text.
const OWN_SITES: u32 = 16;
/// Minimum cold-region size (bytes) worth placing in a separate cold band on unix. Functions with
/// smaller cold tails stay contiguous inside a hot band of the same chunk so tiny compiles avoid a
/// second W^X write window and unwind registration.
#[cfg(unix)]
const MIN_SPLIT_COLD: usize = 512;

/// The VM layout of this build (the facts the translator bakes in). The one native-code feed
/// of the native-word offset (H25 Rules; extref-lint `NATIVE_FEED`): the field init
/// `native_word_offset: layout::NATIVE_WORD_OFFSET` hands the value to the translator, which
/// decodes the frame's FunctionInfo slot with it. This function makes and decodes no word.
pub(crate) fn layout() -> VmLayout {
    let rt = |off: usize| (off / 8) as u32;
    VmLayout {
        cx_budget: layout::CX_BUDGET as u32,
        cx_native_limit: layout::CX_NATIVE_LIMIT as u32,
        cx_out_fp: layout::CX_OUT_FP as u32,
        cx_out_pc: layout::CX_OUT_PC as u32,
        cx_out_acc: layout::CX_OUT_ACC as u32,
        cx_unit_data: layout::CX_UNIT_DATA as u32,
        cx_table: layout::CX_TABLE as u32,
        cx_rt_inline: layout::CX_RT_INLINE as u32,
        cx_far_exit: 0,
        cx_tier_ops: layout::CX_TIER_OPS as u32,
        fp_function_info: layout::FP_FUNCTION_INFO as i32,
        fp_callee: layout::FP_CALLEE as i32,
        fp_new_target: layout::FP_NEW_TARGET as i32,
        fp_caller_fp: layout::FP_CALLER_FP as i32,
        fp_return_pc: layout::FP_RETURN_PC as i32,
        fp_receiver: layout::FP_RECEIVER as i32,
        header_words: layout::FRAME_HEADER_WORDS as u32,
        fi_vector: layout::FI_VECTOR as u32,
        fi_code: layout::FI_CODE as u32,
        fi_slot_form: layout::FI_SLOT_FORM as u32,
        slot_form_threaded: layout::SLOT_FORM_THREADED,
        fi_slot_entry: layout::FI_SLOT_ENTRY as u32,
        native_word_offset: layout::NATIVE_WORD_OFFSET,
        rt: RtEntries {
            poll: rt(layout::RT_POLL),
            call_any: rt(layout::RT_CALL_ANY),
            stack_overflow: rt(layout::RT_STACK_OVERFLOW),
            throw: rt(layout::RT_THROW),
            unwind: rt(layout::RT_UNWIND),
            step1: rt(layout::RT_STEP1),
            run_t0: rt(layout::RT_RUN_T0),
            record_call: rt(layout::RT_RECORD_CALL),
            poll_loop: rt(layout::RT_POLL_LOOP),
            family_number: rt(layout::RT_FAMILY_NUMBER),
            family_access: rt(layout::RT_FAMILY_ACCESS),
            construct: rt(layout::RT_CONSTRUCT),
            unwind_frame: rt(layout::RT_UNWIND_FRAME),
            call_push: rt(layout::RT_CALL_PUSH),
            access_push: rt(layout::RT_ACCESS_PUSH),
            construct_site: rt(layout::RT_CONSTRUCT_SITE),
            call_site: rt(layout::RT_CALL_SITE),
            placed_site: rt(layout::RT_PLACED_SITE),
            access_site: rt(layout::RT_ACCESS_SITE),
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: layout::HOLE,
            int32_tag: Value::int32(0).to_bits(),
            // Bit 0 is free: a cell address is 8-byte aligned. With it the mask is 1 run of ones.
            not_cell_mask: Value::int32(1).to_bits() | Value::NULL.to_bits(),
        },
        ic: IcFacts {
            shape_id_off: layout::SHAPE_ID_BYTE,
            field: SmiField {
                kind_mask: layout::SMI_KIND_MASK as u32,
                shift: layout::SMI_SHIFT,
                in_object: layout::SMI_FIELD_IN_OBJECT as u32,
                out_of_line: layout::SMI_FIELD_OUT_OF_LINE as u32,
            },
            object_slots: layout::OBJECT_SLOTS,
            proto: Some(ProtoFacts {
                kind: layout::IC_HANDLER_KIND,
                cell: layout::IC_HANDLER_CELL,
                holder: layout::IC_HANDLER_REF,
                location: layout::IC_HANDLER_LOCATION,
                proto_load: layout::IC_HANDLER_PROTO_LOAD as u32,
                state: layout::VALIDITY_STATE,
                valid: layout::VALIDITY_VALID,
            }),
            cell_max: IC_CELL_MAX,
            sites_max: IC_SITES_MAX,
            poly: PolyFacts {
                cases: layout::POLY_CASES,
                size: layout::POLY_CASE_SIZE,
                handler: layout::POLY_HANDLER,
                count: layout::POLY_COUNT,
            },
        },
        heap: HeapFacts {
            fi_consts: layout::FI_CONSTS as u32,
            fp_context: layout::FP_CONTEXT as i32,
            kind_off: layout::KIND_BYTE,
            kind_context: layout::KIND_CONTEXT,
            context_previous: layout::CONTEXT_PREVIOUS,
            context_length: layout::CONTEXT_LENGTH,
            context_slots: layout::CONTEXT_SLOTS,
            kind_array: layout::KIND_ARRAY,
            array_length: layout::ARRAY_LENGTH,
            array_elements: layout::ARRAY_ELEMENTS,
            kind_elements: layout::KIND_ELEMENTS,
            elements_capacity: layout::ELEMENTS_CAPACITY,
            elements_data: layout::ELEMENTS_DATA,
            cx_global: layout::CX_GLOBAL_THIS as u32,
            cx_realm: layout::CX_REALM as u32,
            realm_lexical: layout::REALM_GLOBAL_LEXICAL,
            global_handler: layout::IC_HANDLER_GLOBAL as u32,
            kind_object: layout::KIND_OBJECT,
            kind_object_last: layout::KIND_OBJECT_LAST,
            kind_elements_double: layout::KIND_ELEMENTS_DOUBLE,
            double_hole: layout::ELEMENTS_DOUBLE_HOLE,
            window_floor: layout::PROFILE_WINDOW_FLOOR as u64,
            shape_counts: layout::SHAPE_COUNTS,
            shape_elements_kind_shift: layout::SHAPE_ELEMENTS_KIND_SHIFT,
            kind_symbol: layout::KIND_SYMBOL,
            kind_bigint: layout::KIND_BIGINT,
            kind_function: layout::KIND_FUNCTION,
            kind_bound_function: layout::KIND_BOUND_FUNCTION,
            kind_proxy_callable: layout::KIND_PROXY_CALLABLE,
        },
        number: NumberFacts {
            double_offset: Value::number(0.5).to_bits() - 0.5f64.to_bits(),
            nan: Value::number(f64::NAN).to_bits(),
            binary_hint: layout::BINARY_HINT_NUMBER,
            compare_hint: layout::COMPARE_HINT_NUMBER,
            nullish_hint: layout::COMPARE_HINT_NULLISH,
            receiver_hint: layout::COMPARE_HINT_RECEIVER,
            boolean_hint: layout::COMPARE_HINT_BOOLEAN,
            symbol_hint: layout::COMPARE_HINT_SYMBOL,
            other_hint: layout::COMPARE_HINT_OTHER,
            overflow_hint: layout::BINARY_HINT_INT32_OVERFLOW,
        },
        length: LengthFacts {
            array: layout::SMI_ARRAY_LENGTH as u32,
            string: layout::SMI_STRING_LENGTH as u32,
            string_length: layout::STRING_CELL_LENGTH,
            kind_last: layout::KIND_STRING_LAST,
            bigint_length: layout::BIGINT_CELL_LENGTH,
        },
        store: StoreFacts {
            int32: layout::SMI_FIELD_INT32_IN_OBJECT as u32,
            number: layout::SMI_FIELD_NUMBER_IN_OBJECT as u32,
            heap: layout::SMI_FIELD_HEAP_IN_OBJECT as u32,
            heap_word: layout::CX_HEAP as u32,
            gc_state: layout::GC_STATE_BYTE,
        },
        access: ep9_baseline::AccessFacts {
            slots: layout::ACCESS_SLOTS as u32,
            initializer: ep9_bytecode::RuntimeId::RunClassFieldsInitializer as u32,
        },
        steps: crate::steps::facts(),
        construct: ep9_baseline::ConstructFacts {
            stub: layout::CONSTRUCT_FRAME_STUB as u32,
            kind_function: layout::KIND_FUNCTION,
        },
        call_site: CallSiteFacts {
            argc_shift: layout::CALL_SITE_ARGC_SHIFT,
            low_bits: layout::CALL_SITE_LOW_BITS,
        },
        generator: GeneratorFacts {
            kind: layout::KIND_GENERATOR,
            state_off: layout::GEN_STATE,
            executing: Value::int32(layout::GEN_STATE_EXECUTING).to_bits(),
            mode_off: layout::GEN_MODE,
            async_function: Value::int32(layout::GEN_MODE_ASYNC_FUNCTION).to_bits(),
            function_off: layout::GEN_FUNCTION,
            context_off: layout::GEN_CONTEXT,
            regs_off: layout::GEN_REGS,
            resume_mode_off: layout::GEN_RESUME_MODE,
            async_off: layout::GEN_ASYNC,
            regs_data: layout::ELEMENTS_DATA,
        },
        module: ModuleFacts {
            kind: layout::KIND_MODULE,
            environment: layout::MODULE_ENVIRONMENT,
            env_cells: layout::MODULE_ENV_CELLS,
        },
        shared: ep9_baseline::SharedFacts {
            own_sites: OWN_SITES,
            kind_poly: layout::KIND_POLY_IC,
            missing: layout::IC_HANDLER_MISSING as u32,
            dictionary_holder: layout::IC_HANDLER_PROTO_DICT_LOAD as u32,
            add: layout::IC_HANDLER_ADD as u32,
            slots_capacity: layout::SLOTS_CAPACITY,
            slots_data: layout::SLOTS_DATA,
            last_field: ep9_baseline::ops::LastField {
                counts: layout::SHAPE_COUNTS,
                count_mask: layout::SHAPE_COUNT_MASK,
                descriptors: layout::SHAPE_DESCRIPTORS,
                entry_shift: layout::DESCRIPTOR_SIZE_LOG2,
                last: layout::DESCRIPTORS_DETAILS - (1 << layout::DESCRIPTOR_SIZE_LOG2),
                rep_shift: layout::DETAILS_REP_SHIFT,
                set_shift: 16,
            },
            reps: ep9_baseline::RepSets {
                int32: layout::REPS_INT32,
                number: layout::REPS_NUMBER,
                heap: layout::REPS_HEAP,
            },
            shape_cage: layout::SHAPE_CAGE_ALIGN,
            shape_flags: layout::SHAPE_FLAGS,
            frozen_bit: layout::SHAPE_FLAG_FROZEN.trailing_zeros(),
            instance: ep9_baseline::InstanceFacts {
                cell: layout::INSTANCEOF_CELL,
                shape: layout::INSTANCEOF_SHAPE,
                field: layout::INSTANCEOF_FIELD,
                function_fields: layout::FUNCTION_FIELDS,
                capacity_shift: layout::SHAPE_CAPACITY_SHIFT,
                capacity_bits: layout::SHAPE_CAPACITY_BITS,
                shape_proto: layout::SHAPE_PROTO,
                kind_proxy: layout::KIND_PROXY,
            },
            string: ep9_baseline::StringFacts {
                flags_word: layout::FLAGS_BYTE & !3,
                atom_bit: 8 * (layout::FLAGS_BYTE & 3) + layout::FLAG_ATOM_BIT,
                atom_hint: layout::COMPARE_HINT_ATOM,
                string_hint: layout::COMPARE_HINT_STRING,
            },
            stub: ep9_baseline::StubFacts {
                loads: layout::CX_STUB_LOADS as u32,
                stores: layout::CX_STUB_STORES as u32,
                entries_log2: layout::STUB_ENTRIES_LOG2,
                entry_log2: layout::STUB_ENTRY_LOG2,
                loads_victim: layout::STUB_VICTIM_LOADS as u32,
                stores_victim: layout::STUB_VICTIM_STORES as u32,
                victim_log2: layout::STUB_VICTIM_LOG2,
                load: layout::STUB_OP_LOAD,
                store: layout::STUB_OP_STORE,
                define: layout::STUB_OP_DEFINE,
                symbol_load: layout::STUB_OP_SYMBOL_LOAD,
                name_load: ep9_vm::tier::STUB_OP_NAME_LOAD,
                symbol_store: layout::STUB_OP_SYMBOL_STORE,
                symbol_define: layout::STUB_OP_SYMBOL_DEFINE,
                mega: layout::IC_MEGA as u32,
                symbol_bit: layout::KEYED_SYMBOL_BIT,
                name_bit: ep9_vm::tier::KEYED_NAME_BIT,
                object_bit: layout::KEYED_OBJECT_BIT,
                private_flags: layout::DEFINE_PRIVATE_FLAGS,
            },
        },
    }
}

// The barrier test of the named store reads the threshold at the address in the `Cx.heap` word,
// with no offset (`ep9_baseline` `Ops::barrier`).
const _: () = assert!(layout::HEAP_BARRIER_THRESHOLD == 0);

// `HeapFacts` has 1 offset for both kinds of elements cell.
const _: () = assert!(
    layout::ELEMENTS_CAPACITY == layout::ELEMENTS_DOUBLE_CAPACITY
        && layout::ELEMENTS_DATA == layout::ELEMENTS_DOUBLE_DATA
);

/// The JIT env of T1 and T2 code: the table slot of entry i is `CX_RT_INLINE + 8i` (K4), and IC word c
/// is at `FEEDBACK_SLOTS + 8c` of the FEEDBACK cell in the data register.
pub(crate) struct Env<'a> {
    pub at: u64,
    pub split: (u32, i64),
    pub stubs: Option<&'a [u64; SHARED_ROUTINE_COUNT]>,
    /// The cells that T2 code names (`RelocKind::HeapConst`); none in T1 code.
    pub cells: &'a [u64],
}

impl JitEnv for Env<'_> {
    fn code_address(&self) -> u64 {
        self.at
    }
    fn split(&self) -> (u32, i64) {
        self.split
    }
    fn stub(&self, id: u32) -> Option<u64> {
        self.stubs?.get(id as usize).copied()
    }
    fn runtime(&self, _: u32) -> Option<u64> {
        None
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        ((id as usize) < layout::RT_INLINE_CAP)
            .then(|| (layout::CX_RT_INLINE + 8 * id as usize) as i64)
    }
    fn link(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_cell(&self, _: u32) -> Option<u64> {
        None
    }
    fn ic_offset(&self, c: u32) -> Option<i64> {
        Some(i64::from(layout::FEEDBACK_SLOTS) + 8 * i64::from(c))
    }
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_entry(&self) -> u64 {
        0
    }
    fn heap_const(&self, i: u32) -> Option<u64> {
        self.cells.get(i as usize).copied()
    }
}

/// The unwind info of the T1 record rows, in the host form; `None` if a row has no host form.
/// Public for the tests in `tests/` only, so that they ask the unwinder about the info of the
/// product.
///
/// # Safety
/// The object that gets this info holds the text of the translation (`ep9_baseline::translate`)
/// that made `rows`.
pub unsafe fn unwind_spec(rows: &[UnwindRow]) -> Option<UnwindSpec> {
    #[cfg(unix)]
    {
        use ep9_platform::unwind::cfi::CfiProgram;
        let dwarf = |r: UnwindReg| -> u16 {
            match r {
                UnwindReg::X26 => 26,
                UnwindReg::X27 => 27,
                UnwindReg::X28 => 28,
                UnwindReg::X29 => 29,
                UnwindReg::X30 => 30,
                UnwindReg::Sp => 31,
                UnwindReg::Rbp => 6,
                UnwindReg::R13 => 13,
                UnwindReg::R14 => 14,
                UnwindReg::R15 => 15,
                UnwindReg::Rsp => 7,
            }
        };
        let unit: u32 = if HOST == Arch::A64 { 4 } else { 1 };
        let mut p = CfiProgram::new();
        let mut pc = 0u32;
        for row in rows {
            let at = match *row {
                UnwindRow::Cfa { at, .. }
                | UnwindRow::Saved { at, .. }
                | UnwindRow::Restored { at, .. }
                | UnwindRow::Remember { at }
                | UnwindRow::RestoreState { at } => at,
                UnwindRow::Push { .. }
                | UnwindRow::Alloc { .. }
                | UnwindRow::Frame { .. }
                | UnwindRow::Pad { .. }
                | UnwindRow::Leaf { .. } => continue,
            };
            if at > pc {
                p.advance_loc((at - pc) / unit);
                pc = at;
            }
            match *row {
                UnwindRow::Cfa { reg, off, .. } => {
                    p.def_cfa(dwarf(reg), u64::from(off));
                }
                UnwindRow::Saved { reg, off, .. } => {
                    p.offset(dwarf(reg), u64::from(off / 8));
                }
                UnwindRow::Restored { reg, .. } => {
                    p.restore(dwarf(reg));
                }
                UnwindRow::Remember { .. } => {
                    p.remember_state();
                }
                UnwindRow::RestoreState { .. } => {
                    p.restore_state();
                }
                UnwindRow::Push { .. }
                | UnwindRow::Alloc { .. }
                | UnwindRow::Frame { .. }
                | UnwindRow::Pad { .. }
                | UnwindRow::Leaf { .. } => {}
            }
        }
        // SAFETY: the rows follow the enter seam's record and the return seam's epilogue at
        // each instruction boundary (`ep9_baseline::ops`, `enter_record`, `leave_record`); the
        // body and the cold blocks run with the whole record (after the restore of the state).
        Some(unsafe { UnwindSpec::cfi(p) })
    }
    #[cfg(windows)]
    {
        use ep9_platform::unwind::win64::{UnwindInfoBuilder, reg};
        let number = |r| match r {
            UnwindReg::Rbp => Some(reg::RBP),
            UnwindReg::R13 => Some(reg::R13),
            UnwindReg::R14 => Some(reg::R14),
            UnwindReg::R15 => Some(reg::R15),
            _ => None,
        };
        let byte = |n: u32| u8::try_from(n).ok();
        let mut b = UnwindInfoBuilder::new();
        let mut pads = Vec::new();
        let mut leaves = Vec::new();
        for row in rows {
            match *row {
                UnwindRow::Push { at, reg } => {
                    b.push_nonvol(byte(at)?, number(reg)?);
                }
                UnwindRow::Alloc { at, size } => {
                    b.alloc(byte(at)?, size);
                }
                UnwindRow::Frame { at, reg, off } => {
                    b.set_fpreg(byte(at)?, number(reg)?, byte(off)?);
                }
                UnwindRow::Pad { at, end } => pads.push(at..end),
                UnwindRow::Leaf { at, end } => leaves.push(at..end),
                _ => {}
            }
        }
        // SAFETY: the codes follow the prolog of the enter seam (push rbp, mov rbp rsp, 3
        // pushes, sub rsp 8). The 2 instructions of a pad P of form T (no op makes one now) run with the
        // state of the entry, and both start before the place of the first code; the whole record holds behind the pad and
        // at each call. Shared routines in `leaves` are pure leaves (entered by `near_call` with their
        // return address at `[rsp]`, exiting by `ret`), so excluding them from the function table lets
        // the Win64 leaf rule pop their return address into the enclosing frame before restoring all
        // nonvolatile registers (including r13 to r15). The epilogue has the form the Win64 unwinder
        // reads from the bytes, and no return address looks like one or stands before a jump to a pad
        // or leaf range (`ep9_baseline`, `tests/win64_shape.rs`). `tests/t1_win_unwind.rs` checks all
        // of these against `RtlVirtualUnwind`.
        Some(unsafe { UnwindSpec::win64_with_ranges(b.encode(), pads, leaves) })
    }
}

/// Builds `(hot_spec, cold_spec)` for a translation split at instruction boundary `cut`:
/// hot covers `0..cut`, cold covers `cut..text_len` starting with the full native record.
///
/// # Safety
/// The hot and cold regions receive `text[..cut]` and `text[cut..]` of the translation that made
/// `rows`, and `cut` is at `share.generator_routines[1]` (after the epilogue and any leaf range).
#[cfg(unix)]
pub(crate) unsafe fn unwind_spec_split(
    rows: &[UnwindRow],
    cut: u32,
) -> Option<(UnwindSpec, UnwindSpec)> {
    use ep9_platform::unwind::cfi::CfiProgram;
    let dwarf = |r: UnwindReg| -> u16 {
        match r {
            UnwindReg::X26 => 26,
            UnwindReg::X27 => 27,
            UnwindReg::X28 => 28,
            UnwindReg::X29 => 29,
            UnwindReg::X30 => 30,
            UnwindReg::Sp => 31,
            UnwindReg::Rbp => 6,
            UnwindReg::R13 => 13,
            UnwindReg::R14 => 14,
            UnwindReg::R15 => 15,
            UnwindReg::Rsp => 7,
        }
    };
    let unit: u32 = if HOST == Arch::A64 { 4 } else { 1 };
    let mut hot_rows = Vec::new();
    let mut cold_rows = Vec::new();
    let mut depth = 0u32;
    let mut in_cold = false;
    let mut seen_remember = false;
    let mut prolog = Vec::new();
    for &row in rows {
        let at = match row {
            UnwindRow::Cfa { at, .. }
            | UnwindRow::Saved { at, .. }
            | UnwindRow::Restored { at, .. }
            | UnwindRow::Remember { at }
            | UnwindRow::RestoreState { at } => at,
            UnwindRow::Push { .. }
            | UnwindRow::Alloc { .. }
            | UnwindRow::Frame { .. }
            | UnwindRow::Pad { .. }
            | UnwindRow::Leaf { .. } => continue,
        };
        if !in_cold && (at > cut || (at == cut && depth == 0)) {
            in_cold = true;
        }
        if !in_cold {
            match row {
                UnwindRow::Remember { .. } => {
                    seen_remember = true;
                    depth += 1;
                }
                UnwindRow::RestoreState { .. } => {
                    depth = depth.checked_sub(1)?;
                }
                UnwindRow::Cfa { .. } | UnwindRow::Saved { .. } if !seen_remember => {
                    prolog.push(row);
                }
                _ => {}
            }
            hot_rows.push(row);
        } else {
            cold_rows.push(row);
        }
    }
    if depth != 0 {
        return None;
    }
    let emit_row = |p: &mut CfiProgram, row: UnwindRow| match row {
        UnwindRow::Cfa { reg, off, .. } => {
            p.def_cfa(dwarf(reg), u64::from(off));
        }
        UnwindRow::Saved { reg, off, .. } => {
            p.offset(dwarf(reg), u64::from(off / 8));
        }
        UnwindRow::Restored { reg, .. } => {
            p.restore(dwarf(reg));
        }
        UnwindRow::Remember { .. } => {
            p.remember_state();
        }
        UnwindRow::RestoreState { .. } => {
            p.restore_state();
        }
        _ => {}
    };
    let row_at = |row: UnwindRow| match row {
        UnwindRow::Cfa { at, .. }
        | UnwindRow::Saved { at, .. }
        | UnwindRow::Restored { at, .. }
        | UnwindRow::Remember { at }
        | UnwindRow::RestoreState { at } => at,
        _ => 0,
    };
    let mut hot = CfiProgram::new();
    let mut pc = 0u32;
    for row in hot_rows {
        let at = row_at(row);
        if at > pc {
            hot.advance_loc((at - pc) / unit);
            pc = at;
        }
        emit_row(&mut hot, row);
    }
    let mut cold = CfiProgram::new();
    for row in prolog {
        emit_row(&mut cold, row);
    }
    let mut cold_pc = cut;
    for row in cold_rows {
        let at = row_at(row);
        if at < cold_pc {
            return None;
        }
        if at > cold_pc {
            cold.advance_loc((at - cold_pc) / unit);
            cold_pc = at;
        }
        emit_row(&mut cold, row);
    }
    // SAFETY: `hot` describes `text[..cut]` (enter seam, body, pads, epilogue); `cold` starts
    // at offset 0 with the full native record established by the prologue and shifts every
    // cold resume-pad CFI transition by `-cut`.
    Some(unsafe { (UnwindSpec::cfi(hot), UnwindSpec::cfi(cold)) })
}

#[cfg(test)]
mod tests {
    //! The library hook in isolates (G-T: each body runs on a worker thread with a 512 MiB
    //! stack and a 60 s guard; the depth test has an 8 MiB stack and 120 s). The counts are process totals, so a test that reads them
    //! holds `LOCK` (only the tests of this module, `exec` and `permit` run in this binary, and
    //! only this module runs hooks). `lock()` gives the test process the T1 permit first
    //! (`crate::permit::grant_for_tests`); the permit test P4 runs its child in a new process.

    use super::*;
    use crate::exec::{TierFlags, exec_options, exec_options_for, report};
    use ep9_vm::tier::TierStart;
    use ep9_vm::{ExecOptions, Isolate, IsolateConfig, Preset};
    use std::cell::Cell;
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    const FORCE: TierFlags = TierFlags {
        t1: false,
        force: true,
        ..TierFlags::OFF
    };
    const PLAIN: TierFlags = TierFlags {
        t1: true,
        force: false,
        ..TierFlags::OFF
    };

    /// Runs `f` on a thread with a stack of `mib` MiB; fails the test if it has no result after
    /// `secs` seconds. A hung thread ends with the test process. A panic in the worker drops
    /// the sender, so the wait ends at once.
    fn on_stack<T: Send + 'static>(
        mib: usize,
        secs: u64,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(mib << 20)
            .spawn(move || {
                let _ = tx.send(f());
            })
            .unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(secs))
            .unwrap_or_else(|e| panic!("time guard: no result after {secs} s ({e})"))
    }

    /// [`on_stack`] with a 512 MiB stack and 60 s.
    fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        on_stack(512, 60, f)
    }

    /// Runs `src` as a script in a new isolate with the default dispatch and `exec`: its
    /// completion value as an int32, or the message of the uncaught exception.
    fn run(exec: ExecOptions, src: &str) -> Result<Option<i32>, String> {
        run_under(Dispatch::DEFAULT, exec, src)
    }

    /// [`run`] in an isolate with the dispatch `dispatch`.
    fn run_under(dispatch: Dispatch, exec: ExecOptions, src: &str) -> Result<Option<i32>, String> {
        let config = IsolateConfig {
            dispatch,
            ..IsolateConfig::default()
        };
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .expect("the script compiles");
        iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
            .map_err(|e| e.message)
    }

    /// The T0 result of `src` and its result with `flags` (each in its own isolate).
    fn t0_and(
        flags: TierFlags,
        src: &str,
    ) -> (Result<Option<i32>, String>, Result<Option<i32>, String>) {
        let exec = exec_options(Preset::JIT, flags).expect("T1 in this build");
        let src = src.to_string();
        guarded(move || (run(ExecOptions::jit(), &src), run(exec, &src)))
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        crate::permit::grant_for_tests();
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    const SCRIPTS: &[&str] = &[
        // Loops and branches.
        "function sum(n) { let s = 0; for (let i = 0; i < n; i++) { if (i % 3 === 0) s = s + i; else s = s - 1; } return s; }
         let r = 0; for (let k = 0; k < 3; k++) r = r + sum(100); r;",
        // Property access, keyed loads, globals.
        "var gl = 1; function g(o) { gl = gl + 1; o.e = gl; return o.a + o['b'] + o.c.d + o.e; }
         let r = 0; for (let k = 0; k < 4; k++) r = r + g({a: 1, b: 2, c: {d: 3}}); r;",
        // Calls and construct.
        "function P(x) { this.x = x; } function add1(a) { return a + 1; }
         function c(n) { let s = 0; for (let i = 0; i < n; i++) { s = s + add1(i) + new P(i).x; } return s; }
         let r = 0; for (let k = 0; k < 3; k++) r = r + c(10); r;",
        // A throw caught in the frame and in the caller.
        "function t(x) { try { if (x) throw x; return 1; } catch (e) { return e + 10; } }
         function u(x) { if (x > 1) throw x; return x; }
         let r = 0; for (let k = 0; k < 4; k++) { r = r + t(k); try { r = r + u(k); } catch (e) { r = r + e * 100; } } r;",
        // A closure.
        "function cl() { let n = 0; return () => ++n; }
         let r = 0; for (let k = 0; k < 3; k++) { const f = cl(); f(); f(); r = r + f(); } r;",
        // Recursion.
        "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
         let r = 0; for (let k = 0; k < 3; k++) r = r + fib(12); r;",
        // Generators: a value in, a throw in, a return with `finally`, `yield*`.
        "function* in1(n) { let s = 0; for (let i = 0; i < n; i++) { try { s = s + (yield s + i); } catch (e) { s = s + e; } } return s; }
         function* in2(n) { try { return (yield* in1(n)) + 1; } finally { r = r + 1000; } }
         let r = 0; for (let k = 0; k < 4; k++) {
             const g = in2(6); g.next(); for (let i = 0; i < 3; i++) r = r + g.next(i).value;
             r = r + g.throw(7).value; r = r + (k % 2 ? g.return(5).value : g.next(1).value); for (const x of in1(5)) r = r + (x | 0);
         } r;",
        // Accessors and a class field.
        "class A { q = 2; get p() { return this.q + 1; } set p(v) { this.q = v; } }
         function acc(a, n) { for (let i = 0; i < n; i++) a.p = a.p + i; return a.p; }
         let r = 0; for (let k = 0; k < 4; k++) r = r + acc(new A(), 9); r;",
    ];

    /// Each script gives its T0 result under the forced tier, and each one gets T1 code (its
    /// own compiled count goes up), so no script passes in T0 alone.
    #[test]
    fn forced_tier_gives_the_t0_results() {
        let _l = lock();
        for src in SCRIPTS {
            let before = report();
            let (want, got) = t0_and(FORCE, src);
            let after = report();
            assert!(matches!(want, Ok(Some(_))), "{src}: T0 gives {want:?}");
            assert_eq!(got, want, "{src}: the forced tier against T0");
            let n = after.compiled - before.compiled;
            assert!(
                n > 0,
                "{src}: the forced tier compiled nothing ({before} -> {after})"
            );
            assert!(
                after.text - before.text > 64 * n,
                "{src}: each function has text ({before} -> {after})"
            );
        }
    }

    /// The same with [`crate::far`] on every processor: each table call and each exit goes through the stubs,
    /// in both forms.
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn the_far_jumps_give_the_t0_results() {
        let _l = lock();
        for dispatch in [Dispatch::Sibling, Dispatch::Match] {
            let exec = exec_options_for(Preset::JIT, FORCE, dispatch).expect("T1 in this build");
            let exec = exec.far_jumps(Some(crate::far::made()));
            for src in SCRIPTS {
                let before = report().compiled;
                let (want, got) = guarded(move || {
                    let t0 = run_under(dispatch, ExecOptions::jit(), src);
                    (t0, run_under(dispatch, exec, src))
                });
                assert!(matches!(want, Ok(Some(_))), "{src}: T0 gives {want:?}");
                assert_eq!(got, want, "{dispatch:?}, {src}");
                assert!(
                    report().compiled > before,
                    "{dispatch:?}, {src}: no T1 code"
                );
            }
        }
    }

    /// The test hook: the private `compile` with an int32 tag with bit 1 set, so code made by
    /// it gives 7 for `LdaSmi 5`.
    fn tagged(cx: &mut TierCx<'_>, f: FunctionRef<'_>, control: Control) {
        if f.tier().state() != TierState::Idle || !f.has_vector() {
            return;
        }
        let mut lay = layout();
        lay.values.int32_tag |= 2;
        if let Err(cause) = compile(cx, f, lay, control, false, TestControls::default()) {
            cx.refuse(f, cause);
        }
    }

    /// Rule I-7 of S6: the mask of the request says "cell" for the Values that
    /// `Value::is_cell` says it for: not for each immediate, the int32 edges and doubles; yes
    /// for each address bit of a cell.
    #[test]
    fn the_cell_mask_is_the_value_rule() {
        let mask = layout().values.not_cell_mask;
        let mut samples = vec![
            Value::UNDEFINED,
            Value::NULL,
            Value::TRUE,
            Value::FALSE,
            Value::EMPTY,
        ];
        samples.extend([0, 1, -1, i32::MIN, i32::MAX].map(Value::int32));
        samples.extend(
            [
                0.0,
                -0.0,
                0.5,
                -1.5,
                f64::NAN,
                f64::INFINITY,
                f64::MIN,
                5e-324,
            ]
            .map(Value::double),
        );
        for v in samples {
            let bits = v.to_bits();
            assert!(!v.is_cell(), "{bits:#x}");
            assert_ne!(bits & mask, 0, "{bits:#x}");
        }
        // 1 rotated run of ones: the aarch64 `tst` takes it as its immediate.
        assert_eq!(mask.rotate_left(15), (1 << 17) - 1, "{mask:#x}");
        // The bits of a cell Value are the address of the cell: 8-byte aligned, below 2^47.
        for bit in 3..47 {
            let bits = 1u64 << bit;
            assert!(Value::is_valid_bits(bits), "{bits:#x}");
            assert_eq!(bits & mask, 0, "{bits:#x}");
        }
    }

    /// The table of [`tagged`] that makes code of the form `control`.
    fn tagged_hooks(control: Control) -> &'static TierHooks {
        static N: TierHooks = TierHooks {
            on_hot: |cx, f, _| tagged(cx, f, Control::Nested),
            on_osr: |_, _, _| 0,
            on_invalidate: |_, _| {},
        };
        static T: TierHooks = TierHooks {
            on_hot: |cx, f, _| tagged(cx, f, Control::Threaded),
            on_osr: |_, _, _| 0,
            on_invalidate: |_, _| {},
        };
        match control {
            Control::Nested => &N,
            Control::Threaded => &T,
        }
    }

    const FIVES: &str = "function five() { return 5; }
                         let r = 0; for (let k = 0; k < 3; k++) r = r * 10 + five(); r;";

    /// The result of [`FIVES`] with the [`tagged`] code of the form `control`. Form N: the
    /// first call is the offer, which runs in T0 (5), and the next 2 run the code (7). Form T:
    /// the offer call enters the new code too.
    fn tagged_result(control: Control) -> i32 {
        match control {
            Control::Nested => 577,
            Control::Threaded => 777,
        }
    }

    #[test]
    fn the_library_code_runs() {
        let _l = lock();
        let (t0, forced) = t0_and(FORCE, FIVES);
        assert_eq!(t0, Ok(Some(555)));
        assert_eq!(forced, Ok(Some(555)));
        // The negative control, with the form that the library takes for this build.
        let control = control_for(Dispatch::DEFAULT);
        assert_eq!(
            control,
            if cfg!(debug_assertions) {
                Control::Nested
            } else {
                Control::Threaded
            }
        );
        let exec = ExecOptions::jit().tier_hooks(tagged_hooks(control), TierStart::FirstEntry);
        let tagged = guarded(move || run(exec, FIVES));
        assert_eq!(tagged, Ok(Some(tagged_result(control))));
    }

    /// The form that the library takes for a dispatch runs in an isolate with that dispatch, in
    /// debug and release: form T under Sibling, form N under Match. The
    /// last part is the pair that must be safe: form T code in an isolate with the match loop
    /// never runs, so the result is the T0 result.
    #[test]
    fn the_library_form_follows_the_dispatch() {
        let _l = lock();
        assert_eq!(control_for(Dispatch::Match), Control::Nested);
        assert_eq!(control_for(Dispatch::Sibling), Control::Threaded);
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            let control = control_for(dispatch);
            let exec = ExecOptions::jit().tier_hooks(tagged_hooks(control), TierStart::FirstEntry);
            let got = guarded(move || run_under(dispatch, exec, FIVES));
            assert_eq!(got, Ok(Some(tagged_result(control))), "{dispatch:?}");
        }
        let exec =
            ExecOptions::jit().tier_hooks(tagged_hooks(Control::Threaded), TierStart::FirstEntry);
        let got = guarded(move || run_under(Dispatch::Match, exec, FIVES));
        assert_eq!(got, Ok(Some(555)), "form T code under the match loop");
    }

    /// The change of the code that [`biased`] makes: the bias in bytes (`ic_bias`, `slot_bias`),
    /// the function that gets code (`None`: each one), and a change of the facts.
    type Change = (u32, Option<u32>, fn(&mut VmLayout));

    thread_local! {
        static CHANGE: Cell<Change> = const { Cell::new((0, None, |_| {})) };
    }

    /// The test hook of the inline paths: the private `compile` with the library [`layout`] and
    /// the [`CHANGE`] of the thread. With a bias of 8, a load that the inline path answers gives
    /// the next field, slot or element (and a double result is doubled); the miss entry gives
    /// the right one.
    fn biased(cx: &mut TierCx<'_>, f: FunctionRef<'_>, control: Control) {
        let (bias, only, edit) = CHANGE.get();
        if f.tier().state() != TierState::Idle
            || !f.has_vector()
            || only.is_some_and(|id| id != f.function_id())
        {
            return;
        }
        let mut lay = layout();
        edit(&mut lay);
        let tests = TestControls {
            ic_bias: bias,
            slot_bias: bias,
            ..TestControls::default()
        };
        if let Err(cause) = compile(cx, f, lay, control, false, tests) {
            cx.refuse(f, cause);
        }
    }

    /// The table of [`biased`] with the form that the library takes for `dispatch`.
    fn biased_hooks(dispatch: Dispatch) -> &'static TierHooks {
        static N: TierHooks = TierHooks {
            on_hot: |cx, f, _| biased(cx, f, Control::Nested),
            on_osr: |_, _, _| 0,
            on_invalidate: |_, _| {},
        };
        static T: TierHooks = TierHooks {
            on_hot: |cx, f, _| biased(cx, f, Control::Threaded),
            on_osr: |_, _, _| 0,
            on_invalidate: |_, _| {},
        };
        match control_for(dispatch) {
            Control::Nested => &N,
            Control::Threaded => &T,
        }
    }

    /// The result of `src` under [`biased`] with `change`.
    fn changed_result(
        dispatch: Dispatch,
        src: String,
        change: Change,
    ) -> Result<Option<i32>, String> {
        let exec = ExecOptions::jit().tier_hooks(biased_hooks(dispatch), TierStart::FirstEntry);
        guarded(move || {
            CHANGE.set(change);
            run_under(dispatch, exec, &src)
        })
    }

    /// The code of the library answers a named load itself: with the facts, the limits and the
    /// env of this module, an own field and a field of a prototype come from the inline path
    /// from the second execution on (the first one fills the slot). The controls: with no site
    /// allowed, no IC word in reach, or no prototype facts, the miss entry answers. Each of
    /// these gives the T0 result with no bias, so no other test of the library sees it.
    #[test]
    fn the_library_load_is_inline() {
        type Edit = fn(&mut VmLayout);
        const NONE: Edit = |_| {};
        const NO_SITES: Edit = |l| l.ic.sites_max = 0;
        const NO_CELLS: Edit = |l| l.ic.cell_max = 0;
        const NO_PROTO: Edit = |l| l.ic.proto = None;
        let _l = lock();
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            for (object, name, edit, want) in [
                ("{a: 1, b: 2}", "own, the library facts", NONE, 122),
                ("{a: 1, b: 2}", "own, no site", NO_SITES, 111),
                ("{a: 1, b: 2}", "own, no cell in reach", NO_CELLS, 111),
                ("{a: 1, b: 2}", "own, no prototype facts", NO_PROTO, 122),
                (
                    "{__proto__: {a: 1, b: 2}}",
                    "prototype, the library facts",
                    NONE,
                    122,
                ),
                (
                    "{__proto__: {a: 1, b: 2}}",
                    "prototype, no prototype facts",
                    NO_PROTO,
                    111,
                ),
            ] {
                let src = format!(
                    "function f(o) {{ return o.a; }} const o = {object};
                     let r = 0; for (let k = 0; k < 3; k++) r = r * 10 + f(o); r;"
                );
                let got = changed_result(dispatch, src, (8, Some(1), edit));
                assert_eq!(got, Ok(Some(want)), "{name}: {dispatch:?}");
            }
        }
    }

    /// The same for the paths of S6 head 2, with the heap facts and the number facts of the
    /// library: a warm site answers itself (222), and with 1 wrong fact the miss entry answers
    /// (111), so a wrong fact in [`layout`] shows here and not only as slow code.
    #[test]
    fn the_library_head_2_paths_are_inline() {
        type Edit = fn(&mut VmLayout);
        /// A compare has no slot to move: `true` and `false` of the text change places.
        const FLIP: Edit = |l| core::mem::swap(&mut l.values.true_, &mut l.values.false_);
        // (the path, the script up to the calls of its function 1, the call that fills the
        // slots, the call, the change of the right facts, the changes that make it miss)
        type Row = (
            &'static str,
            &'static str,
            &'static str,
            &'static str,
            Edit,
            &'static [Edit],
        );
        const NONE: Edit = |_| {};
        const ROWS: &[Row] = &[
            (
                "a context slot",
                "{ let a = 1, b = 2; var f = function () { return a; b; }; }",
                "f();",
                "f()",
                NONE,
                // The second one: the bound test reads the ShapeId of the context (0) in the
                // place of its length, so no index is below it.
                &[
                    |l| l.heap.kind_context += 1,
                    |l| l.heap.context_length = layout::SHAPE_ID_BYTE,
                ],
            ),
            (
                "a keyed load outside the record window",
                "function f(a, i) { return a[i]; } const a = [1, 2];",
                "for (let i = 0; i < 200; i++) f(a, 0);",
                "f(a, 0)",
                NONE,
                &[
                    |l| l.heap.kind_array += 1,
                    |l| l.heap.kind_elements += 1,
                    |l| l.heap.window_floor = 0,
                ],
            ),
            (
                "a keyed load of doubles",
                "function f(a, i) { return a[i]; } const a = [1.5, 2.5];",
                "for (let i = 0; i < 200; i++) f(a, 0);",
                "(f(a, 0) - 0.5)",
                NONE,
                &[|l| l.heap.kind_elements_double += 1],
            ),
            (
                "a keyed store",
                "function f(a, i, v) { a[i] = v; return a[1]; }",
                "f([1, 1, 1], 0, 2);",
                "f([1, 1, 1], 0, 2)",
                NONE,
                &[|l| l.heap.kind_array += 1],
            ),
            (
                "a sum of doubles",
                "function f(a, b) { return a + b; }",
                "f(0.25, 0.25);",
                "(f(0.25, 0.25) * 2)",
                NONE,
                &[|l| l.number.binary_hint = 1 << 30],
            ),
            (
                "a compare of doubles",
                "function f(a, b) { return a < b; }",
                "f(0.5, 1);",
                "(f(0.5, 1) ? 1 : 2)",
                FLIP,
                &[|l| {
                    FLIP(l);
                    l.number.compare_hint = 1 << 30;
                }],
            ),
            (
                "a null test of an object",
                "function f(a) { return a == null; } const o = {};",
                "f(o); f(null);",
                "(f(o) ? 2 : 1)",
                FLIP,
                &[
                    |l| {
                        FLIP(l);
                        l.number.nullish_hint = 1 << 30;
                    },
                    |l| {
                        FLIP(l);
                        l.number.receiver_hint = 1 << 30;
                    },
                    |l| {
                        FLIP(l);
                        l.heap.kind_object += 1;
                    },
                ],
            ),
            (
                "a named store of an int32",
                "function f(o, v) { o.a = v; } const o = {a: 1, b: 1};",
                "f(o, 3);",
                "(f(o, 5), o.b === 5 ? 2 : 1)",
                NONE,
                // With no bit for the field kind of `a`: 2 kinds that no handler has.
                &[|l| l.store.int32 = 15],
            ),
            (
                "a load with 2 shapes",
                "function f(o) { return o.a; } const p = {c: 0, a: 1, b: 2}, o = {a: 1, b: 2};",
                "f(p); f(o);",
                "f(o)",
                NONE,
                &[|l| l.ic.poly.count = 1],
            ),
            (
                "the length of a string",
                "function f(o) { return o.length; }",
                "f('ab');",
                "(f('abc') === 11 ? 2 : 1)",
                NONE,
                &[|l| l.length.string = 99, |l| l.length.kind_last = 0],
            ),
            (
                "the length of an Array",
                "function f(o) { return o.length; }",
                "f([]);",
                "(f([1, 2]) === 10 ? 2 : 1)",
                NONE,
                &[|l| l.length.array = 99],
            ),
            (
                "a named store of a double",
                "function f(o, v) { o.a = v; } const o = {a: 0.5, b: 0.5};",
                "f(o, 1.5);",
                "(f(o, 2.5), o.b === 2.5 ? 2 : 1)",
                NONE,
                &[|l| l.store.number = 15],
            ),
            (
                "a named store of a string",
                "function f(o, v) { o.a = v; } const o = {a: 'x', b: 'x'};",
                "f(o, 'y');",
                "(f(o, 'z'), o.b === 'z' ? 2 : 1)",
                NONE,
                &[|l| l.store.heap = 15],
            ),
            (
                "a property of the global object",
                "function f() { return ga; } var ga = 1, gb = 2;",
                "f();",
                "f()",
                NONE,
                &[|l| l.heap.global_handler += 1],
            ),
            (
                "a lexical binding",
                "function f() { return la; } let la = 1, lb = 2;",
                "f();",
                "f()",
                NONE,
                &[|l| l.ic.sites_max = 0],
            ),
        ];
        let _l = lock();
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            for &(name, start, warm, call, right, wrong) in ROWS {
                let src = format!(
                    "{start} {warm} let r = 0; for (let k = 0; k < 3; k++) r = r * 10 + {call}; r;"
                );
                let got = |edit| changed_result(dispatch, src.clone(), (8, Some(1), edit));
                assert_eq!(got(right), Ok(Some(222)), "{name}: {dispatch:?}");
                for (i, &edit) in wrong.iter().enumerate() {
                    let what = format!("{name}, wrong fact {i}: {dispatch:?}");
                    assert_eq!(got(edit), Ok(Some(111)), "{what}");
                }
            }
        }
    }

    /// The barrier of the named store with the library facts. The host is old (a full GC), so the
    /// first store of a cell takes the miss entry, which stores into `a` and logs the host; the
    /// next ones are inline and, with the bias, store into `b`. With another header byte in the
    /// place of the gc_state (the kind, always above the threshold) no store takes the entry.
    #[test]
    fn head_3b_the_library_store_has_the_barrier() {
        let _l = lock();
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            for (edit, want) in [
                ((|_| {}) as fn(&mut VmLayout), 122),
                (|l| l.store.gc_state += 1, 222),
            ] {
                let got = guarded(move || {
                    CHANGE.set((8, Some(1), edit));
                    let exec = ExecOptions::jit()
                        .tier_hooks(biased_hooks(dispatch), TierStart::FirstEntry);
                    let config = IsolateConfig {
                        dispatch,
                        ..IsolateConfig::default()
                    };
                    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
                    let run = |iso: &mut Isolate, src: &str| {
                        let sloppy = ep9_frontend::Strictness::Sloppy;
                        let unit = ep9_frontend::compile_script_with_completion(src, sloppy)
                            .expect("the script compiles");
                        iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
                            .map_err(|e| e.message)
                    };
                    run(
                        &mut iso,
                        "function f(o, v) { o.a = v; } var o = {a: 'x', b: 'x'}; f(o, 'y'); f(o, 'y'); 0;",
                    )
                    .expect("the first script runs");
                    iso.collect_garbage();
                    run(
                        &mut iso,
                        "let r = 0;
                         for (let k = 0; k < 3; k++) { const v = {k}; f(o, v); r = r * 10 + (o.b === v ? 2 : 1); } r;",
                    )
                });
                assert_eq!(got, Ok(Some(want)), "{dispatch:?}");
            }
        }
    }

    /// The calls of form T code are direct with the call facts of the library (T1 S6 head 3), for
    /// a callee with form T code and for one in T0. The argument count goes through the limit operand of
    /// entry 26 only on this way: with 1 more in `argc_shift` the callee gets 6 for the 3 arguments.
    /// Entry 22 reads the bytecode and gives the right count.
    #[test]
    fn the_library_calls_are_direct() {
        let _l = lock();
        let src = "function f(o, p) { return o.m(p, 0, 0); }
                   function m(a, b, c) { return this.v + arguments.length - 3; }
                   const o = {v: 1, m}, p = {v: 2};
                   for (let i = 0; i < 200; i++) f(o, p);
                   let r = 0; for (let k = 0; k < 3; k++) r = r * 10 + f(o, p); r;";
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            let direct = control_for(dispatch) == Control::Threaded;
            for only in [None, Some(1)] {
                let got = |edit| changed_result(dispatch, src.to_string(), (0, only, edit));
                let what = format!("{dispatch:?} {only:?}");
                assert_eq!(got(|_| {}), Ok(Some(111)), "{what}");
                let want = if direct { 444 } else { 111 };
                let moved = got(|l| l.call_site.argc_shift += 1);
                assert_eq!(moved, Ok(Some(want)), "{what}: twice the count");
            }
        }
    }

    /// Form T `leave_or_enter` (after `call_push` sets `out_pc = &0xFD`) checks
    /// `fi.slot.form() == SLOT_FORM_THREADED` using the library `layout()` before jumping to
    /// `entry + DE`: a non-threaded 0xFD callee (such as `spike-native` placement (b), form 0)
    /// leaves through `Cx.table[0xFD]` with `(cx, &0xFD, out_fp, out_acc)` intact instead of
    /// mis-entering at `entry + DE`; a form T callee (form 1) jumps directly to `entry + DE`.
    #[test]
    fn the_library_enter_checks_slot_form() {
        use crate::space::{PublishSink, Published};
        use crate::vm::IsolateTier;
        use std::io;
        use std::ops::Range;

        #[cfg(target_arch = "x86_64")]
        type HandlerFn = unsafe extern "sysv64" fn(*mut u8, *const u8, *mut u64, u64) -> u64;
        #[cfg(not(target_arch = "x86_64"))]
        type HandlerFn = unsafe extern "C" fn(*mut u8, *const u8, *mut u64, u64) -> u64;

        static ENTER_STUB: u8 = layout::STUB_ENTER_NATIVE;
        static EXIT_STUB: u8 = 0xff;
        const SENTINEL_ACC: u64 = 0x7ffe_0000_0000_002a; // int32(42)
        const ENTER_HANDLER_RET: u64 = 0x0000_0000_1234_5678;

        thread_local! {
            static NEXT_FP: Cell<*mut u64> = const { Cell::new(core::ptr::null_mut()) };
            static SAW_ENTER: Cell<Option<(usize, usize, usize, u64)>> = const { Cell::new(None) };
        }

        #[cfg(target_arch = "x86_64")]
        unsafe extern "sysv64" fn fake_call_push(
            cx: *mut u8,
            _fp: *mut u64,
            _off: u32,
            _resume: u64,
        ) -> u64 {
            // SAFETY: `cx` is the aligned fake Cx buffer from this test.
            unsafe {
                cx.add(layout::CX_OUT_PC)
                    .cast::<*const u8>()
                    .write(&ENTER_STUB);
                cx.add(layout::CX_OUT_FP)
                    .cast::<*mut u64>()
                    .write(NEXT_FP.get());
                cx.add(layout::CX_OUT_ACC).cast::<u64>().write(SENTINEL_ACC);
            }
            0
        }

        #[cfg(not(target_arch = "x86_64"))]
        unsafe extern "C" fn fake_call_push(
            cx: *mut u8,
            _fp: *mut u64,
            _off: u32,
            _resume: u64,
        ) -> u64 {
            // SAFETY: `cx` is the aligned fake Cx buffer from this test.
            unsafe {
                cx.add(layout::CX_OUT_PC)
                    .cast::<*const u8>()
                    .write(&ENTER_STUB);
                cx.add(layout::CX_OUT_FP)
                    .cast::<*mut u64>()
                    .write(NEXT_FP.get());
                cx.add(layout::CX_OUT_ACC).cast::<u64>().write(SENTINEL_ACC);
            }
            0
        }

        #[cfg(target_arch = "x86_64")]
        unsafe extern "sysv64" fn fake_enter_handler(
            cx: *mut u8,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
        ) -> u64 {
            SAW_ENTER.set(Some((cx.addr(), pc.addr(), fp.addr(), acc)));
            ENTER_HANDLER_RET
        }

        #[cfg(not(target_arch = "x86_64"))]
        unsafe extern "C" fn fake_enter_handler(
            cx: *mut u8,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
        ) -> u64 {
            SAW_ENTER.set(Some((cx.addr(), pc.addr(), fp.addr(), acc)));
            ENTER_HANDLER_RET
        }

        #[cfg(target_arch = "x86_64")]
        unsafe extern "sysv64" fn fake_exit_handler(
            _cx: *mut u8,
            _pc: *const u8,
            _fp: *mut u64,
            acc: u64,
        ) -> u64 {
            acc
        }

        #[cfg(not(target_arch = "x86_64"))]
        unsafe extern "C" fn fake_exit_handler(
            _cx: *mut u8,
            _pc: *const u8,
            _fp: *mut u64,
            acc: u64,
        ) -> u64 {
            acc
        }

        struct NullSink;
        impl PublishSink for NullSink {
            fn registry(&mut self, _: Range<usize>, _: u8) -> io::Result<()> {
                Ok(())
            }
            fn profiler(&mut self, _: Range<usize>, _: &str) {}
            fn slot(&mut self, _: usize) {}
        }

        let lay = super::layout();
        // A construct with that many arguments goes to entry 22 from its text.
        let many = "1, ".repeat(250);
        let unit = ep9_frontend::compile_script_with_completion(
            &format!(
                "function caller(g) {{ return new g({many}); }} function callee() {{ return 999; }}"
            ),
            ep9_frontend::Strictness::Sloppy,
        )
        .expect("compiles");
        let mut tier = IsolateTier::new().expect("code space");
        let mut publish_fn = |idx: usize| -> Published {
            let f = &unit.functions[idx];
            let req = CompileRequest {
                bytecode: &f.bytecode,
                handlers: &f.handlers,
                constants: &f.constants,
                register_count: f.register_count,
                parameter_count: f.parameter_count,
                flags: 0,
                has_vector: true,
                debug: false,
                arch: HOST,
                control: Control::Threaded,
                data: DataReg::Vector,
                count: false,
                layout: lay,
                tests: TestControls::default(),
            };
            let t = translate(&req).expect("translates");
            // SAFETY: the rows and the text are of 1 translation.
            let spec = unsafe { unwind_spec(&t.unwind) }.expect("unwind spec");
            let reserved = tier
                .space()
                .reserve(t.desc.text.len(), spec)
                .expect("reserve");
            let code = finalize_jit(
                &t.desc,
                &Env {
                    at: reserved.addr() as u64,
                    split: (u32::MAX, 0),
                    stubs: None,
                    cells: &[],
                },
            )
            .expect("finalize");
            let unwound = reserved
                .write(&code.text)
                .and_then(Closed::register_unwind)
                .expect("write");
            unwound.publish(&mut NullSink, "test").expect("publish")
        };
        let caller_code = publish_fn(1);
        let callee_code = publish_fn(2);

        let max_cx = [
            lay.cx_table as usize + 256 * 8,
            lay.cx_native_limit as usize + 8,
            lay.cx_out_fp as usize + 8,
            lay.cx_out_pc as usize + 8,
            lay.cx_out_acc as usize + 8,
            layout::CX_RT_INLINE + layout::RT_CALL_PUSH + 8,
        ]
        .into_iter()
        .max()
        .unwrap();
        let mut cx_buf = vec![0u64; max_cx.div_ceil(8) + 16];
        let cx_ptr = cx_buf.as_mut_ptr().cast::<u8>();
        let fi_words = [
            lay.fi_slot_entry,
            lay.fi_slot_form,
            lay.fi_vector,
            lay.fi_code,
        ]
        .into_iter()
        .max()
        .unwrap() as usize
            / 8
            + 8;
        let caller_fi = vec![0u64; fi_words];
        let mut callee_fi = vec![0u64; fi_words];
        let mut caller_stack = [0u64; 320];
        let mut callee_stack = [0u64; 32];
        // SAFETY: 16 words below and 304 words above `caller_fp` cover every header and local slot.
        let caller_fp = unsafe { caller_stack.as_mut_ptr().add(16) };
        // SAFETY: 16 words below and 16 words above `callee_fp` cover every header and local slot.
        let callee_fp = unsafe { callee_stack.as_mut_ptr().add(16) };
        let tag = |addr: usize| (addr as u64) ^ lay.native_word_offset;

        // SAFETY: offsets come from `super::layout()` and fit in the sized buffers above.
        unsafe {
            cx_ptr
                .add(layout::CX_RT_INLINE + layout::RT_CALL_PUSH)
                .cast::<usize>()
                .write(fake_call_push as *const () as usize);
            cx_ptr
                .add(lay.cx_table as usize + 8 * usize::from(layout::STUB_ENTER_NATIVE))
                .cast::<usize>()
                .write(fake_enter_handler as *const () as usize);
            cx_ptr
                .add(lay.cx_table as usize + 8 * usize::from(EXIT_STUB))
                .cast::<usize>()
                .write(fake_exit_handler as *const () as usize);
            caller_fp
                .cast::<u8>()
                .offset(lay.fp_function_info as isize)
                .cast::<u64>()
                .write(tag(caller_fi.as_ptr().addr()));
            callee_fp
                .cast::<u8>()
                .offset(lay.fp_function_info as isize)
                .cast::<u64>()
                .write(tag(callee_fi.as_ptr().addr()));
            callee_fp
                .cast::<u8>()
                .offset(lay.fp_return_pc as isize)
                .cast::<u64>()
                .write(tag(core::ptr::from_ref(&EXIT_STUB).addr()));
            callee_fp
                .cast::<u8>()
                .offset(lay.fp_caller_fp as isize)
                .cast::<u64>()
                .write(tag(caller_fp.addr()));
            callee_fi
                .as_mut_ptr()
                .cast::<u8>()
                .add(layout::FI_SLOT_ENTRY)
                .cast::<usize>()
                .write(callee_code.entry());
        }

        // SAFETY: `caller_code.entry()` is finalized form T code with the T0 handler ABI.
        let entry: HandlerFn = unsafe { core::mem::transmute(caller_code.entry()) };
        NEXT_FP.set(callee_fp);

        // Non-threaded 0xFD callees (form 0 like placement (b), or any byte != FORM_THREADED)
        // must leave through `Cx.table[0xFD]` with `(cx, &ENTER_STUB, callee_fp, SENTINEL_ACC)`.
        for form in [0u8, 2u8] {
            SAW_ENTER.set(None);
            // SAFETY: `FI_SLOT_FORM` is within `callee_fi`.
            unsafe {
                callee_fi
                    .as_mut_ptr()
                    .cast::<u8>()
                    .add(layout::FI_SLOT_FORM)
                    .write(form);
            }
            // SAFETY: `entry` is finalized form T code; `cx_ptr` and `caller_fp` are sized buffers
            // populated with valid table/slot pointers for this test.
            let r = unsafe { entry(cx_ptr, &ENTER_STUB, caller_fp, Value::UNDEFINED.to_bits()) };
            assert_eq!(r, ENTER_HANDLER_RET, "form {form} must leave to 0xFD");
            assert_eq!(
                SAW_ENTER.get(),
                Some((
                    cx_ptr.addr(),
                    core::ptr::from_ref(&ENTER_STUB).addr(),
                    callee_fp.addr(),
                    SENTINEL_ACC,
                )),
                "form {form} must preserve (cx, pc, fp, acc) for epilogue"
            );
        }

        // Positive control: form T (`SLOT_FORM_THREADED == 1`) enters `callee_code + DE` directly.
        SAW_ENTER.set(None);
        // SAFETY: `FI_SLOT_FORM` is within `callee_fi`.
        unsafe {
            callee_fi
                .as_mut_ptr()
                .cast::<u8>()
                .add(layout::FI_SLOT_FORM)
                .write(layout::SLOT_FORM_THREADED);
        }
        // SAFETY: `entry` is finalized form T code; `callee_code` is finalized form T code with a
        // valid direct-entry pad at `+DE` and exits via `EXIT_STUB`.
        let r = unsafe { entry(cx_ptr, &ENTER_STUB, caller_fp, Value::UNDEFINED.to_bits()) };
        assert_eq!(
            r,
            Value::int32(999).to_bits(),
            "form T must enter callee directly at entry + DE"
        );
        assert_eq!(SAW_ENTER.get(), None, "form T must not leave to 0xFD");
    }

    /// The facts records of `src` after a run with T0 (`None`) or under [`biased`] with no bias
    /// and the change of the facts `edit`.
    fn facts_of(dispatch: Dispatch, src: &str, edit: Option<fn(&mut VmLayout)>) -> Vec<String> {
        let exec = match edit {
            Some(edit) => {
                CHANGE.set((0, None, edit));
                ExecOptions::jit().tier_hooks(biased_hooks(dispatch), TierStart::FirstEntry)
            }
            // The vector of each function at its first call too, but no code.
            None => {
                static OFF: TierHooks = TierHooks {
                    on_hot: |_, _, _| {},
                    on_osr: |_, _, _| 0,
                    on_invalidate: |_, _| {},
                };
                ExecOptions::jit().tier_hooks(&OFF, TierStart::FirstEntry)
            }
        };
        let config = IsolateConfig {
            dispatch,
            ..IsolateConfig::default()
        };
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .expect("the script compiles");
        let hash = unit.content_hash();
        iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|_| ()))
            .map_err(|e| e.message)
            .expect("the script runs");
        assert_eq!(iso.gc_stats().collections, 0, "no GC in a compared run");
        let facts = ep9_vm::abi::export_facts(&iso, &hash).expect("the unit is loaded");
        facts
            .records()
            .map(|(k, v)| format!("{k:?} {v:?}"))
            .collect()
    }

    /// Rule R11 with the library [`layout`]: the records of a T1 run are those of T0. Each kind
    /// of array comes first at a budget around the end of the record window, so a window that is
    /// 1 unit too short leaves a record out (the negative control).
    #[test]
    fn the_library_facts_are_the_t0_facts() {
        let _l = lock();
        let mixed = "function get(a, i) { return a[i]; }
             function set(a, i, v) { a[i] = v; }
             function num(a, b) { return a * b + (a < b ? a - b : a / b); }
             function nul(a) { return a == null || a === undefined; }
             var g = 0;
             for (const a of [[1, 2], [0.5], ['x'], [1, , 3], [1, 2], 'ab', {0: 1}]) {
               g = g + 1; get(a, 0); get(a, 0); get(a, 1); set(a, 0, 1); set(a, 0, 0.5); set(a, 0, 'y');
             }
             for (const v of [1, 0.5, 3, 2.5, 'x', 1]) { num(v, 2); num(v, 2); num(2, v); }
             for (const v of [null, 1, {}, {}, [], undefined, 's']) { nul(v); nul(v); }";
        // 1 turn is 2 budget units (the loop and the call): the calls before it make it odd.
        let edges = (24..36).flat_map(|n| {
            ["", "get(a, 0);"].map(|odd| {
                format!(
                    "function get(a, i) {{ return a[i]; }} const a = [1, 2], d = [0.5, 1.5];
                     {odd} for (let i = 0; i < {n}; i++) get(a, 0); get(d, 0);"
                )
            })
        });
        let scripts: Vec<String> = edges.chain([mixed.to_string()]).collect();
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            let scripts = scripts.clone();
            guarded(move || {
                let mut left_out = 0;
                for src in &scripts {
                    let want = facts_of(dispatch, src, None);
                    assert!(!want.is_empty(), "T0 has facts: {src}");
                    let got = facts_of(dispatch, src, Some(|_| {}));
                    assert_eq!(got, want, "{dispatch:?}: {src}");
                    let short = facts_of(dispatch, src, Some(|l| l.heap.window_floor += 1));
                    left_out += usize::from(short != want);
                }
                assert!(left_out > 0, "{dispatch:?}: the edge of the window");
            });
        }
    }

    /// A JS call from T1 code to T1 code takes the direct path through the library: no native
    /// frame per JS call. On an 8 MiB thread `d(5e4)` fits the VM stack and gives the T0 result
    /// under the forced tier. The negative control: form N code (the table of the match loop)
    /// in the same isolate meets the native stack limit at `d(5e4)`. Release only (a debug
    /// sibling call is a real call).
    #[cfg(not(debug_assertions))]
    #[test]
    fn the_library_depth_is_the_vm_stack() {
        let _l = lock();
        let src = "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); }
                   let r = 0;
                   for (let k = 0; k < 3; k++) {
                     try { r = r + d(5e4); } catch (e) { r = r + (e instanceof RangeError ? 7 : 9); }
                   }
                   r;";
        let sibling = Dispatch::Sibling;
        let t0 = on_stack(8, 120, move || run_under(sibling, ExecOptions::jit(), src));
        assert_eq!(t0, Ok(Some(150_000)));
        let before = report().compiled;
        let form_t = exec_options_for(Preset::JIT, FORCE, sibling).expect("T1 in this build");
        let got = on_stack(8, 120, move || run_under(sibling, form_t, src));
        assert_eq!(got, t0, "form T");
        assert!(report().compiled > before, "no function got T1 code");
        let form_n =
            exec_options_for(Preset::JIT, FORCE, Dispatch::Match).expect("T1 in this build");
        let got = on_stack(8, 120, move || run_under(sibling, form_n, src));
        assert_eq!(got, Ok(Some(21)), "form N nests: a RangeError each time");
    }

    #[test]
    fn plain_tier_compiles_a_hot_loop() {
        let _l = lock();
        let src = "function f(n) { let s = 0; for (let i = 0; i < n; i++) s += i; return s; }
                   let r = 0; for (let k = 0; k < 20; k++) r = (r + f(5000)) | 0; r;";
        let before = report().compiled;
        let (want, got) = t0_and(PLAIN, src);
        let after = report().compiled;
        assert!(matches!(want, Ok(Some(_))), "T0 gives {want:?}");
        assert_eq!(got, want);
        assert!(
            after > before,
            "the plain tier compiled nothing ({before} -> {after})"
        );
    }

    #[test]
    fn a_generator_gets_code() {
        let _l = lock();
        let src = "function* g() { yield 1; yield 2; }
                   let r = 0; for (let k = 0; k < 3; k++) { for (const v of g()) r = r + v; } r;";
        let before = report();
        let (want, got) = t0_and(FORCE, src);
        let after = report();
        assert_eq!(want, Ok(Some(9)));
        assert_eq!(got, want);
        // The script and `g`. (The counts are those of the process: other tests add to them.)
        assert!(after.compiled >= before.compiled + 2, "{before} -> {after}");
        let cause = usize::from(ep9_baseline::Refusal::Generator.cause());
        assert_eq!(after.refused[cause], before.refused[cause], "{after}");
    }

    /// Generates a script with `count` functions `f0..f{count-1}`, each carrying `loads` cold
    /// named property loads so its T1 text is large while execution stays fast. `f_i` calls
    /// `f_{i+1}` (wrapping from `f_{count-1}` back to `f0`) so a single chain crosses every
    /// chunk boundary. Uses `o.zero` and `step` for control flow so `LdaSmi` tag tweaks only
    /// perturb the returned `5` / thrown `77`.
    fn multi_chunk_script(count: usize, loads: usize) -> String {
        let mut src = String::from("function sink() {}\n");
        let cold: String = (0..loads)
            .collect::<Vec<_>>()
            .chunks(4)
            .map(|c| {
                let args: Vec<String> = c.iter().map(|i| format!("o.p{i}")).collect();
                format!("sink({});", args.join(", "))
            })
            .collect::<Vec<_>>()
            .join(" ");
        for i in 0..count {
            let next = (i + 1) % count;
            let throw_arm = if i + 1 == count {
                " if (depth < o.zero) throw 77;"
            } else {
                ""
            };
            src.push_str(&format!(
                "function f{i}(o, depth, step) {{ if (o.cold) {{ {cold} }}{throw_arm} if (depth === o.zero) return 5; return 5 + f{next}(o, depth - step, step); }}\n"
            ));
        }
        src.push_str("const fs = [");
        for i in 0..count {
            src.push_str(&format!("f{i},"));
        }
        src.push_str(
            "];\n\
             const o = { cold: 0, zero: 0 };\n\
             let r = 0;\n\
             for (const g of fs) r = (r + g(o, 0, 1)) | 0;\n\
             for (let i = 0; i < 120; i++) r = (r + f0(o, 0, 1)) | 0;\n\
             r = (r + f0(o, 60, 1)) | 0;\n\
             try { f0(o, -1, 1); } catch (e) { r = (r + e) | 0; }\n\
             r;",
        );
        src
    }

    thread_local! {
        static TEST_CAP: Cell<usize> = const { Cell::new(crate::vm::ISOLATE_CODE_CAP) };
        static SEEN_CHUNKS: std::cell::RefCell<Vec<core::ops::Range<usize>>> =
            const { std::cell::RefCell::new(Vec::new()) };
        static SEEN_COMMITTED: Cell<usize> = const { Cell::new(0) };
        static SEEN_FNS: std::cell::RefCell<Vec<(u32, usize)>> =
            const { std::cell::RefCell::new(Vec::new()) };
        static TAG_ONLY_FN: Cell<Option<u32>> = const { Cell::new(None) };
    }

    /// Hook wrapper that pre-seeds the isolate tier slot with a capped [`IsolateTier`],
    /// optionally tags a single function id with `int32_tag |= 2` (for negative controls),
    /// and records the isolate's chunk ranges and compiled function locations.
    fn capped_offer(cx: &mut TierCx<'_>, f: FunctionRef<'_>, control: Control) {
        if cx.state().is_none() {
            let cap = TEST_CAP.get();
            *cx.state() = Some(Box::new(
                crate::vm::IsolateTier::new_with_cap(cap).expect("capped tier state"),
            ));
        }
        // The end of the used part of each chunk: a round can change the index of a chunk.
        let before_used: Vec<usize> = cx
            .state()
            .as_deref()
            .and_then(|s| s.downcast_ref::<crate::vm::IsolateTier>())
            .map(|t| t.spaces().iter().map(|s| s.base() + s.used()).collect())
            .unwrap_or_default();
        let was_idle = f.tier().state() == TierState::Idle;
        if TAG_ONLY_FN.get() == Some(f.function_id()) {
            tagged(cx, f, control);
        } else {
            offer(cx, f, control);
        }
        if let Some(tier) = cx
            .state()
            .as_deref()
            .and_then(|s| s.downcast_ref::<crate::vm::IsolateTier>())
        {
            let ranges: Vec<_> = tier.spaces().iter().map(|s| s.chunk_range()).collect();
            SEEN_COMMITTED.set(tier.committed());
            SEEN_CHUNKS.with(|c| *c.borrow_mut() = ranges);
            if was_idle && f.tier().state() == TierState::Installed {
                let placed = tier
                    .spaces()
                    .iter()
                    .enumerate()
                    .find(|(_, s)| !before_used.contains(&(s.base() + s.used())))
                    .map(|(i, _)| i)
                    .expect("newly installed function must have consumed space in a chunk");
                SEEN_FNS.with(|v| v.borrow_mut().push((f.function_id(), placed)));
            }
        }
    }

    fn capped_hooks(dispatch: Dispatch) -> &'static TierHooks {
        static N: TierHooks = TierHooks {
            on_hot: |cx, f, _| capped_offer(cx, f, Control::Nested),
            on_osr: |_, _, _| 0,
            on_invalidate: |_, _| {},
        };
        static T: TierHooks = TierHooks {
            on_hot: |cx, f, _| capped_offer(cx, f, Control::Threaded),
            on_osr: |_, _, _| 0,
            on_invalidate: |_, _| {},
        };
        match control_for(dispatch) {
            Control::Nested => &N,
            Control::Threaded => &T,
        }
    }

    #[test]
    fn a_full_space_refuses_and_runs_t0() {
        let _l = lock();
        let later = || ROUNDS.totals()[4];
        // Tests with no lock count refusals of other causes at the same time.
        let space = usize::from(CAUSE_SPACE);
        // 1. Single-chunk cap: a round never gives the newest chunk back, so the functions that ask
        //    after chunk 0 (CHUNK_LEN) is full run in T0.
        let mut src = String::new();
        let n = 3000;
        for i in 0..n {
            src.push_str(&format!(
                "function f{i}(x) {{ let s = x + {i}; if (s > 5) {{ s = s - 1; }} else {{ s = s + 1; }} return s; }}\n"
            ));
        }
        src.push_str("const fs = [");
        for i in 0..n {
            src.push_str(&format!("f{i},"));
        }
        src.push_str("];\nlet r = 0; for (let k = 0; k < 2; k++) { for (const g of fs) r = (r + g(k)) | 0; } r;");
        let want = {
            let src = src.clone();
            guarded(move || run(ExecOptions::jit(), &src))
        };
        assert!(matches!(want, Ok(Some(_))), "T0 gives {want:?}");
        let (before, asked) = (report(), later());
        let (got, chunks, committed) = {
            let src = src.clone();
            guarded(move || {
                TEST_CAP.set(crate::vm::CHUNK_LEN);
                TAG_ONLY_FN.set(None);
                SEEN_CHUNKS.with(|c| c.borrow_mut().clear());
                SEEN_FNS.with(|v| v.borrow_mut().clear());
                SEEN_COMMITTED.set(0);
                let exec = ExecOptions::jit()
                    .tier_hooks(capped_hooks(Dispatch::DEFAULT), TierStart::FirstEntry);
                let got = run(exec, &src);
                (
                    got,
                    SEEN_CHUNKS.with(|c| c.borrow().len()),
                    SEEN_COMMITTED.get(),
                )
            })
        };
        let after = report();
        assert_eq!(got, want);
        assert_eq!(chunks, 1, "capped at 1 chunk");
        assert_eq!(committed, crate::vm::CHUNK_LEN);
        assert!(
            later() > asked,
            "each function found room: {before} -> {after}"
        );
        assert_eq!(
            after.refused[space], before.refused[space],
            "a full space is no refusal"
        );
        assert!(after.compiled > before.compiled, "{before} -> {after}");

        // 2. Two-chunk cap (1 MiB): grows from chunk 0 -> chunk 1, executes compiled code from
        //    both chunks, then finds no room at the cap and falls back to T0.
        let fat = multi_chunk_script(28, 220);
        let want = {
            let fat = fat.clone();
            guarded(move || run(ExecOptions::jit(), &fat))
        };
        assert!(matches!(want, Ok(Some(_))), "T0 gives {want:?}");
        let (before, asked) = (report(), later());
        let (got, chunks, committed) = {
            let fat = fat.clone();
            guarded(move || {
                TEST_CAP.set(2 * crate::vm::CHUNK_LEN);
                TAG_ONLY_FN.set(None);
                SEEN_CHUNKS.with(|c| c.borrow_mut().clear());
                SEEN_FNS.with(|v| v.borrow_mut().clear());
                SEEN_COMMITTED.set(0);
                let exec = ExecOptions::jit()
                    .tier_hooks(capped_hooks(Dispatch::DEFAULT), TierStart::FirstEntry);
                let got = run(exec, &fat);
                (
                    got,
                    SEEN_CHUNKS.with(|c| c.borrow().len()),
                    SEEN_COMMITTED.get(),
                )
            })
        };
        let after = report();
        assert_eq!(got, want);
        assert_eq!(chunks, 2, "grew to chunk 1 before hitting the 2-chunk cap");
        assert_eq!(committed, 2 * crate::vm::CHUNK_LEN);
        assert!(
            later() > asked,
            "each function found room: {before} -> {after}"
        );
        assert_eq!(
            after.refused[space], before.refused[space],
            "a full space is no refusal"
        );
        assert!(after.compiled > before.compiled, "{before} -> {after}");
    }

    /// Multi-chunk growth across chunk 0 -> chunk 1 -> chunk 2 using the default
    /// `ISOLATE_CODE_CAP`, executing compiled functions across every chunk boundary under both
    /// Form N (`Dispatch::Match`) and Form T direct calls (`Dispatch::Sibling`), plus
    /// cross-chunk exception unwinding and per-chunk negative controls proving compiled T1 code
    /// in chunk 0, chunk 1, and chunk 2 all executed.
    #[test]
    fn multi_chunk_growth_and_cross_chunk_calls() {
        let _l = lock();
        let count = 24;
        let src = multi_chunk_script(count, 300);
        let cause = usize::from(CAUSE_SPACE);
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            let want = {
                let src = src.clone();
                guarded(move || run_under(dispatch, ExecOptions::jit(), &src))
            };
            assert!(
                matches!(want, Ok(Some(_))),
                "{dispatch:?}: T0 gives {want:?}"
            );
            // Real library hook (uncapped, ISOLATE_CODE_CAP = 16 MiB).
            let exec = exec_options_for(Preset::JIT, FORCE, dispatch).expect("T1 in this build");
            let before = report();
            let got = {
                let src = src.clone();
                guarded(move || run_under(dispatch, exec, &src))
            };
            let after = report();
            assert_eq!(got, want, "{dispatch:?}: T1 matches T0 across chunks");
            assert_eq!(
                after.refused[cause], before.refused[cause],
                "{dispatch:?}: unexpected CAUSE_SPACE refusal: {before} -> {after}"
            );
            assert!(
                after.compiled - before.compiled >= count as u64,
                "{dispatch:?}: expected all {count} functions compiled: {before} -> {after}"
            );
            assert!(
                after.text - before.text > 2 * (crate::vm::CHUNK_LEN as u64),
                "{dispatch:?}: expected > 1 MiB text across >= 3 chunks: {before} -> {after}"
            );

            // Inspect chunks and function placement across chunk 0, chunk 1, chunk 2.
            let (got_inspected, chunks, committed, fns) = {
                let src = src.clone();
                guarded(move || {
                    TEST_CAP.set(crate::vm::ISOLATE_CODE_CAP);
                    TAG_ONLY_FN.set(None);
                    SEEN_CHUNKS.with(|c| c.borrow_mut().clear());
                    SEEN_FNS.with(|v| v.borrow_mut().clear());
                    SEEN_COMMITTED.set(0);
                    let exec = ExecOptions::jit()
                        .tier_hooks(capped_hooks(dispatch), TierStart::FirstEntry);
                    let got = run_under(dispatch, exec, &src);
                    (
                        got,
                        SEEN_CHUNKS.with(|c| c.borrow().clone()),
                        SEEN_COMMITTED.get(),
                        SEEN_FNS.with(|v| v.borrow().clone()),
                    )
                })
            };
            assert_eq!(got_inspected, want, "{dispatch:?}: inspected run");
            assert!(
                chunks.len() >= 3,
                "{dispatch:?}: expected >= 3 chunks, got {} (committed={committed})",
                chunks.len()
            );
            assert!(
                (3 * crate::vm::CHUNK_LEN..=crate::vm::ISOLATE_CODE_CAP).contains(&committed),
                "{dispatch:?}: committed={committed}"
            );
            for (i, a) in chunks.iter().enumerate() {
                for (j, b) in chunks.iter().enumerate().skip(i + 1) {
                    assert!(
                        a.end <= b.start || b.end <= a.start,
                        "{dispatch:?}: chunks {i} ({a:x?}) and {j} ({b:x?}) overlap"
                    );
                }
            }
            // Pick one compiled function from chunk 0, one from chunk 1, and one from chunk 2+
            // (excluding script 0 and sink 1: f0..f23 are ids 2..=25).
            let fn_in = |chunk_idx: usize| -> u32 {
                fns.iter()
                    .find(|&&(id, ci)| id >= 2 && ci == chunk_idx)
                    .map(|&(id, _)| id)
                    .unwrap_or_else(|| {
                        panic!("{dispatch:?}: no compiled f_i in chunk {chunk_idx}: {fns:?}")
                    })
            };
            let id_chunk0 = fn_in(0);
            let id_chunk1 = fn_in(1);
            let id_chunk2 = fn_in(2);

            // Negative controls: tag a single function in chunk 0, chunk 1, and chunk 2 in
            // turn with `int32_tag |= 2` (`return 5` -> `7`) while all other functions use the
            // real layout. A shifted result in each run proves compiled T1 code in that chunk
            // actually executed in the cross-chunk call chain.
            for (label, id) in [
                ("chunk 0", id_chunk0),
                ("chunk 1", id_chunk1),
                ("chunk 2", id_chunk2),
            ] {
                let src = src.clone();
                let got_tagged = guarded(move || {
                    TEST_CAP.set(crate::vm::ISOLATE_CODE_CAP);
                    TAG_ONLY_FN.set(Some(id));
                    let exec = ExecOptions::jit()
                        .tier_hooks(capped_hooks(dispatch), TierStart::FirstEntry);
                    run_under(dispatch, exec, &src)
                });
                assert_ne!(
                    got_tagged, want,
                    "{dispatch:?}: tagged function {id} in {label} must shift result from T0"
                );
            }
        }
    }

    /// Failed `finalize_jit` (including ARM64 `A64Branch19` > 1 MiB overflow on an oversized
    /// object) rolls back the unwritten reservation: restores the cursor for an existing chunk
    /// and pops/releases any chunk allocated solely for that reservation.
    #[test]
    fn failed_finalize_releases_grown_chunk_and_rewinds_cursor() {
        use ep9_baseline::Share;
        use ep9_masm::{Assembler, Form, Target};

        fn bad_translation(oversized: bool) -> Translation {
            let desc = {
                #[cfg(target_arch = "aarch64")]
                {
                    use ep9_masm::enc::a64::*;
                    let mut a = Assembler::new(ep9_masm::Arch::A64);
                    if oversized {
                        // Exact ARM64 `native_stack_check` overflow: `b.ls` has ±1 MiB reach,
                        // and the cold target is 1.5 MiB forward.
                        let overflow = a.new_label();
                        a.a64(
                            b_cond(Cond::Ls, 0).expect("b.ls"),
                            Form::A64Branch19,
                            Target::Local(overflow),
                        )
                        .expect("a64 field");
                        let nops = (3 * crate::vm::CHUNK_LEN) / 4;
                        for _ in 0..nops {
                            a.put32(ret());
                        }
                        a.bind(overflow).expect("bind overflow");
                        a.put32(ret());
                    } else {
                        a.a64(bl(0).expect("bl"), Form::A64Branch26, Target::Stub(0))
                            .expect("a64 stub field");
                        for _ in 0..15 {
                            a.put32(ret());
                        }
                    }
                    a.finish().expect("finish desc")
                }
                #[cfg(target_arch = "x86_64")]
                {
                    use ep9_masm::enc::x64::*;
                    let mut a = Assembler::new(ep9_masm::Arch::X64);
                    let c = call_rel32(0).expect("call rel32");
                    a.x64(
                        c.as_bytes(),
                        c.field().expect("rel32 field"),
                        Form::X64Rel32,
                        Target::Stub(0),
                    )
                    .expect("x64 stub field");
                    let pad = if oversized {
                        3 * crate::vm::CHUNK_LEN
                    } else {
                        59
                    };
                    a.put(&vec![0x90u8; pad]);
                    a.finish().expect("finish desc")
                }
            };
            Translation {
                desc,
                sites: Vec::new(),
                calls: Vec::new(),
                tail_jumps: Vec::new(),
                unwind: Vec::new(),
                share: Share::default(),
                loops: Vec::new(),
            }
        }

        thread_local! {
            static CHECKED: Cell<bool> = const { Cell::new(false) };
        }

        fn check_hook(cx: &mut TierCx<'_>, f: FunctionRef<'_>, _reason: HotReason) {
            if f.function_id() != 1 || CHECKED.get() {
                return;
            }
            CHECKED.set(true);
            let mut held = Held::take(cx).expect("tier state");
            // Take one baseline object in chunk 0 first so `used > 0`.
            // SAFETY: the object gets no text, and nothing registers its info.
            let unwind = unsafe { unwind_spec(&[]) }.expect("empty unwind");
            let r = held.reserve(64, unwind).expect("base reserve");
            drop(r);
            let chunks_before = held.spaces().len();
            let committed_before = held.committed();
            let used_before = held.code_space().used();

            // 1. Oversized translation (> 1 MiB) grows a new chunk, fails `finalize_jit`,
            //    and releases the grown chunk cleanly.
            let big = bad_translation(true);
            assert_eq!(
                place(&mut held, cx, f, &big, Control::Nested),
                Err(CAUSE_FINALIZE)
            );
            assert_eq!(held.spaces().len(), chunks_before);
            assert_eq!(held.committed(), committed_before);
            assert_eq!(held.code_space().used(), used_before);

            // 2. Small translation fits in existing chunk 0, fails `finalize_jit`, and rewinds
            //    chunk 0's cursor cleanly.
            let small = bad_translation(false);
            assert_eq!(
                place(&mut held, cx, f, &small, Control::Nested),
                Err(CAUSE_FINALIZE)
            );
            assert_eq!(held.spaces().len(), chunks_before);
            assert_eq!(held.committed(), committed_before);
            assert_eq!(held.code_space().used(), used_before);

            held.put_back(cx);
        }

        static HOOKS: TierHooks = TierHooks {
            on_hot: check_hook,
            on_osr: |_, _, _| 0,
            on_invalidate: |_, _| {},
        };

        let _l = lock();
        let ran = guarded(|| {
            CHECKED.set(false);
            let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
            let res = run(exec, "function f() { return 1; } f();");
            (res, CHECKED.get())
        });
        assert_eq!(ran.0, Ok(Some(1)));
        assert!(ran.1, "check_hook must have executed");
    }

    /// The 2 limits of the library fit each other on both targets: a function with more named
    /// loads than the site cap, 4 for each call, has room in an empty code space. (A call has a
    /// feedback slot too. With 1 for each load, the loads past 1,023 are out of reach of the
    /// data register, so the cap would not be what ends the inline paths.)
    #[test]
    fn head_3b_the_site_cap_fits_the_code_space() {
        let cap = layout().ic.sites_max;
        let loads: Vec<String> = (0..cap + 40).map(|i| format!("o.p{i}")).collect();
        let calls: Vec<String> = loads
            .chunks(4)
            .map(|c| format!("g({});", c.join(", ")))
            .collect();
        let src = format!("function f(o, g) {{ {} }}", calls.join(" "));
        let unit = ep9_frontend::compile_script(&src, ep9_frontend::Strictness::Sloppy)
            .expect("the script compiles");
        let f = &unit.functions[1];
        for arch in [Arch::A64, Arch::X64] {
            let t = translate(&CompileRequest {
                bytecode: &f.bytecode,
                handlers: &f.handlers,
                constants: &f.constants,
                register_count: f.register_count,
                parameter_count: f.parameter_count,
                flags: 0,
                has_vector: true,
                debug: false,
                arch,
                control: Control::Nested,
                data: DataReg::Vector,
                count: false,
                layout: layout(),
                tests: TestControls::default(),
            })
            .expect("translates");
            let loads = t.share.sites[ep9_baseline::TextClass::Load as usize];
            assert_eq!(loads, cap, "{arch:?}: the loads with an inline path");
            let (text, room) = (t.desc.text.len(), crate::vm::CHUNK_LEN);
            assert!(
                text <= room,
                "{arch:?}: {text} bytes of text, {room} of space"
            );
        }
    }

    /// The env of the P4 child process.
    const PERMIT_CHILD: &str = "EP9_TIER_PERMIT_CHILD";

    /// P4c, the child of [`the_producer_does_not_run_without_the_permit`]: a new test process
    /// with no set of the process permit. Does nothing unless the parent started it. It never
    /// calls `lock()` or the test grant.
    #[test]
    fn permit_child_forced_tier_with_no_permit() {
        use crate::permit::{Permit, permit, set_permit};
        if std::env::var_os(PERMIT_CHILD).is_none() {
            return;
        }
        // The first read of the permit is a call with no T1 flag: it fixes the permit as NONE.
        assert_eq!(
            exec_options(Preset::JIT, TierFlags::OFF),
            Ok(ExecOptions::jit())
        );
        let late = set_permit(Permit::BUILD).expect_err("the call with no T1 flag read the permit");
        assert!(late.contains("before the first isolate"), "{late}");
        assert_eq!(permit(), Permit::NONE);
        // No T1 in the permit: each T1 flag is an error (M-R6). The permit comes before the
        // preset, so the jitless preset gives the permit error too.
        for flags in [FORCE, PLAIN] {
            for preset in [Preset::JIT, Preset::JITLESS] {
                let e = exec_options(preset, flags).expect_err("no T1 in the permit");
                assert!(e.contains("process permit"), "{flags:?}, {preset:?}: {e}");
            }
        }
        // The library hooks without exec_options (on purpose): every compile refuses with
        // CAUSE_PERMIT, and the functions run in T0. Each of them would compile.
        let exec = ExecOptions::jit().tier_hooks(&FORCED, TierStart::FirstEntry);
        let src = "function f(x) { return x + 1; } function h(x) { return x * 2; }
                   function* g() { yield 1; yield 2; }
                   let s = 0; for (let i = 0; i < 3; i++) { s = h(f(s)); for (const v of g()) s += v; } s;";
        let cause = usize::from(CAUSE_PERMIT);
        let before = report();
        let got = guarded(move || run(exec, src));
        let after = report();
        assert_eq!(got, Ok(Some(35)));
        assert_eq!(after.compiled, before.compiled, "{before} -> {after}");
        let permit_refusals = after.refused[cause] - before.refused[cause];
        assert_eq!(
            after.refused_total() - before.refused_total(),
            permit_refusals,
            "a refusal with another cause than {cause} (permit): {before} -> {after}"
        );
        assert!(
            permit_refusals >= 3,
            "f, h and g: a refusal with cause {cause} (permit) each: {before} -> {after}"
        );
        eprintln!("child: done ({after})");
    }

    /// P4 (doc 13 L-P, H27:70): with no T1 in the process permit the T1 producer does not
    /// produce. The permit of this test process has the grant, so the check runs in a child
    /// test process ([`permit_child_forced_tier_with_no_permit`]). G-P: the child has 120 s,
    /// then this test kills it (the child it started) and fails.
    #[test]
    fn the_producer_does_not_run_without_the_permit() {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        fn drain<R: Read + Send + 'static>(mut r: R) -> std::thread::JoinHandle<String> {
            std::thread::spawn(move || {
                let mut b = Vec::new();
                let _ = r.read_to_end(&mut b);
                String::from_utf8_lossy(&b).into_owned()
            })
        }
        let exe = std::env::current_exe().expect("the test binary");
        let mut child = Command::new(exe)
            .args([
                "t1::tests::permit_child_forced_tier_with_no_permit",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(PERMIT_CHILD, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the child test process");
        let out = drain(child.stdout.take().expect("the child stdout"));
        let err = drain(child.stderr.take().expect("the child stderr"));
        let deadline = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if let Some(status) = child.try_wait().expect("the child status") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("time guard: the child test ran past 120 s");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let out = out.join().expect("the stdout reader");
        let err = err.join().expect("the stderr reader");
        assert!(status.success(), "{status}\n{out}\n{err}");
        assert!(out.contains("1 passed"), "{out}\n{err}");
        assert!(err.contains("child: done"), "{out}\n{err}");
    }

    // The tests of the code that ends (`crate::end`) and of the needs of a loop entry: children, for the
    // helpers above.
    mod code_end;
    mod loop_needs;

    #[test]
    fn shared_routines_and_split_code_execute_and_throw_cleanly() {
        let _l = lock();
        let src = "
            class Ctor {
                #k = 0;
                constructor(x) { this.x = x; }
                mul(y) { return this.x * y; }
                get doubled() { return this.x * 2; }
                set doubled(v) { this.x = v / 2; }
                getPriv() { return this.#k; }
                setPriv(v) { this.#k = v; }
            }
            function exercise(o, arr, k, fail) {
                let s = 0;
                for (let i = 0; i < 6; i++) {
                    s += o.x + o.mul(i) + o.doubled + (o.missing === undefined ? 1 : 0);
                    o.y = i + 0.5;
                    o.setPriv(i);
                    s += o.getPriv();
                    arr[i & 3] = i + 0.25;
                    s += arr[i & 3];
                    s += (o instanceof Ctor) ? 1 : 0;
                    s += ((i + 0.5) / 2) + ((i + 0.5) | 0);
                    s += (o === arr ? 0 : (o[k] ? 1 : 0));
                }
                o.doubled = 10;
                if (fail) throw 17;
                return (s + o.x) | 0;
            }
            function* gen(a) { let s = a; s += yield s; return s + 1; }
            let total = 0;
            const a = [1, 2, 3, 4];
            for (let i = 0; i < 5; i++) {
                const c = new Ctor(i + 1);
                c.extra = i;
                total = (total + exercise(c, a, 'extra', false)) | 0;
                try { exercise(c, a, 'extra', true); } catch (e) { total = (total + e) | 0; }
                const g = gen(i);
                total = (total + g.next().value + g.next(3).value) | 0;
            }
            total;
        ";
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            let want = {
                let src = src.to_string();
                guarded(move || run_under(dispatch, ExecOptions::jit(), &src))
            };
            assert!(matches!(want, Ok(Some(_))), "{dispatch:?}: T0={want:?}");
            let exec = exec_options_for(Preset::JIT, FORCE, dispatch).expect("T1");
            let got = {
                let src = src.to_string();
                guarded(move || run_under(dispatch, exec, &src))
            };
            assert_eq!(got, want, "{dispatch:?}: forced T1 matches T0");
            assert!(
                shared_stubs(control_for(dispatch)).is_some(),
                "{dispatch:?}: shared routines slab must be initialized"
            );
        }
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn shared_slab_and_contiguous_t1_unwind_on_windows() {
        use ep9_platform::unwind::{FrameRegisters, unwind_step};

        const ACCESS: &str = "var g = 1;
            function get(o, k) { g = g + o.a; try { o.b = o.c + o[k]; } catch (e) { return e; } return o.b * 1.5; }
            function calls(f, o) { let s = 0; for (let i = 0; i < 9; i++) s += f(i) + o.m(i) + new f(i).x; return s; }
            function* gen(a, b) { let c = a; for (;;) { c += yield c; yield* b; } }
            async function wait(a, b) { for (const x of a) b += await x; return b; }
            get({}, 'a'); calls(x => x, {}); gen(1, []); wait([], 1);";
        const CALLER: [usize; 5] = [
            0xca11_0001,
            0xca11_0002,
            0xca11_0003,
            0xca11_0004,
            0xca11_0005,
        ];
        const TOP: usize = 32;

        let range = CodeRange::process().expect("code range");
        let unit = ep9_frontend::compile_script(ACCESS, ep9_frontend::Strictness::Sloppy)
            .expect("compile");

        let mut words: Vec<usize> = (0..64).map(|i| 0xbad0_0000 + i).collect();
        let [rip, rbp, r13, r14, r15] = CALLER;
        words[TOP] = rip;
        words[TOP - 1] = rbp;
        words[TOP - 2] = r13;
        words[TOP - 3] = r14;
        words[TOP - 4] = r15;
        let at_below = |w: &[usize], below: usize| w.as_ptr() as usize + 8 * TOP - below;
        let caller = FrameRegisters {
            rip: CALLER[0],
            rsp: at_below(&words, 0) + 8,
            rbp: CALLER[1],
            r13: CALLER[2],
            r14: CALLER[3],
            r15: CALLER[4],
        };

        let (mut calls, mut pads, mut cold_jmps, mut stub_checks) = (0, 0, 0, 0);
        for control in [Control::Nested, Control::Threaded] {
            let stubs = shared_stubs(control).expect("shared stubs slab");
            let slab_base = stubs.mem.memory().exec_base();
            let slab_len = ep9_baseline::shared_routines(HOST, control, layout(), &site_texts())
                .expect("shared routines")
                .desc
                .text
                .len();
            let mut space = CodeSpace::new(range.alloc(512 << 10).expect("chunk")).expect("space");

            for (i, f) in unit.functions.iter().enumerate() {
                let req = CompileRequest {
                    bytecode: &f.bytecode,
                    handlers: &f.handlers,
                    constants: &f.constants,
                    register_count: f.register_count,
                    parameter_count: f.parameter_count,
                    flags: 0,
                    has_vector: true,
                    debug: false,
                    arch: HOST,
                    control,
                    data: DataReg::Vector,
                    count: false,
                    layout: layout(),
                    tests: TestControls::default(),
                };
                let t = translate_shared(&req).expect("translate_shared");
                let cut = t.share.generator_routines[1] as usize;
                let all = t.desc.text.len();
                // SAFETY: `t` was produced by `translate_shared` and will be placed contiguously.
                let spec = unsafe { unwind_spec(&t.unwind) }.expect("unwind spec");
                let reserved = space.reserve(all, spec).expect("reserve");
                let addr = reserved.addr();
                let code = finalize_jit(
                    &t.desc,
                    &Env {
                        at: addr as u64,
                        split: (u32::MAX, 0),
                        stubs: Some(&stubs.entries),
                        cells: &[],
                    },
                )
                .expect("finalize");
                let unwound = reserved
                    .write(&code.text)
                    .and_then(Closed::register_unwind)
                    .expect("write + register");
                assert_eq!(unwound.range(), addr..addr + all);

                let body = |w: &[usize], pc: usize| FrameRegisters {
                    rip: pc,
                    rsp: at_below(w, 40),
                    rbp: at_below(w, 8),
                    r13: 0xbad1,
                    r14: 0xbad2,
                    r15: 0xbad3,
                };

                // 1. Every table call unwinds cleanly to caller.
                for c in &t.calls {
                    for off in [c.ret as usize, c.ret as usize - 3] {
                        // SAFETY: `words` holds the exact native frame record at `rsp`/`rbp`.
                        let got = unsafe { unwind_step(body(&words, addr + off)) };
                        assert_eq!(got, caller, "{control:?} fn {i} call off={off}");
                    }
                    calls += 1;
                }

                // 2. Every pad P unwinds from entry state.
                for row in &t.unwind {
                    if let UnwindRow::Pad { at, .. } = *row {
                        let p = at as usize;
                        for d in [0usize, 4] {
                            let entry = FrameRegisters {
                                rip: addr + p + d,
                                rsp: at_below(&words, 0),
                                rbp: CALLER[1],
                                r13: CALLER[2],
                                r14: CALLER[3],
                                r15: CALLER[4],
                            };
                            // SAFETY: `words` holds caller's return address at `[rsp]`.
                            let got = unsafe { unwind_step(entry) };
                            assert_eq!(got, caller, "{control:?} fn {i} pad p={p} d={d}");
                        }
                        pads += 1;
                    }
                }

                // 3. Cold-to-hot `jmp rel32` (0xE9) instructions unwind with full frame intact
                //    (not misclassified as Win64 tail-call epilogues because hot+cold share one
                //    chained Win64 function). Exclude resume pads `P`, which run with entry state.
                let pad_ranges: Vec<std::ops::Range<usize>> = t
                    .unwind
                    .iter()
                    .filter_map(|r| match *r {
                        UnwindRow::Pad { at, end } => Some(at as usize..end as usize),
                        _ => None,
                    })
                    .collect();
                for rel in &t.desc.relocs {
                    let Some(insn) = (rel.at as usize).checked_sub(1) else {
                        continue;
                    };
                    if insn >= cut
                        && code.text.get(insn) == Some(&0xE9)
                        && !pad_ranges.iter().any(|r| r.contains(&insn))
                    {
                        let jmp_pc = addr + insn;
                        // SAFETY: `words` holds the exact native frame record at `rsp`/`rbp`.
                        let got = unsafe { unwind_step(body(&words, jmp_pc)) };
                        assert_eq!(got, caller, "{control:?} fn {i} cold jmp at {jmp_pc:#x}");
                        cold_jmps += 1;
                    }
                }

                // 4. Shared routine slab unwinds in 2 steps (Win64 leaf rule -> T1 return -> caller).
                let ret_in_fn = addr + cut;
                words[TOP - 6] = ret_in_fn;
                for &stub_pc in &stubs.entries {
                    let in_slab = FrameRegisters {
                        rip: stub_pc as usize,
                        rsp: at_below(&words, 48),
                        ..body(&words, stub_pc as usize)
                    };
                    // SAFETY: `[rsp]` holds `ret_in_fn` and `rbp` holds the enclosing frame record.
                    let step1 = unsafe { unwind_step(in_slab) };
                    assert_eq!(step1.rip, ret_in_fn, "{control:?} fn {i} slab step1");
                    assert_eq!(step1.rsp, at_below(&words, 40));
                    // SAFETY: `step1` is inside the registered T1 function with valid frame record.
                    let step2 = unsafe { unwind_step(step1) };
                    assert_eq!(step2, caller, "{control:?} fn {i} slab step2");
                    stub_checks += 1;
                }
                let last_slab = FrameRegisters {
                    rip: slab_base + slab_len - 1,
                    rsp: at_below(&words, 48),
                    ..body(&words, slab_base + slab_len - 1)
                };
                // SAFETY: same as above.
                let step1 = unsafe { unwind_step(last_slab) };
                assert_eq!(step1.rip, ret_in_fn);
                // SAFETY: same as above.
                assert_eq!(unsafe { unwind_step(step1) }, caller);
            }
        }
        assert!(
            calls > 30 && pads == 0 && cold_jmps > 10 && stub_checks > 200,
            "calls={calls} pads={pads} cold_jmps={cold_jmps} stub_checks={stub_checks}"
        );
    }
}
