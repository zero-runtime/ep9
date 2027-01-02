//! T1 stage S4a (the S4 design §3 and §18 PR 1): the tier hooks (`tier.rs`), their seat in
//! `ExecOptions`, the 4 cold sample points, the tier slot of the isolate, and the VM_LAYOUT 2
//! words (`tier::CxWords`, `layout::CX_*`, `FI_VECTOR`, `FI_CONSTS`, `HEAP_*`).
//!
//! | design test | here |
//! |---|---|
//! | the R14 grep row | [`r14_the_jit_gate_lines_are_the_3_of_exec_rs`] |
//! | layout pins (the `layout5` form) | [`vm_layout_2_appends_and_moves_nothing`], [`the_cx_words_hold_the_heap_and_the_runtime_table`] |
//! | a counting hook table sees each sample with its reason, frame and offset | [`a_counting_table_sees_each_sample`], [`first_entry_samples_each_entry_from_rust`] |
//! | no hook = the same FactSnapshot | [`a_counting_table_changes_no_fact`] |
//! | the state slot drops 1 time with the isolate | [`the_state_slot_drops_once_with_the_isolate`] |
//! | `FirstEntry` gives `Cx` threshold 0 | [`first_entry_gives_threshold_0`] |
//! | the setter | [`the_setter_compares_the_table_address_and_the_start`], [`a_jitless_isolate_takes_no_tier_hooks`] |
//! | the rules (vector, refusal, install) | [`a_function_with_no_vector_is_not_offered`], [`a_refusal_resets_the_hotness`], [`install_marks_the_word_and_a_refusal_changes_nothing`] |
//! | T1 PR 3: the D6 profiler seat (`TierCx::register`, `Registered::commit`) | [`register_adds_the_entry_and_leaves_the_slot`], [`a_dropped_registration_takes_the_entry_back`], [`a_pending_function_is_not_registered_twice`], [`a_refusal_while_pending_does_not_allow_a_second_registration`], [`a_commit_clears_the_pending_mark`], [`register_refuses_as_install_does`] |
//!
//! The hook tests need the jit preset (a jitless isolate takes no table), so they run only
//! in a build with the `jit` feature; the others run in every build. The hooks write to
//! thread locals: each test runs its isolates on its own thread (`on_big_stack`).

use core::cell::{Cell, RefCell};
use core::mem::{offset_of, size_of};
use std::path::Path;

use ep9_bytecode::{FunctionId, Opcode, VerifiedUnit, decode_at};

use super::ic::int;
use super::{Asm, config, meta, on_big_stack, unit};
use crate::abi::export_facts;
use crate::dispatch::{CodeEntry, CodeRegistry, DispatchKind};
use crate::frame::{UNDEFINED, native_ptr, slot};
use crate::interp::Cx;
use crate::layout;
use crate::runtime::Runtime;
use crate::tier::{
    CodeUse, FunctionRef, HOTNESS_MAX, HotReason, InstallError, InstallRefused, MISSED, RECORDS,
    Registered, TierCx, TierHooks, TierStart, TierState, TierWord,
};
use crate::unit::FunctionInfo;
use crate::versions;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, IsolateError, Preset, Value};

// ---- the hook tables -----------------------------------------------------------------------

/// What a hook does besides the count (the test sets it before a run).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Count only.
    Count,
    /// Refuse each function at its first `LoopPoll`, with cause 5.
    Refuse,
    /// At the first `LoopPoll`: a refused install (kind Opt), then an install of [`FAKE`].
    Install,
    /// At the first `LoopPoll`: the steps of one [`Seat`] test ([`seat_steps`]).
    Seat(Seat),
}

/// The steps of one test of the D6 profiler seat (T1 PR 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seat {
    /// `register`, then `commit`, then `uninstall_code`.
    Commit,
    /// 2 times: `register`, then a drop.
    Drop,
    /// `register`, then `register` with another range, then both drop.
    Twice,
    /// `register`, `refuse`, then `register` with another range (Codex r1 F2): a `refuse`
    /// while a registration is pending.
    RefuseBetween,
    /// `register`, `commit`, `uninstall_code`, `refuse`, then `register` again: the commit
    /// clears the pending mark.
    AfterCommit,
    /// The refusals: a function with no vector, kind Opt, an empty range.
    Refusals,
    /// The ways in which code ends: a round, no room, the debugger.
    Ends,
}

/// The registry entry at the start of [`FAKE`], the registry length, and the slot and word
/// of one function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Probe {
    entry: Option<CodeEntry>,
    len: usize,
    slot: Option<DispatchKind>,
    slot_entry: usize,
    word: TierWord,
}

/// One step of [`seat_steps`]: its name, its result (None for a drop or an uninstall), and
/// the probes of `f` and `h` after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SeatStep {
    step: &'static str,
    result: Option<Result<CodeEntry, InstallRefused>>,
    f: Probe,
    h: Probe,
}

/// One `on_hot` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    reason: HotReason,
    function: u32,
    /// The id of the function of the frame at `TierCx::frame` (None: no frame).
    frame_fn: Option<u32>,
    frame: usize,
    offset: u32,
    /// The opcode at `offset` in the bytecode of the frame's function.
    opcode: Option<Opcode>,
    word: TierWord,
    has_vector: bool,
    /// The state slot was full before this call.
    slot_full: bool,
}

/// What [`Mode::Install`] got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Installed {
    refused: Result<(), InstallRefused>,
    word_after_refusal: TierWord,
    word_before: TierWord,
    entry_function: usize,
    function: usize,
    entry_start: usize,
    word_after: TierWord,
}

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode::Count) };
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
    static INSTALLED: Cell<Option<Installed>> = const { Cell::new(None) };
    /// [`Tally`] drops and the count of the last one dropped.
    static DROPS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    /// The runtime and the FunctionInfo of `f` and `h` of the run ([`seat_run`] sets them).
    static SEAT_PTRS: Cell<(*const Runtime, *const FunctionInfo, *const FunctionInfo)> =
        const { Cell::new((core::ptr::null(), core::ptr::null(), core::ptr::null())) };
    /// The seat steps ran (they run 1 time per run).
    static SEAT_DONE: Cell<bool> = const { Cell::new(false) };
    static SEAT_LOG: RefCell<Vec<SeatStep>> = const { RefCell::new(Vec::new()) };
}

/// The tier manager's state in the slot: the `on_hot` calls it saw.
struct Tally(u32);

impl Drop for Tally {
    fn drop(&mut self) {
        DROPS.with(|d| d.set((d.get().0 + 1, self.0)));
    }
}

/// A range no registry entry holds: the bytes of this static (never run).
static FAKE: [u8; 16] = [0; 16];

fn fake() -> core::ops::Range<usize> {
    let a = FAKE.as_ptr().addr();
    a..a + FAKE.len()
}

/// A second range no registry entry holds (never run).
static FAKE2: [u8; 16] = [0; 16];

fn fake2() -> core::ops::Range<usize> {
    let a = FAKE2.as_ptr().addr();
    a..a + FAKE2.len()
}

fn probe(rt: &Runtime, fi: &FunctionInfo) -> Probe {
    // Each writer of the word writes the mark too (`seat_run` has the mode `window`).
    let word = FunctionRef::of(fi).tier();
    let question = word.hotness() > 0 && (word.hotness() + 1).is_power_of_two();
    let want = match word.state() {
        TierState::Installed => true,
        TierState::Refused => false,
        TierState::Idle | TierState::Waiting => question,
    };
    assert_eq!(fi.records.get() & RECORDS != 0, want, "{word:?}");
    let reg = rt.registry.borrow();
    Probe {
        entry: reg.lookup(fake().start),
        len: reg.len(),
        slot: fi.slot.kind(),
        slot_entry: fi.slot.entry(),
        word,
    }
}

/// The result of a `register` step, as the log keeps it.
fn kept(r: &Result<Registered<'_>, InstallRefused>) -> Option<Result<CodeEntry, InstallRefused>> {
    Some(r.as_ref().map(Registered::entry).map_err(|e| *e))
}

/// The steps of `seat` in the hook of `f`'s first `LoopPoll`. No step leaves code in a slot
/// when the hook returns, so the fake ranges are never entered.
fn seat_steps(cx: &mut TierCx<'_>, f: FunctionRef<'_>, seat: Seat) {
    let (rt, fi, h) = SEAT_PTRS.with(Cell::get);
    // SAFETY: `seat_run` set the pointers from the isolate that runs this hook, so they live.
    let (rt, fi, h) = unsafe { (&*rt, &*fi, &*h) };
    assert_eq!(f.id(), core::ptr::from_ref(fi).addr(), "the hook of f");
    if seat == Seat::Refusals {
        // A word with no mark for the records, so that a mark which stays after a refusal shows ([`probe`]).
        crate::tier::set_word(rt, fi, 2);
    }
    let log = |step, result| {
        let s = SeatStep {
            step,
            result,
            f: probe(rt, fi),
            h: probe(rt, h),
        };
        SEAT_LOG.with(|l| l.borrow_mut().push(s));
    };
    log("before", None);
    let base = DispatchKind::Baseline;
    match seat {
        Seat::Commit => {
            // SAFETY: the fake code is never entered: the hook puts f back on T0 before it
            // returns, and the running frame of f stays on T0.
            let r = unsafe { cx.register(f, base, fake()) };
            log("register", kept(&r));
            let e = r.expect("registered").commit();
            log("commit", Some(Ok(e)));
            let back = crate::native::uninstall_code(rt, fi);
            log("uninstall", Some(back.map_err(InstallRefused::Install)));
        }
        Seat::Drop => {
            for step in ["register", "register again"] {
                // SAFETY: no commit: the slot never names the fake code.
                let r = unsafe { cx.register(f, base, fake()) };
                log(step, kept(&r));
                drop(r);
                log("drop", None);
            }
        }
        Seat::Twice => {
            // SAFETY: no commit: the slot never names the fake code.
            let r1 = unsafe { cx.register(f, base, fake()) };
            log("register", kept(&r1));
            // SAFETY: as above.
            let r2 = unsafe { cx.register(f, base, fake2()) };
            log("register again", kept(&r2));
            drop(r2);
            drop(r1);
            log("drop", None);
        }
        Seat::RefuseBetween => {
            // SAFETY: the fake code is never entered: if both steps pass, the arm puts f back
            // on T0 before the hook returns, and the running frame of f stays on T0.
            let r1 = unsafe { cx.register(f, base, fake()) };
            log("register", kept(&r1));
            cx.refuse(f, 7);
            log("refuse", None);
            // SAFETY: as above.
            let r2 = unsafe { cx.register(f, base, fake2()) };
            log("register again", kept(&r2));
            match (r1, r2) {
                (Ok(r1), Ok(r2)) => {
                    // 2 live tokens of f: the slot names the second code, and the
                    // uninstall removes only the entry that the slot names.
                    r1.commit();
                    r2.commit();
                    log("commit both", None);
                    let back = crate::native::uninstall_code(rt, fi);
                    log("uninstall", Some(back.map_err(InstallRefused::Install)));
                    // Take out the entry that no slot names, so that the run ends clean.
                    let orphan = rt.registry.borrow_mut().unregister(fake().start);
                    let step = if orphan.is_some() {
                        "orphan"
                    } else {
                        "no orphan"
                    };
                    log(step, None);
                }
                (r1, r2) => {
                    drop(r2);
                    drop(r1);
                    log("drop", None);
                }
            }
        }
        Seat::AfterCommit => {
            // SAFETY: the fake code is never entered: the arm puts f back on T0 before the
            // hook returns, and the running frame of f stays on T0.
            let r = unsafe { cx.register(f, base, fake()) };
            log("register", kept(&r));
            if let Ok(r) = r {
                r.commit();
                let back = crate::native::uninstall_code(rt, fi);
                log(
                    "commit, uninstall",
                    Some(back.map_err(InstallRefused::Install)),
                );
            }
            cx.refuse(f, 7);
            log("refuse", None);
            // SAFETY: no commit: the slot never names the fake code.
            let r = unsafe { cx.register(f, base, fake()) };
            log("register again", kept(&r));
            drop(r);
            log("drop", None);
        }
        Seat::Refusals => {
            let mut step = |name, f: FunctionRef<'_>, kind, code| {
                // SAFETY: each step is refused, so nothing names the fake code.
                let r = unsafe { cx.register(f, kind, code) };
                log(name, kept(&r));
            };
            step("no vector", FunctionRef::of(h), base, fake());
            step("kind", f, DispatchKind::Opt, fake());
            step("empty", f, base, fake().start..fake().start);
        }
        Seat::Ends => {
            let commit = |cx: &mut TierCx<'_>| {
                // SAFETY: the fake code is never entered: each commit of this arm has its end before the hook
                // returns, and the running frame of f stays on T0.
                let r = unsafe { cx.register(f, base, fake()) };
                let e = r.expect("registered").commit();
                log("commit", Some(Ok(e)));
                e
            };
            let e = commit(cx);
            cx.look(&[fake()]);
            log("look", None);
            assert!(cx.round(|r| r.end(&CodeUse::not_held(e))), "it ends");
            log("end", None);
            // With 1 sample a function has the mark, and with none it has not.
            crate::tier::set_word(rt, fi, fi.tier.get() + 1);
            log("sample", None);
            cx.later(f, false);
            log("no room", None);
            commit(cx);
            let back = crate::native::uninstall_code(rt, fi);
            back.expect("f is on T0 again");
            crate::tier::forget(rt, fi);
            log("debugger", None);
        }
    }
}

/// The function of the frame `fp` (a live frame of the sample).
fn frame_info<'a>(fp: usize) -> Option<&'a FunctionInfo> {
    (fp != 0).then(|| {
        // SAFETY: `TierCx::frame` is the live top frame while the hook runs; header slot
        // FUNCTION_INFO holds its FunctionInfo, which lives as long as the isolate.
        unsafe { &*native_ptr::<FunctionInfo>(*(fp as *const u64).offset(slot::FUNCTION_INFO)) }
    })
}

fn count_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason) {
    let st = cx.state();
    let slot_full = st.is_some();
    let tally = st.get_or_insert_with(|| Box::new(Tally(0)));
    tally.downcast_mut::<Tally>().expect("the test's state").0 += 1;
    let ffi = frame_info(cx.frame());
    let opcode = ffi.and_then(|fi| {
        // SAFETY: a bytecode function's code is `code_len` bytes its unit owns.
        let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
        decode_at(code, cx.offset()).ok().map(|i| i.opcode)
    });
    SEEN.with(|s| {
        s.borrow_mut().push(Seen {
            reason,
            function: f.function_id(),
            frame_fn: ffi.map(|fi| fi.function_id),
            frame: cx.frame(),
            offset: cx.offset(),
            opcode,
            word: f.tier(),
            has_vector: f.has_vector(),
            slot_full,
        });
    });
    match MODE.with(Cell::get) {
        Mode::Count => {}
        Mode::Refuse if reason == HotReason::LoopPoll => cx.refuse(f, 5),
        Mode::Install if reason == HotReason::LoopPoll && INSTALLED.with(Cell::get).is_none() => {
            let word_before = f.tier();
            // SAFETY: refused before the word, the registry or the slot changes (kind Opt).
            let refused = unsafe { cx.install(f, DispatchKind::Opt, fake()) }.map(|_| ());
            let word_after_refusal = f.tier();
            // SAFETY: the test never enters the code: it uninstalls it before the next call
            // of the function (the running frame stays on T0).
            let e = unsafe { cx.install(f, DispatchKind::Baseline, fake()) }.expect("installed");
            INSTALLED.with(|i| {
                i.set(Some(Installed {
                    refused,
                    word_after_refusal,
                    word_before,
                    entry_function: e.function,
                    function: f.id(),
                    entry_start: e.start,
                    word_after: f.tier(),
                }));
            });
        }
        Mode::Seat(seat) if reason == HotReason::LoopPoll && !SEAT_DONE.with(Cell::get) => {
            SEAT_DONE.with(|d| d.set(true));
            seat_steps(cx, f, seat);
        }
        Mode::Refuse | Mode::Install | Mode::Seat(_) => {}
    }
}

fn no_osr(_: &mut TierCx<'_>, _: FunctionRef<'_>, _: u32) -> usize {
    0
}

fn no_invalidate(_: &mut TierCx<'_>, _: crate::dispatch::CodeEntry) {}

static COUNT: TierHooks = TierHooks {
    on_hot: count_hot,
    on_osr: no_osr,
    on_invalidate: no_invalidate,
};

/// A second table with other hooks (another address).
static OTHER: TierHooks = TierHooks {
    on_hot: |_, _, _| {},
    on_osr: no_osr,
    on_invalidate: no_invalidate,
};

/// Clears the thread's record and sets the mode.
fn reset(mode: Mode) {
    MODE.with(|m| m.set(mode));
    SEEN.with(|s| s.borrow_mut().clear());
    INSTALLED.with(|i| i.set(None));
    DROPS.with(|d| d.set((0, 0)));
    SEAT_PTRS.with(|p| p.set((core::ptr::null(), core::ptr::null(), core::ptr::null())));
    SEAT_DONE.with(|d| d.set(false));
    SEAT_LOG.with(|l| l.borrow_mut().clear());
}

fn seen() -> Vec<Seen> {
    SEEN.with(|s| s.borrow().clone())
}

// ---- the program -----------------------------------------------------------------------------

/// The script (function 0) defines `f` (1): `let i = 0; while (i < 3) i++; return i;`, `g`
/// (2): `return h();` and `h` (3): `return 7;`.
fn program() -> VerifiedUnit {
    let mut f = Asm::new(meta("f", 0, 0, 0, 0));
    let i = f.b.new_register();
    f.b.lda_zero().star(i);
    let head = f.b.bound_label();
    let exit = f.b.new_label();
    f.b.lda_smi(3).test_less_than(i, f.cmp).jump_if_false(exit);
    f.b.ldar(i).inc(f.bin).star(i).jump_loop(head, 0, f.loop_);
    f.b.bind(exit);
    f.b.ldar(i).return_();
    let mut g = Asm::new(meta("g", 0, 0, 0, 0));
    g.lda_global("h");
    let r = g.f;
    g.b.star(r).call_undefined_receiver0(r, g.call).return_();
    let mut h = Asm::new(meta("h", 0, 0, 0, 0));
    h.b.lda_smi(7).return_();
    let mut sc = Asm::script(0);
    for (k, name) in ["f", "g", "h"].into_iter().enumerate() {
        let c = sc.b.function_constant(FunctionId(k as u32 + 1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global(name);
    }
    sc.b.lda_undefined().return_();
    unit("", vec![sc.finish(), f.finish(), g.finish(), h.finish()])
}

/// A new isolate with `exec` that ran [`program`].
fn loaded(c: IsolateConfig, exec: ExecOptions) -> Isolate {
    let mut iso = Isolate::new_with(c, exec).expect("an isolate");
    iso.run_raw(program(), "tier.js").expect("the script runs");
    iso
}

/// Calls the global `name` with the budget set to `budget` first (None: as it is). With 1 the
/// entry from Rust takes the last unit (its own poll comes before the unit), so the first
/// unit taker in the function polls: its first `JumpLoop` or its first call.
fn call(iso: &mut Isolate, name: &str, budget: Option<i64>) -> Value {
    if let Some(b) = budget {
        iso.cx.budget = b;
    }
    let f = iso.global_raw(name).expect("a global");
    iso.call_raw(f, Value::UNDEFINED, &[]).expect("no throw")
}

/// The FunctionInfo of function `id` of the last unit.
pub(super) fn info(iso: &Isolate, id: usize) -> &FunctionInfo {
    let units = iso.rt.units.borrow();
    let fi: *const FunctionInfo = &units.last().expect("a unit").infos[id];
    drop(units);
    // SAFETY: `Runtime::units` only grows and each unit's infos live as long as the isolate.
    unsafe { &*fi }
}

fn word(iso: &Isolate, id: usize) -> TierWord {
    // The word is private to `tier.rs`; a FunctionRef reads it.
    FunctionRef::of(info(iso, id)).tier()
}

/// The runs that need the jit preset (a jitless isolate takes no table).
pub(super) fn jit_runs() -> bool {
    Preset::JIT.available()
}

/// Dispatch x GC stress.
fn each_config() -> impl Iterator<Item = (IsolateConfig, String)> {
    Dispatch::ALL.iter().flat_map(|&d| {
        [false, true]
            .into_iter()
            .map(move |s| (config(d, s), format!("{} stress={s}", d.name())))
    })
}

// ---- R14 and the layout ------------------------------------------------------------------

/// H38 R14: T1 code is in every build. The `jit` gate lines of `ep9_vm` (outside its tests)
/// are the 3 of `exec.rs` (the preset check, the default preset, the build info); `tier.rs`
/// has no cfg at all.
#[test]
fn r14_the_jit_gate_lines_are_the_3_of_exec_rs() {
    fn walk(dir: &Path, out: &mut Vec<(String, usize)>) {
        for e in std::fs::read_dir(dir).expect("src") {
            let p = e.expect("an entry").path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "tests") {
                    walk(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).expect("a source file");
                for (n, l) in text.lines().enumerate() {
                    if l.contains("feature = \"jit\"") {
                        out.push((p.display().to_string(), n + 1));
                    }
                }
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut rows = Vec::new();
    walk(&src, &mut rows);
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.iter().all(|(p, _)| p.ends_with("exec.rs")), "{rows:?}");
    let tier = std::fs::read_to_string(src.join("tier.rs")).expect("tier.rs");
    assert!(!tier.contains("cfg"), "tier.rs has a cfg");
}

/// The layout5 form: VM_LAYOUT 2 appends its words after every VM_LAYOUT 1 offset. The `Cx`
/// words start at the old end of `Cx` (2144), the vector word stays at 168 and the tier word
/// is the new last FunctionInfo field.
#[test]
fn vm_layout_2_appends_and_moves_nothing() {
    const MOVED: &str = "a VM_LAYOUT 2 offset moved: bump VM_LAYOUT_VERSION";
    assert_eq!(versions::VM_LAYOUT_VERSION, 2, "{MOVED}");
    let cx = [
        layout::CX_OUT_ACC,
        layout::CX_HEAP,
        layout::CX_TIER_OPS,
        layout::CX_RT_INLINE,
        layout::RT_INLINE_CAP,
    ];
    assert_eq!(cx, [2144, 2152, 2160, 2192, 128], "{MOVED}");
    assert_eq!(layout::CX_UNIT_DATA + 8, layout::CX_OUT_ACC, "{MOVED}");
    assert_eq!(
        size_of::<Cx>(),
        layout::CX_RT_INLINE + 8 * layout::RT_INLINE_CAP
    );
    let fi = [layout::FI_VECTOR, layout::FI_CONSTS];
    assert_eq!(fi, [168, 48], "{MOVED}");
    assert_eq!(offset_of!(FunctionInfo, tier), 176, "{MOVED}");
    // The leaf form of a host function (lane host-calls): its key in the padding after
    // `slack_capacity`, its body after the tier word.
    assert_eq!(offset_of!(FunctionInfo, leaf), 184, "{MOVED}");
    // The push word of T1 code, in the first line with the entry of the slot (no layout export).
    assert_eq!(offset_of!(FunctionInfo, push), 40, "{MOVED}");
    assert_eq!(size_of::<FunctionInfo>(), 200);
    let heap = [
        layout::HEAP_BARRIER_THRESHOLD,
        layout::HEAP_TLAB_CURSOR,
        layout::HEAP_TLAB_LIMIT,
    ];
    assert_eq!(heap, [0, 8, 16], "{MOVED}");
    // The inline table holds the whole process table.
    assert!(size_of::<crate::layout::RuntimeTable>() <= 8 * layout::RT_INLINE_CAP);
}

/// `Cx` words of a new isolate: the heap's address, the process RuntimeTable word by word, the words of
/// the sites, 0 for no far jumps and the 2 stub cache tables at its end, UNDEFINED in `out_acc`, 0 counters.
#[test]
fn the_cx_words_hold_the_heap_and_the_runtime_table() {
    let iso = Isolate::new_with(IsolateConfig::default(), ExecOptions::jitless()).unwrap();
    let w = &iso.cx.tier;
    assert_eq!(w.heap, core::ptr::from_ref(&iso.rt.heap).cast());
    assert_eq!((w.out_acc, w.tier_ops), (UNDEFINED, [0; 4]));
    let n = size_of::<crate::layout::RuntimeTable>() / 8;
    let table: *const crate::layout::RuntimeTable = &crate::native::RUNTIME_TABLE;
    // SAFETY: the table is `repr(C)` function pointers, one word each.
    let words = unsafe { core::slice::from_raw_parts(table.cast::<usize>(), n) };
    assert_eq!(&w.rt_inline[..n], words);
    let (free, last) = w.rt_inline[n..].split_at(layout::RT_INLINE_CAP - 8 - n);
    let mut want = vec![0; free.len()];
    for (i, word) in crate::t1_call::text_words(&iso.cx) {
        want[i - n] = word;
    }
    assert_eq!(free, want);
    let (roots, last) = last.split_at(3);
    let [root_table, message] = iso.rt.root_addresses();
    assert_eq!(roots, [message, root_table, 0]);
    assert_eq!(last[..2], crate::t1_call::site_words());
    assert_eq!(last[2], 0);
    assert_eq!(last[3..], iso.rt.stub_cache.tables());
    // Through the exports, as T1 code reads them.
    let base = core::ptr::from_ref::<Cx>(&iso.cx).cast::<u8>();
    // SAFETY: the offsets are fields of the live `Cx`.
    unsafe {
        assert_eq!(*base.add(layout::CX_HEAP).cast::<*const u8>(), w.heap);
        let rt1 = *base.add(layout::CX_RT_INLINE + 8).cast::<usize>();
        assert_eq!(rt1, words[1]);
    }
}

/// With [`crate::tier::FarJumps`] each table word is the stub of its entry, but the leave of a
/// site is the text there, and the exit is in the word that is 0 without them. A second realm gives the
/// sites their other stub, and the stack limit 0. The other words stay, and so does the dispatch table but for
/// the stub 0xFB, and for 0xFD on aarch64.
#[test]
fn the_cx_words_hold_the_far_jumps() {
    use crate::tier::FarJumps;
    // SAFETY: no machine code runs in this isolate, so nothing jumps there.
    let jumps = unsafe { FarJumps::new(0x1000) };
    let exec = ExecOptions::jitless().far_jumps(Some(Box::leak(Box::new(jumps))));
    let mut iso = Isolate::new_with(IsolateConfig::default(), exec).unwrap();
    let at = |word: usize| (word - layout::CX_RT_INLINE) / 8;
    let mut want = [0; layout::RT_INLINE_CAP];
    for (i, word) in want.iter_mut().enumerate().take(FarJumps::ENTRIES) {
        *word = 0x1000 + FarJumps::STUB_LEN * (1 + i);
    }
    want[layout::RT_STEPS / 8] =
        core::ptr::from_ref(crate::native::RUNTIME_TABLE.tail.steps).addr();
    want[at(layout::CX_FAR_EXIT)] = 0x1000;
    want[at(layout::CX_LEAVE_SITE)] = 0x1000 + FarJumps::LEAVE;
    want[at(layout::CX_SITE_REALMS)] = crate::t1_call::site_words()[0];
    [
        want[at(layout::CX_ROOTS)],
        want[at(layout::CX_PENDING_MESSAGE)],
    ] = iso.rt.root_addresses();
    want[at(layout::CX_STUB_LOADS)..].copy_from_slice(&iso.rt.stub_cache.tables());
    let base = IsolateConfig::default()
        .dispatch
        .table(crate::exec::feedback_mode(&iso.rt));
    let other: Vec<usize> = (0..256)
        .filter(|&op| iso.cx.table[op] as usize != base[op] as usize)
        .collect();
    if cfg!(target_arch = "aarch64") {
        assert_eq!(other, [0xfb, 0xfd]);
        want[crate::tier::ENTER_WORD] = base[0xfd] as usize;
    } else {
        assert_eq!(other, [0xfb]);
    }
    for (i, word) in crate::t1_call::text_words(&iso.cx) {
        want[i] = word;
    }
    assert_eq!(iso.cx.tier.rt_inline, want);
    iso.with_cx(|cx| cx.create_realm().map(drop)).unwrap();
    want[layout::RT_CALL_SITE / 8] = 0x1000 + FarJumps::REALMS;
    want[crate::t1_call::LIMIT_WORD] = 0;
    assert_eq!(iso.cx.tier.rt_inline, want);
}

// ---- the setter ------------------------------------------------------------------------------

/// The seat recipe of `FuzzHooks`: equal by the table's address and the start; every preset
/// starts with no table; the setter keeps the preset, the feedback mode and the policy.
#[test]
fn the_setter_compares_the_table_address_and_the_start() {
    use TierStart::{FirstEntry, Sampled};
    for base in [
        ExecOptions::jit(),
        ExecOptions::jitless(),
        ExecOptions::default(),
    ] {
        assert_eq!(base.tier_table().map(core::ptr::from_ref), None);
        assert_eq!(base.tier_start(), Sampled);
        let a = base.tier_hooks(&COUNT, Sampled);
        assert_eq!(a, base.tier_hooks(&COUNT, Sampled));
        assert_ne!(a, base.tier_hooks(&OTHER, Sampled));
        assert_ne!(a, base.tier_hooks(&COUNT, FirstEntry));
        assert_ne!(a, base);
        assert!(core::ptr::eq(a.tier_table().unwrap(), &COUNT));
        assert_eq!(base.tier_hooks(&COUNT, FirstEntry).tier_start(), FirstEntry);
        assert_eq!(
            (a.preset(), a.feedback_mode(), a.policy()),
            (base.preset(), base.feedback_mode(), base.policy())
        );
        // The last setter wins; the feedback setter keeps the seat.
        assert_eq!(
            a.tier_hooks(&OTHER, FirstEntry),
            base.tier_hooks(&OTHER, FirstEntry)
        );
        assert_eq!(
            a.feedback(Feedback::ICS_ONLY)
                .tier_table()
                .map(core::ptr::from_ref),
            Some(core::ptr::from_ref(&COUNT))
        );
        // The threshold: 0 only with a table and FirstEntry.
        assert_eq!(base.feedback_threshold(8), 8);
        assert_eq!(a.feedback_threshold(8), 8);
        assert_eq!(base.tier_hooks(&COUNT, FirstEntry).feedback_threshold(8), 0);
    }
    assert_eq!(TierStart::default(), Sampled);
}

/// A jitless isolate takes no tier hooks: `IsolateError::Config`, never a silent drop (M-R6).
/// Without the `jit` feature the jit preset is refused first, with or without hooks.
#[test]
fn a_jitless_isolate_takes_no_tier_hooks() {
    for start in [TierStart::Sampled, TierStart::FirstEntry] {
        let r = Isolate::new_with(
            IsolateConfig::default(),
            ExecOptions::jitless().tier_hooks(&COUNT, start),
        );
        match r {
            Err(IsolateError::Config(m)) => assert!(m.contains("jit preset"), "{m}"),
            Err(e) => panic!("another error: {e}"),
            Ok(_) => panic!("a jitless isolate took tier hooks"),
        }
        let r = Isolate::new_with(
            IsolateConfig::default(),
            ExecOptions::jit().tier_hooks(&COUNT, start),
        );
        assert_eq!(r.is_ok(), jit_runs(), "{start:?}");
    }
}

/// The feedback mode `window` goes by the samples of a function, so it needs the sampled start.
#[test]
fn the_window_needs_a_sampled_tier() {
    let of = |exec: ExecOptions| match Isolate::new_with(
        IsolateConfig::default(),
        exec.feedback(Feedback::WINDOW),
    ) {
        Ok(_) => None,
        Err(IsolateError::Config(m)) => Some(m.contains("sampled start")),
        Err(e) => panic!("another error: {e}"),
    };
    assert_eq!(of(ExecOptions::jitless()), Some(true));
    if jit_runs() {
        let jit = ExecOptions::jit();
        assert_eq!(of(jit), Some(true));
        assert_eq!(
            of(jit.tier_hooks(&COUNT, TierStart::FirstEntry)),
            Some(true)
        );
        assert_eq!(of(jit.tier_hooks(&COUNT, TierStart::Sampled)), None);
    }
}

/// `TierStart::FirstEntry` gives the isolate's `Cx` threshold 0, whatever the config says;
/// `Sampled` keeps the config's.
#[test]
fn first_entry_gives_threshold_0() {
    if !jit_runs() {
        return;
    }
    let c = IsolateConfig::default();
    assert_ne!(c.feedback_threshold, 0);
    let first = ExecOptions::jit().tier_hooks(&COUNT, TierStart::FirstEntry);
    let iso = Isolate::new_with(c.clone(), first).unwrap();
    assert_eq!(iso.cx.feedback_threshold, 0);
    assert_eq!(iso.rt.exec.get(), first);
    let sampled = ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled);
    let iso = Isolate::new_with(c.clone(), sampled).unwrap();
    assert_eq!(iso.cx.feedback_threshold, c.feedback_threshold);
    let none = Isolate::new_with(c.clone(), ExecOptions::jit()).unwrap();
    assert_eq!(none.cx.feedback_threshold, c.feedback_threshold);
}

// ---- the samples -----------------------------------------------------------------------------

/// The script runs, then `f` (its `JumpLoop` polls) and `g` (its call of `h` polls), each
/// with budget 1 ([`call`]) and as a first call (no vector before). Returns the isolate.
fn sampled_run(c: IsolateConfig, exec: ExecOptions) -> Isolate {
    let mut iso = loaded(c, exec);
    assert_eq!(call(&mut iso, "f", Some(1)).to_bits(), int(3));
    assert_eq!(call(&mut iso, "g", Some(1)).to_bits(), int(7));
    iso
}

/// `Sampled`: the 3 sample points of a T0 run, each with its reason, the function, the frame
/// that polled (the frame's own function) and the offset of its instruction. The hotness
/// counts the polls; a vector made at a poll is seen before the poll's sample.
#[test]
fn a_counting_table_sees_each_sample() {
    if !jit_runs() {
        return;
    }
    for (c, label) in each_config() {
        let got = on_big_stack(move || {
            reset(Mode::Count);
            let iso = sampled_run(c, ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled));
            let s = seen();
            let words = [word(&iso, 1), word(&iso, 2), word(&iso, 3)];
            drop(iso);
            (s, words)
        });
        let (s, words) = got;
        let key: Vec<_> = s
            .iter()
            .map(|e| (e.reason, e.function, e.frame_fn, e.opcode))
            .collect();
        use HotReason::*;
        use Opcode::{CallUndefinedReceiver0 as Call0, JumpLoop};
        let first = s.first().and_then(|e| e.opcode);
        assert_eq!(
            key,
            [
                (VectorMade, 0, Some(0), first),
                (VectorMade, 1, Some(1), Some(JumpLoop)),
                (LoopPoll, 1, Some(1), Some(JumpLoop)),
                (VectorMade, 2, Some(2), Some(Call0)),
                (DispatchCall, 2, Some(2), Some(Call0)),
            ],
            "{label}"
        );
        assert_eq!(s[0].offset, 0, "{label}: the script's entry");
        // One poll: the vector and the poll's sample name the same frame and offset.
        for (a, b) in [(1, 2), (3, 4)] {
            assert_eq!(
                (s[a].frame, s[a].offset),
                (s[b].frame, s[b].offset),
                "{label}"
            );
        }
        assert!(
            s.iter().all(|e| e.frame != 0 && e.has_vector),
            "{label}: {s:?}"
        );
        // The hotness counts the polls (the word the hook sees is after the bump).
        let hot: Vec<_> = s.iter().map(|e| e.word.hotness()).collect();
        assert_eq!(hot, [0, 0, 1, 0, 1], "{label}");
        assert!(
            s.iter().all(|e| e.word.state() == TierState::Idle),
            "{label}"
        );
        // `h` has no vector: the poll of `g` samples it only from its vector on.
        assert_eq!(words.map(TierWord::hotness), [1, 1, 0], "{label}");
        // The slot: empty at the first call, full later.
        let full: Vec<_> = s.iter().map(|e| e.slot_full).collect();
        assert_eq!(full, [false, true, true, true, true], "{label}");
    }
}

/// A call poll samples the callee too, after the caller and at the same frame: `h`, which has
/// no poll of its own. A callee that is no function gives no sample. (The first sample of `g` is
/// the one of the call from Rust, which takes the last unit; it has no frame yet.)
#[test]
fn a_call_poll_samples_the_callee() {
    if !jit_runs() {
        return;
    }
    for (c, label) in each_config() {
        let c = IsolateConfig {
            feedback_threshold: 1,
            ..c
        };
        let (s, bad) = on_big_stack(move || {
            let exec = ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled);
            let mut iso = loaded(c.clone(), exec);
            call(&mut iso, "g", None);
            reset(Mode::Count);
            assert_eq!(call(&mut iso, "g", Some(1)).to_bits(), int(7));
            let s = seen();
            // `k`: `return 1();`.
            let mut k = Asm::new(meta("k", 0, 0, 0, 0));
            let r = k.b.new_register();
            k.b.lda_smi(1).star(r);
            k.b.call_undefined_receiver0(r, k.call).return_();
            let mut sc = Asm::script(0);
            let f = sc.b.function_constant(FunctionId(1));
            sc.b.create_closure(f, sc.closure, 0);
            sc.sta_global("k");
            sc.b.lda_undefined().return_();
            iso.run_raw(unit("", vec![sc.finish(), k.finish()]), "k.js")
                .expect("the script runs");
            let k = iso.global_raw("k").expect("k");
            reset(Mode::Count);
            iso.cx.budget = 1;
            assert!(iso.call_raw(k, Value::UNDEFINED, &[]).is_err());
            (s, seen())
        });
        let polls = |s: &[Seen]| -> Vec<_> {
            s.iter()
                .filter(|e| e.reason == HotReason::DispatchCall)
                .map(|e| (e.function, e.frame_fn, e.opcode, e.has_vector))
                .collect()
        };
        let call0 = Some(Opcode::CallUndefinedReceiver0);
        assert_eq!(
            polls(&s),
            [
                (2, None, None, true),
                (2, Some(2), call0, true),
                (3, Some(2), call0, true)
            ],
            "{label}"
        );
        let at = |e: &Seen| (e.frame, e.offset);
        assert_eq!(at(&s[s.len() - 2]), at(&s[s.len() - 1]), "{label}");
        assert_eq!(polls(&bad), [(1, Some(1), call0, true)], "{label}: 1()");
    }
}

/// `FirstEntry`: each entry from Rust of a function with no vector makes the vector (the
/// threshold is 0) and then samples `Forced` at offset 0 of the new frame. A vector made at a
/// T0 call names the caller's frame and its call.
#[test]
fn first_entry_samples_each_entry_from_rust() {
    if !jit_runs() {
        return;
    }
    for (c, label) in each_config() {
        let s = on_big_stack(move || {
            reset(Mode::Count);
            let mut iso = loaded(
                c,
                ExecOptions::jit().tier_hooks(&COUNT, TierStart::FirstEntry),
            );
            for name in ["f", "g", "f"] {
                call(&mut iso, name, None);
            }
            seen()
        });
        use HotReason::*;
        let key: Vec<_> = s
            .iter()
            .map(|e| (e.reason, e.function, e.frame_fn))
            .collect();
        assert_eq!(
            key,
            [
                (VectorMade, 0, Some(0)),
                (Forced, 0, Some(0)),
                (VectorMade, 1, Some(1)),
                (Forced, 1, Some(1)),
                (VectorMade, 2, Some(2)),
                (Forced, 2, Some(2)),
                (VectorMade, 3, Some(2)),
            ],
            "{label}: the second call of f has a vector, so no entry sample"
        );
        let entry_offsets: Vec<_> = s.iter().take(6).map(|e| e.offset).collect();
        assert_eq!(entry_offsets, [0; 6], "{label}");
        assert_eq!(
            s[6].opcode,
            Some(Opcode::CallUndefinedReceiver0),
            "{label}: h's vector at g's call"
        );
        assert_eq!(s[6].frame, s[5].frame, "{label}: g's frame");
    }
}

/// No table and a counting table give the same facts (the samples change no feedback).
#[test]
fn a_counting_table_changes_no_fact() {
    if !jit_runs() {
        return;
    }
    for (c, label) in each_config() {
        let (none, counted, n) = on_big_stack(move || {
            reset(Mode::Count);
            let snap = |exec| {
                let iso = sampled_run(c.clone(), exec);
                let hash = program().content_hash();
                export_facts(&iso, &hash)
                    .expect("the unit is loaded")
                    .encode()
            };
            let none = snap(ExecOptions::jit());
            assert!(seen().is_empty());
            let counted = snap(ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled));
            (none, counted, seen().len())
        });
        assert_eq!(n, 5, "{label}: the hooks ran");
        assert_eq!(none, counted, "{label}");
    }
}

// ---- the records of the feedback mode `window` ----------------------------------------------------

/// The options of the sampled tier.
pub(super) fn window() -> ExecOptions {
    ExecOptions::jit()
        .tier_hooks(&COUNT, TierStart::Sampled)
        .feedback(Feedback::WINDOW)
}

/// The samples right before the question for code: the questions come at the powers of 2 from 2 on, also
/// when the count goes on at its half. A function with code records at all times, a refused one never.
#[test]
fn a_function_records_in_the_period_before_a_question() {
    if !jit_runs() {
        return;
    }
    on_big_stack(move || {
        reset(Mode::Count);
        let iso = loaded(IsolateConfig::default(), window());
        let fi = info(&iso, 1);
        assert!(fi.records.get() & RECORDS == 0, "a function with no sample");
        const DIRECT: u32 = 200 << 16;
        let mut periods = 0;
        for n in 0..=HOTNESS_MAX {
            let next = if n == HOTNESS_MAX {
                HOTNESS_MAX / 2 + 1
            } else {
                n + 1
            };
            let question = next > 1 && next.is_power_of_two();
            periods += u32::from(question);
            for (state, want) in [
                (TierState::Idle, question),
                (TierState::Waiting, question),
                (TierState::Installed, true),
                (TierState::Refused, false),
            ] {
                let bits = match state {
                    TierState::Idle => 0,
                    TierState::Installed => 1,
                    TierState::Refused => 2,
                    TierState::Waiting => 3,
                };
                for direct in [0, DIRECT] {
                    crate::tier::set_word(&iso.rt, fi, (bits << 24) | direct | n);
                    let word = FunctionRef::of(fi).tier();
                    assert_eq!((word.state(), word.hotness()), (state, n));
                    assert_eq!(fi.records.get() & RECORDS != 0, want, "{state:?} {n}");
                }
            }
        }
        // The hotness 1, 3, 7 and so on, and the highest one.
        assert_eq!(periods, 16);
    });
}

/// The records of `k(x)`: `return x + 1;` (`AddSmi`), by the state of the function. A double runs in the
/// fast body, which records only under `full`, and `undefined` in the cold one. The isolate has the
/// handlers of `ics_only` under `window`, and the results do not differ.
#[test]
fn t0_records_in_the_cold_bodies_of_the_functions_that_need_it() {
    if !jit_runs() {
        return;
    }
    let program = || {
        let mut k = Asm::new(meta("k", 1, 0, 0, 0));
        let x = k.b.parameter(0);
        k.b.ldar(x).add_smi(1, k.bin).return_();
        let mut sc = Asm::script(0);
        let c = sc.b.function_constant(FunctionId(1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global("k");
        sc.b.lda_undefined().return_();
        unit("", vec![sc.finish(), k.finish()])
    };
    const NUMBER: u32 = ep9_facts::BinaryHint::NUMBER.bits() as u32;
    const ODDBALL: u32 = ep9_facts::BinaryHint::ODDBALL.bits() as u32;
    let state = |s: u32, hotness: u32| (s << 24) | hotness;
    let window = window();
    let full = window.feedback(Feedback::FULL);
    let ics = window.feedback(Feedback::ICS_ONLY);
    // (The cold body records both operands, so `undefined + 1` leaves both bits.)
    let both = [NUMBER, NUMBER | ODDBALL];
    let cold = [0, NUMBER | ODDBALL];
    for &d in Dispatch::ALL {
        for (exec, word, want) in [
            (full, state(0, 0), both),
            (full, state(2, 5), both),
            (ics, state(0, 1), [0; 2]),
            (ics, state(1, 1), [0; 2]),
            (window, state(0, 0), [0; 2]),
            (window, state(0, 1), cold),
            (window, state(0, 2), [0; 2]),
            (window, state(0, 3), cold),
            (window, state(3, 3), cold),
            (window, state(0, 6), [0; 2]),
            (window, state(1, 6), cold),
            (window, state(2, 1), [0; 2]),
        ] {
            let got = on_big_stack(move || {
                reset(Mode::Count);
                let c = IsolateConfig {
                    feedback_threshold: 0,
                    ..config(d, false)
                };
                let mut iso = Isolate::new_with(c, exec).expect("an isolate");
                iso.run_raw(program(), "k.js").expect("the script runs");
                let mut table = d.table(exec.feedback_mode()).map(|h| h as usize);
                // Every isolate has the way back into T1 text of `t1_call::way_in`.
                table[usize::from(crate::interp::OP_RESUME_NATIVE)] =
                    crate::t1_call::resume_address();
                let same = |iso: &Isolate| iso.cx.table.map(|h| h as usize) == table;
                assert!(same(&iso), "the table of the mode");
                let run = |iso: &mut Isolate, x: Value| {
                    let k = iso.global_raw("k").expect("a global");
                    iso.call_raw(k, Value::UNDEFINED, &[x]).expect("k(x)")
                };
                run(&mut iso, Value::int32(1));
                let bits = |iso: &Isolate| {
                    let v = crate::feedback::vector(info(iso, 1)).expect("a vector");
                    (0..crate::feedback::slot_count(v))
                        .map(|i| crate::feedback::value(v, i))
                        .filter(|&v| v >= crate::frame::int32_bits(0))
                        .fold(0, |all, v| all | crate::frame::int32_of(v) as u32)
                };
                assert_eq!(bits(&iso), 0, "an int32 leaves no record");
                [Value::number(0.5), Value::UNDEFINED].map(|x| {
                    crate::tier::set_word(&iso.rt, info(&iso, 1), word);
                    let mark = info(&iso, 1).records.get();
                    iso.cx.budget = 1_000;
                    let r = run(&mut iso, x);
                    let r = r.as_number().expect("a number");
                    assert!(r == 1.5 || r.is_nan(), "{r}");
                    assert!(same(&iso), "the table never changes");
                    // A case of a cold body that found no mark leaves one. (An `ics_only` isolate has 0.)
                    let missed = mark != 0 && mark & RECORDS == 0 && r.is_nan();
                    let want = mark | if missed { MISSED } else { 0 };
                    assert_eq!(info(&iso, 1).records.get(), want, "{mark} {r}");
                    bits(&iso)
                })
            });
            assert_eq!(got, want, "{} {exec:?} {word:#x}", d.name());
        }
    }
}

/// A question waits for records only if a case is missing. The period after it has the mark, also over a poll
/// in a loop, and the next sample at a call says that the records came.
#[test]
fn a_question_waits_1_period_for_a_missing_case() {
    use HotReason::{CallPoll, DispatchCall, LoopPoll};
    thread_local! {
        /// The answers of [`TierCx::records_came`] and [`TierCx::waits_for_records`] at each sample.
        static ASKED: RefCell<Vec<(bool, bool)>> = const { RefCell::new(Vec::new()) };
    }
    static ASKS: TierHooks = TierHooks {
        on_hot: |cx, f, _| {
            ASKED.with(|a| {
                let answer = (cx.records_came(), cx.waits_for_records(f));
                a.borrow_mut().push(answer);
            });
        },
        on_osr: no_osr,
        on_invalidate: no_invalidate,
    };
    if !jit_runs() {
        return;
    }
    on_big_stack(|| {
        let exec = window().tier_hooks(&ASKS, TierStart::Sampled);
        let c = IsolateConfig {
            feedback_threshold: 0,
            ..IsolateConfig::default()
        };
        let mut iso = loaded(c, exec);
        call(&mut iso, "f", None);
        let fi = info(&iso, 1);
        for (missed, samples, want) in [
            // No case is missing.
            (false, vec![CallPoll, CallPoll], vec![(false, false); 2]),
            (
                true,
                vec![CallPoll, CallPoll, CallPoll],
                vec![(false, true), (true, false), (false, false)],
            ),
            (
                true,
                vec![CallPoll, LoopPoll, LoopPoll, CallPoll, CallPoll],
                vec![
                    (false, true),
                    (true, false),
                    (true, false),
                    (true, false),
                    (false, false),
                ],
            ),
            (
                true,
                vec![CallPoll, DispatchCall, CallPoll],
                vec![(false, true), (true, false), (false, false)],
            ),
        ] {
            // From here on the count has no power of 2, so no period has a mark of its own.
            crate::tier::set_word(&iso.rt, fi, 40);
            if missed {
                fi.records.set(fi.records.get() | MISSED);
            }
            ASKED.with(|a| a.borrow_mut().clear());
            for (&reason, &(_, waits)) in samples.iter().zip(&want) {
                crate::tier::sample(&iso.rt, fi, reason);
                assert!(
                    !waits || fi.records.get() & RECORDS != 0,
                    "the period has records"
                );
            }
            assert_eq!(ASKED.with(RefCell::take), want, "{samples:?}");
        }
    });
}

/// A real self-recursive call poll samples the function once: opening an `AGAIN` wait (after `MISSED`) or a
/// power-of-2 recording period (`6 -> 7`) is not immediately consumed or skipped by the callee half of the
/// same poll, so the function actually runs under `RECORDS` and writes its cold case before the next ask.
#[test]
fn a_recursive_call_poll_does_not_consume_its_own_wait() {
    use crate::tier::SiteUse;
    use HotReason::CallPoll;
    type RecSample = (u32, u32, HotReason, bool, bool, bool);
    thread_local! {
        /// `(hotness, direct, reason, records_came, waits, has_step)` at each sample.
        static SEEN: RefCell<Vec<RecSample>> = const { RefCell::new(Vec::new()) };
    }
    static HOOKS: TierHooks = TierHooks {
        on_hot: |cx, f, reason| {
            let w = f.tier();
            let came = cx.records_came();
            let has_step = f
                .instructions()
                .any(|insn| f.site_use(&insn) == SiteUse::Step);
            let waits = !came && w.hotness() == 6 && w.direct() == 2 && cx.waits_for_records(f);
            SEEN.with(|s| {
                s.borrow_mut()
                    .push((w.hotness(), w.direct(), reason, came, waits, has_step));
            });
        },
        on_osr: no_osr,
        on_invalidate: no_invalidate,
    };
    if !jit_runs() {
        return;
    }
    let program = || {
        let mut r = Asm::new(meta("rec", 2, 0, 0, 0));
        let n = r.b.parameter(0);
        let x = r.b.parameter(1);
        let n1 = r.b.new_register();
        // `x + 1`: int32 leaves no record; `undefined` takes the cold body (`MISSED` unmarked, bits marked).
        r.b.ldar(x).add_smi(1, r.bin);
        let done = r.b.new_label();
        r.b.lda_zero()
            .test_greater_than(n, r.cmp)
            .jump_if_false(done);
        r.b.ldar(n).add_smi(-1, r.bin).star(n1);
        r.lda_global("rec");
        r.b.star(r.f)
            .call_undefined_receiver2(r.f, n1, x, r.call)
            .return_();
        r.b.bind(done);
        r.b.lda_zero().return_();
        let mut sc = Asm::script(0);
        let c = sc.b.function_constant(FunctionId(1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global("rec");
        sc.b.lda_undefined().return_();
        unit("", vec![sc.finish(), r.finish()])
    };
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let exec = window().tier_hooks(&HOOKS, TierStart::Sampled);
            let c = IsolateConfig {
                feedback_threshold: 0,
                ..config(d, false)
            };
            let mut iso = Isolate::new_with(c, exec).expect("an isolate");
            iso.run_raw(program(), "rec.js").expect("the script runs");
            let rec = iso.global_raw("rec").expect("rec");
            let run = |iso: &mut Isolate, n: i32, x: Value, budget: i64| {
                iso.cx.budget = budget;
                let v = iso
                    .call_raw(rec, Value::UNDEFINED, &[Value::int32(n), x])
                    .expect("rec");
                assert_eq!(v.to_bits(), int(0));
            };
            // Warm up with an int32 so `rec` has a vector with empty `bin` feedback.
            run(&mut iso, 0, Value::int32(1), 1_000);

            // Part 1: `MISSED` -> recursive call poll opens `AGAIN` at hotness 6 and must NOT consume it
            // in the same poll; `rec(0)` then executes under `RECORDS` and records the cold case.
            crate::tier::set_word(&iso.rt, info(&iso, 1), 4);
            SEEN.with(|s| s.borrow_mut().clear());
            // Budget 3: Rust->rec(3) 3->2; rec(3)->rec(2) 2->1; rec(2)->rec(1) Last sample 4->5 (budget 1->0);
            // rec(1) runs `undefined + 1` -> sets MISSED; rec(1)->rec(0) polls at budget 0 -> 5->6, opens AGAIN.
            run(&mut iso, 3, Value::UNDEFINED, 3);
            assert_eq!(
                SEEN.with(RefCell::take),
                vec![
                    (5, 1, CallPoll, false, false, false),
                    (6, 2, CallPoll, false, true, false),
                ],
                "{}: recursive poll must not consume its own wait",
                d.name()
            );
            assert_eq!(word(&iso, 1).hotness(), 6, "{}", d.name());
            assert_ne!(info(&iso, 1).records.get() & RECORDS, 0, "{}", d.name());

            // The next sample arrives after `rec(0)` ran under `RECORDS`: `records_came` is true and the
            // recorded cold case is now visible (`SiteUse::Step`).
            run(&mut iso, 3, Value::UNDEFINED, 3);
            assert_eq!(
                SEEN.with(RefCell::take),
                vec![
                    (7, 3, CallPoll, true, false, true),
                    (8, 4, CallPoll, false, false, true),
                ],
                "{}: next sample sees the fresh record",
                d.name()
            );

            // Part 2: power-of-2 recording window (`6 -> 7`) opened by a recursive call poll is not skipped
            // to `8` in the same poll.
            crate::tier::set_word(&iso.rt, info(&iso, 1), 5);
            SEEN.with(|s| s.borrow_mut().clear());
            run(&mut iso, 3, Value::UNDEFINED, 3);
            assert_eq!(word(&iso, 1).hotness(), 7, "{}", d.name());
            assert_ne!(info(&iso, 1).records.get() & RECORDS, 0, "{}", d.name());
            assert_eq!(
                SEEN.with(RefCell::take),
                vec![
                    (6, 1, CallPoll, false, false, true),
                    (7, 2, CallPoll, false, false, true),
                ],
                "{}: power-of-2 recording period must not be skipped",
                d.name()
            );
        });
    }
}

/// A call with a prefix records for the function that makes it: `f` calls `g`, which is in a register that
/// needs 2 bytes, and only one of the two has the mark. (The step has the frame of `g` when it records.)
#[test]
fn a_call_with_a_prefix_records_for_its_caller() {
    if !jit_runs() {
        return;
    }
    let program = || {
        let mut g = Asm::new(meta("g", 0, 0, 0, 0));
        g.b.lda_smi(7).return_();
        let mut f = Asm::new(meta("f", 0, 0, 0, 0));
        f.b.new_register_list(300);
        let far = f.b.new_register();
        f.lda_global("g");
        f.b.star(far)
            .call_undefined_receiver0(far, f.call)
            .return_();
        let mut sc = Asm::script(0);
        for (i, name) in ["f", "g"].into_iter().enumerate() {
            let c = sc.b.function_constant(FunctionId(i as u32 + 1));
            sc.b.create_closure(c, sc.closure, 0);
            sc.sta_global(name);
        }
        sc.b.lda_undefined().return_();
        unit("", vec![sc.finish(), f.finish(), g.finish()])
    };
    const CODE: u32 = 1 << 24;
    const REFUSED: u32 = 2 << 24;
    for &d in Dispatch::ALL {
        for (caller, callee) in [(CODE, REFUSED), (REFUSED, CODE)] {
            let named = on_big_stack(move || {
                reset(Mode::Count);
                let c = IsolateConfig {
                    feedback_threshold: 0,
                    ..config(d, false)
                };
                let mut iso = Isolate::new_with(c, window()).expect("an isolate");
                iso.run_raw(program(), "far.js").expect("the script runs");
                let site = |iso: &Isolate| {
                    let f = FunctionRef::of(info(iso, 1));
                    let far = |i: &ep9_bytecode::Instruction<'_>| {
                        i.opcode == Opcode::CallUndefinedReceiver0
                            && i.scale != ep9_bytecode::OperandScale::Single
                    };
                    assert_eq!(
                        f.instructions().filter(far).count(),
                        1,
                        "1 call with a prefix"
                    );
                    let v = crate::feedback::vector(info(iso, 1)).expect("a vector");
                    crate::feedback::key(v, 0)
                };
                // The first call makes the vectors, the others run in the window of `profile::record_call`.
                for _ in 0..3 {
                    crate::tier::set_word(&iso.rt, info(&iso, 1), caller);
                    crate::tier::set_word(&iso.rt, info(&iso, 2), callee);
                    call(&mut iso, "f", Some(crate::interp::BUDGET - 8));
                }
                site(&iso) != UNDEFINED
            });
            assert_eq!(named, caller == CODE, "{} {caller:#x}", d.name());
        }
    }
}

/// The polls of a loop count at all times, as the choice compares them with all samples. An
/// `ics_only` isolate counts none.
#[test]
fn the_polls_of_a_loop_count_under_window() {
    if !jit_runs() {
        return;
    }
    for d in Dispatch::ALL {
        for (exec, want) in [
            (window(), [0, 1, 4]),
            (window().feedback(Feedback::FULL), [0, 1, 4]),
            (window().feedback(Feedback::ICS_ONLY), [0; 3]),
        ] {
            let got = on_big_stack(move || {
                reset(Mode::Count);
                let mut iso = loaded(config(*d, false), exec);
                let polls = |iso: &Isolate| {
                    let f = FunctionRef::of(info(iso, 1));
                    f.instructions().map(|i| f.loop_polls(&i)).sum::<u32>()
                };
                // The first poll makes the vector.
                [1, 1, 3].map(|n| {
                    for _ in 0..n {
                        call(&mut iso, "f", Some(1));
                    }
                    polls(&iso)
                })
            });
            assert_eq!(got, want, "{} {exec:?}", d.name());
        }
    }
}

/// The same for a loop so long that its `JumpLoop` has a prefix.
#[test]
fn the_polls_of_a_long_loop_count_under_window() {
    if !jit_runs() {
        return;
    }
    let program = || {
        let mut f = Asm::new(meta("f", 0, 0, 0, 0));
        let i = f.b.new_register();
        f.b.lda_zero().star(i);
        let head = f.b.bound_label();
        let exit = f.b.new_label();
        f.b.lda_smi(3).test_less_than(i, f.cmp).jump_if_false(exit);
        (0..200).for_each(|_| {
            f.b.ldar(i);
        });
        f.b.inc(f.bin).star(i).jump_loop(head, 0, f.loop_);
        f.b.bind(exit);
        f.b.ldar(i).return_();
        let mut sc = Asm::script(0);
        let c = sc.b.function_constant(FunctionId(1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global("f");
        sc.b.lda_undefined().return_();
        unit("", vec![sc.finish(), f.finish()])
    };
    for d in Dispatch::ALL {
        let run = |feedback| {
            on_big_stack(move || {
                reset(Mode::Count);
                let exec = window().feedback(feedback);
                let mut iso = Isolate::new_with(config(*d, false), exec).expect("an isolate");
                iso.run_raw(program(), "long.js").expect("the script runs");
                for _ in 0..5 {
                    call(&mut iso, "f", Some(1));
                }
                let f = info(&iso, 1);
                let wide = FunctionRef::of(f).instructions().any(|i| {
                    i.opcode == Opcode::JumpLoop && i.scale != ep9_bytecode::OperandScale::Single
                });
                assert!(wide, "the loop jump has a prefix");
                let v = crate::feedback::vector(f).expect("a vector");
                (0..crate::feedback::slot_count(v))
                    .map(|i| (crate::feedback::key(v, i), crate::feedback::value(v, i)))
                    .collect::<Vec<_>>()
            })
        };
        let full = run(Feedback::FULL);
        assert_eq!(run(Feedback::WINDOW), full, "{}", d.name());
        assert_ne!(run(Feedback::ICS_ONLY), full, "{}", d.name());
    }
}

/// The frame of a debug copy can come to a sample after the debugger went. The copy has the mark of a function
/// with no sample, whatever its function has, and the sample finds it in order (`sample_slow` checks that).
#[test]
fn a_debug_copy_has_the_mark_of_a_new_function() {
    if !jit_runs() {
        return;
    }
    on_big_stack(|| {
        for exec in [window(), window().feedback(Feedback::FULL)] {
            reset(Mode::Count);
            let iso = loaded(IsolateConfig::default(), exec);
            let fi = info(&iso, 1);
            let new = fi.records.get();
            crate::tier::set_word(&iso.rt, fi, 1);
            fi.records.set(fi.records.get() | MISSED);
            let copy = fi.debug_twin(fi.code);
            let samples = exec.feedback_mode() == Feedback::WINDOW;
            assert_eq!(copy.records.get(), if samples { new } else { 0 });
            let before = seen().len();
            for _ in 0..3 {
                crate::tier::sample(&iso.rt, &copy, HotReason::LoopPoll);
            }
            assert_eq!(
                seen().len(),
                before,
                "a copy has no vector: no hook sees it"
            );
        }
    });
}

/// A run under `window` has no profile, and the export says so.
#[test]
fn an_export_of_a_window_run_is_an_error() {
    if !jit_runs() {
        return;
    }
    let got = on_big_stack(|| {
        reset(Mode::Count);
        let iso = sampled_run(config(Dispatch::Sibling, false), window());
        export_facts(&iso, &program().content_hash()).map(|_| ())
    });
    assert!(got.is_err_and(|e| e.contains("no profile")), "{got:?}");
}

/// The slot is empty until a hook fills it, keeps its value between samples, and drops 1
/// time, with the isolate. An isolate with no table keeps it empty.
#[test]
fn the_state_slot_drops_once_with_the_isolate() {
    if !jit_runs() {
        return;
    }
    let (drops, empty) = on_big_stack(|| {
        reset(Mode::Count);
        let c = config(Dispatch::Sibling, false);
        let iso = sampled_run(
            c.clone(),
            ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled),
        );
        assert_eq!(DROPS.with(Cell::get), (0, 0), "dropped before the isolate");
        drop(iso);
        let drops = DROPS.with(Cell::get);
        let iso = sampled_run(c, ExecOptions::jit());
        let state = iso.rt.tier_state.take();
        (drops, state.is_none())
    });
    assert_eq!(drops, (1, 5), "1 drop, after the 5 samples");
    assert!(empty);
}

// ---- the rules -------------------------------------------------------------------------------

/// T1 compiles only a function with a vector (H38 R10): with no vector the polls count the
/// hotness, but the table sees nothing. A call that samples its callee (from Rust, at the last unit,
/// or at the poll of the caller) does not count for a callee with no vector.
#[test]
fn a_function_with_no_vector_is_not_offered() {
    if !jit_runs() {
        return;
    }
    let (s, words) = on_big_stack(|| {
        reset(Mode::Count);
        let c = IsolateConfig {
            feedback_threshold: u32::MAX,
            ..config(Dispatch::Sibling, false)
        };
        let iso = sampled_run(c, ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled));
        let w = [word(&iso, 1), word(&iso, 2), word(&iso, 3)];
        assert!(!FunctionRef::of(info(&iso, 1)).has_vector());
        (seen(), w)
    });
    assert_eq!(s, []);
    assert_eq!(words.map(TierWord::hotness), [1, 1, 0]);
}

/// A refusal sets the state and the cause and resets the hotness (MC-w27-9): the next poll
/// counts from 0 and the table still sees the function.
#[test]
fn a_refusal_resets_the_hotness() {
    if !jit_runs() {
        return;
    }
    let (s, w) = on_big_stack(|| {
        reset(Mode::Refuse);
        let mut iso = sampled_run(
            config(Dispatch::Sibling, false),
            ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled),
        );
        let after_first = word(&iso, 1);
        // 2 units: the entry does not take the last one, so the loop poll is the only sample.
        call(&mut iso, "f", Some(2));
        (seen(), [after_first, word(&iso, 1)])
    });
    assert_eq!(
        (w[0].state(), w[0].cause(), w[0].hotness()),
        (TierState::Refused, 5, 0)
    );
    let polls: Vec<_> = s
        .iter()
        .filter(|e| e.reason == HotReason::LoopPoll)
        .map(|e| (e.word.state(), e.word.cause(), e.word.hotness()))
        .collect();
    assert_eq!(
        polls,
        [(TierState::Idle, 0, 1), (TierState::Refused, 5, 1)],
        "the second poll counts from 0"
    );
    assert_eq!((w[1].state(), w[1].hotness()), (TierState::Refused, 0));
}

/// `TierCx::install`: a refusal of `install_code` leaves the word as it was; an install says
/// `Installed` in the word and gives the registry entry of the function; an installed
/// function is not offered again (its polls still count).
#[test]
fn install_marks_the_word_and_a_refusal_changes_nothing() {
    if !jit_runs() {
        return;
    }
    let (got, s, w, unin) = on_big_stack(|| {
        reset(Mode::Install);
        let mut iso = sampled_run(
            config(Dispatch::Sibling, false),
            ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled),
        );
        let got = INSTALLED.with(Cell::get).expect("the hook installed");
        // Back on T0 before the next call (the fake code is never entered).
        let unin = crate::native::uninstall_code(&iso.rt, info(&iso, 1)).map(|e| e.start);
        call(&mut iso, "f", Some(1));
        (got, seen(), word(&iso, 1), unin)
    });
    assert_eq!(
        got.refused,
        Err(InstallRefused::Install(InstallError::Kind(
            DispatchKind::Opt
        )))
    );
    assert_eq!(got.word_after_refusal, got.word_before);
    assert_eq!(got.word_before.state(), TierState::Idle);
    assert_eq!(got.word_after.state(), TierState::Installed);
    assert_eq!(got.word_after.hotness(), got.word_before.hotness());
    assert_eq!(
        (got.entry_function, got.entry_start),
        (got.function, fake().start)
    );
    assert_eq!(unin, Ok(fake().start));
    let loop_polls = s.iter().filter(|e| e.reason == HotReason::LoopPoll).count();
    assert_eq!(loop_polls, 1, "the installed function is not offered again");
    // 2 loop polls, and the second call from Rust, which takes the last unit.
    assert_eq!((w.state(), w.hotness()), (TierState::Installed, 3));
}

// ---- the D6 profiler seat (T1 PR 3, route TIER-JITDUMP-SEAT) ---------------------------------

/// Runs `f` with budget 1 under the counting table in [`Mode::Seat`]: its first `LoopPoll`
/// runs the steps of `seat`. Then `f` runs again (on T0: no step leaves code in its slot).
/// Returns the steps and the id of `f` (its FunctionInfo address).
fn seat_run(seat: Seat) -> (Vec<SeatStep>, usize) {
    on_big_stack(move || {
        reset(Mode::Seat(seat));
        let mut iso = loaded(config(Dispatch::Sibling, false), window());
        let (rt, fi, h) = (
            core::ptr::from_ref::<Runtime>(&iso.rt),
            core::ptr::from_ref(info(&iso, 1)),
            core::ptr::from_ref(info(&iso, 3)),
        );
        SEAT_PTRS.with(|p| p.set((rt, fi, h)));
        assert_eq!(call(&mut iso, "f", Some(1)).to_bits(), int(3));
        assert!(SEAT_DONE.with(Cell::get), "the hook ran the steps");
        assert_eq!(call(&mut iso, "f", Some(1)).to_bits(), int(3), "f on T0");
        (SEAT_LOG.with(RefCell::take), fi.addr())
    })
}

/// The registry entry of the fake range for the function `function`.
fn fake_entry(function: usize) -> CodeEntry {
    CodeEntry {
        kind: DispatchKind::Baseline,
        start: fake().start,
        len: FAKE.len(),
        function,
    }
}

/// `register` adds the registry entry and says `Installed` in the word, and leaves the slot on
/// T0; `commit` writes the slot (H38 D6: the profiler step goes between the 2).
#[test]
fn register_adds_the_entry_and_leaves_the_slot() {
    if !jit_runs() {
        return;
    }
    let (steps, id) = seat_run(Seat::Commit);
    let names: Vec<_> = steps.iter().map(|s| s.step).collect();
    assert_eq!(names, ["before", "register", "commit", "uninstall"]);
    let [before, reg, commit, back] = [steps[0], steps[1], steps[2], steps[3]];
    let want = fake_entry(id);
    assert_eq!(before.f.entry, None);
    assert_eq!(before.f.slot, Some(DispatchKind::Interp));
    assert_eq!(before.f.word.state(), TierState::Idle);
    assert_eq!(reg.result, Some(Ok(want)));
    assert_eq!(
        (reg.f.entry, reg.f.len, reg.f.word.state()),
        (Some(want), before.f.len + 1, TierState::Installed),
        "register: the entry and the word"
    );
    assert_eq!(
        (reg.f.slot, reg.f.slot_entry),
        (before.f.slot, before.f.slot_entry),
        "register: no slot write"
    );
    assert_eq!(reg.f.word.hotness(), before.f.word.hotness());
    assert_eq!(commit.result, Some(Ok(want)));
    assert_eq!(
        (commit.f.slot, commit.f.slot_entry, commit.f.entry),
        (Some(DispatchKind::Baseline), fake().start, Some(want)),
        "commit: the slot, last"
    );
    assert_eq!(
        back.result,
        Some(Ok(want)),
        "uninstall_code finds it by the slot"
    );
    assert_eq!((back.f.entry, back.f.len), (None, before.f.len));
    assert_eq!(
        (back.f.slot, back.f.slot_entry),
        (before.f.slot, before.f.slot_entry)
    );
}

/// A `Registered` dropped with no commit takes its registry entry back and puts the word back
/// (rule S-2), so a second `register` of the same range passes.
#[test]
fn a_dropped_registration_takes_the_entry_back() {
    if !jit_runs() {
        return;
    }
    let (steps, id) = seat_run(Seat::Drop);
    let names: Vec<_> = steps.iter().map(|s| s.step).collect();
    assert_eq!(
        names,
        ["before", "register", "drop", "register again", "drop"]
    );
    let before = steps[0];
    for s in [steps[1], steps[3]] {
        assert_eq!(s.result, Some(Ok(fake_entry(id))), "{}", s.step);
        assert_eq!(s.f.entry, Some(fake_entry(id)), "{}", s.step);
        assert_eq!(s.f.word.state(), TierState::Installed, "{}", s.step);
    }
    for s in [steps[2], steps[4]] {
        assert_eq!(
            s.f, before.f,
            "a drop puts the registry, the slot and the word back"
        );
    }
}

/// Between `register` and `commit` the slot is still on T0; the pending mark (Codex r1 F2)
/// refuses a second `register` in the same hook call, before the word guard (rule S-3) is
/// read, so the registry gets 1 entry only.
#[test]
fn a_pending_function_is_not_registered_twice() {
    if !jit_runs() {
        return;
    }
    let (steps, id) = seat_run(Seat::Twice);
    let names: Vec<_> = steps.iter().map(|s| s.step).collect();
    assert_eq!(names, ["before", "register", "register again", "drop"]);
    let [before, reg, again, dropped] = [steps[0], steps[1], steps[2], steps[3]];
    assert_eq!(reg.result, Some(Ok(fake_entry(id))));
    assert_eq!(
        again.result,
        Some(Err(InstallRefused::Install(InstallError::AlreadyNative)))
    );
    assert_eq!(again.f.len, before.f.len + 1, "1 entry only");
    assert_eq!(
        again.f.word, reg.f.word,
        "the refusal keeps the pending word"
    );
    assert_eq!(dropped.f, before.f);
}

/// A `refuse` while a `Registered` of the function lives does not open the guard (Codex r1
/// F2): the word says `Refused`, but the pending mark refuses a second `register`, so 2
/// commits cannot leave a registry entry that no slot names. The drop puts the registry, the
/// slot and the word back.
#[test]
fn a_refusal_while_pending_does_not_allow_a_second_registration() {
    if !jit_runs() {
        return;
    }
    let (steps, id) = seat_run(Seat::RefuseBetween);
    let names: Vec<_> = steps.iter().map(|s| s.step).collect();
    let before = steps[0];
    assert_eq!(steps[1].result, Some(Ok(fake_entry(id))));
    assert_eq!(
        steps[2].f.word.state(),
        TierState::Refused,
        "refuse writes the word"
    );
    assert_eq!(
        steps[3].result,
        Some(Err(InstallRefused::Install(InstallError::AlreadyNative))),
        "the second register of a pending function: {steps:#?}"
    );
    assert_eq!(steps[3].f.len, before.f.len + 1, "1 entry only");
    assert_eq!(
        steps[3].f.word, steps[2].f.word,
        "the refusal writes no word"
    );
    assert_eq!(
        names,
        ["before", "register", "refuse", "register again", "drop"]
    );
    assert_eq!(
        steps[4].f, before.f,
        "the drop puts the registry, the slot and the word back"
    );
}

/// `commit` clears the pending mark: after a commit (then `uninstall_code` and a `refuse`, so
/// that the slot and the word let it through), a second `register` in the same hook passes.
#[test]
fn a_commit_clears_the_pending_mark() {
    if !jit_runs() {
        return;
    }
    let (steps, id) = seat_run(Seat::AfterCommit);
    let got: Vec<_> = steps.iter().map(|s| (s.step, s.result)).collect();
    let want = Some(Ok(fake_entry(id)));
    assert_eq!(
        got,
        [
            ("before", None),
            ("register", want),
            ("commit, uninstall", want),
            ("refuse", None),
            ("register again", want),
            ("drop", None),
        ]
    );
    let (before, dropped) = (steps[0], steps[5]);
    assert_eq!(
        (
            dropped.f.entry,
            dropped.f.len,
            dropped.f.slot,
            dropped.f.slot_entry
        ),
        (None, before.f.len, before.f.slot, before.f.slot_entry),
        "no entry stays, the slot is on T0"
    );
}

/// `register` refuses as `install` does (one check list): no vector, kind Opt, an empty
/// range. Each refusal leaves the registry, the slot and the word as they were.
#[test]
fn register_refuses_as_install_does() {
    if !jit_runs() {
        return;
    }
    let (steps, _) = seat_run(Seat::Refusals);
    let got: Vec<_> = steps.iter().map(|s| (s.step, s.result)).collect();
    assert_eq!(
        got,
        [
            ("before", None),
            ("no vector", Some(Err(InstallRefused::NoVector))),
            (
                "kind",
                Some(Err(InstallRefused::Install(InstallError::Kind(
                    DispatchKind::Opt
                ))))
            ),
            (
                "empty",
                Some(Err(InstallRefused::Install(InstallError::Registry(
                    crate::RegistryError::Empty
                ))))
            ),
        ]
    );
    let before = steps[0];
    for s in &steps[1..] {
        assert_eq!(
            (s.f, s.h),
            (before.f, before.h),
            "{}: nothing changes",
            s.step
        );
    }
}

/// Each way in which code ends writes the mark for the records with the word ([`probe`] compares them).
#[test]
fn a_function_whose_code_ends_has_the_mark_of_its_word() {
    if !jit_runs() {
        return;
    }
    let (steps, _) = seat_run(Seat::Ends);
    let got: Vec<_> = (steps.iter().skip(1))
        .map(|s| {
            (
                s.step,
                s.f.word.state(),
                s.f.word.hotness(),
                s.f.word.ends(),
            )
        })
        .collect();
    use TierState::{Idle, Installed};
    // The sample that runs the steps is the first one, and a commit keeps the hotness.
    let first = steps[0].f.word.hotness();
    assert_eq!(
        got,
        [
            ("commit", Installed, first, 0),
            ("look", Installed, 0, 0),
            ("end", Idle, 0, 1),
            ("sample", Idle, 1, 1),
            ("no room", Idle, 0, 1),
            ("commit", Installed, 0, 1),
            ("debugger", Idle, 0, 1),
        ]
    );
    let last = steps.last().expect("a step");
    assert_eq!((last.f.len, last.f.slot), (steps[0].f.len, steps[0].f.slot));
}

// ---- the samples of the last budget unit -----------------------------------------------------

/// The call that takes the last unit samples its callee, with no poll: only the unit after it
/// polls. A call one unit earlier gives no sample.
#[test]
fn the_call_of_the_last_unit_samples_its_callee() {
    if !jit_runs() {
        return;
    }
    for (c, label) in each_config() {
        let c = IsolateConfig {
            feedback_threshold: 1,
            ..c
        };
        let (last, before) = on_big_stack(move || {
            let mut iso = loaded(c, ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled));
            call(&mut iso, "g", None);
            reset(Mode::Count);
            // The entry from Rust takes 1 unit, then `h()` in `g` takes the last one.
            assert_eq!(call(&mut iso, "g", Some(2)).to_bits(), int(7));
            assert_eq!(iso.cx.budget, 0);
            let last = seen();
            reset(Mode::Count);
            call(&mut iso, "g", Some(3));
            (last, seen())
        });
        let key: Vec<_> = last
            .iter()
            .map(|e| (e.reason, e.function, e.frame_fn, e.opcode))
            .collect();
        let call0 = Some(Opcode::CallUndefinedReceiver0);
        assert_eq!(
            key,
            [(HotReason::DispatchCall, 3, Some(2), call0)],
            "{label}: h, called in g"
        );
        assert_eq!(before, [], "{label}: 1 unit earlier");
    }
}

/// A call from Rust that polls or takes the last unit samples its callee before the frame of the
/// callee exists.
#[test]
fn a_call_from_rust_samples_its_callee() {
    if !jit_runs() {
        return;
    }
    for (c, label) in each_config() {
        let c = IsolateConfig {
            feedback_threshold: 1,
            ..c
        };
        let got = on_big_stack(move || {
            let mut iso = loaded(c, ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled));
            call(&mut iso, "h", None);
            [2, 1, 0].map(|budget| {
                reset(Mode::Count);
                assert_eq!(call(&mut iso, "h", Some(budget)).to_bits(), int(7));
                let s = seen();
                s.iter()
                    .map(|e| (e.reason, e.function, e.frame_fn))
                    .collect::<Vec<_>>()
            })
        });
        let sample = vec![(HotReason::DispatchCall, 3, None)];
        assert_eq!(got, [vec![], sample.clone(), sample], "{label}");
    }
}

/// The short calls from Rust, `call::call_accessor` (a getter) and `Cx::call_back` (a callback of a
/// builtin), leave a poll and the last unit to the general call, so they sample as it does.
#[test]
fn the_short_calls_from_rust_sample_their_callee() {
    if !jit_runs() {
        return;
    }
    for (c, label) in each_config() {
        let c = IsolateConfig {
            feedback_threshold: 1,
            ..c
        };
        let got = on_big_stack(move || {
            let mut iso = loaded(c, ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled));
            call(&mut iso, "h", None);
            [false, true].map(|callback| {
                [2, 1, 0].map(|budget| {
                    reset(Mode::Count);
                    iso.with_cx(|cx| {
                        let h = cx.global_binding("h")?.expect("h");
                        let cb = cx.callback(h, crate::Local::undefined());
                        let vm = cx.inner();
                        vm.budget = budget;
                        let r = if callback {
                            cx.call_back(&cb, [])?.bits()
                        } else {
                            let this = vm.rt().global();
                            crate::call::call_accessor(vm, h.bits(), this, None)
                        };
                        assert_eq!(r, int(7));
                        Ok(())
                    })
                    .expect("no throw");
                    let s = seen();
                    s.iter()
                        .map(|e| (e.reason, e.function, e.frame_fn))
                        .collect::<Vec<_>>()
                })
            })
        });
        let sample = vec![(HotReason::DispatchCall, 3, None)];
        let want = [vec![], sample.clone(), sample];
        assert_eq!(got, [want.clone(), want], "{label}");
    }
}

/// While a budget GC waits for a loop poll (`Heap::gc_asked`), each call polls. These polls give no
/// sample: a function that runs once then would get T1 code.
#[test]
fn a_call_gives_no_sample_while_a_gc_waits() {
    if !jit_runs() {
        return;
    }
    for d in Dispatch::ALL {
        let c = IsolateConfig {
            feedback_threshold: 1,
            ..config(*d, false)
        };
        let got = on_big_stack(move || {
            let mut iso = loaded(c, ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled));
            call(&mut iso, "h", None);
            [false, true].map(|waits| {
                reset(Mode::Count);
                iso.with_cx(|cx| {
                    let h = cx.global_binding("h")?.expect("h");
                    let cb = cx.callback(h, crate::Local::undefined());
                    let mut left = 100_000;
                    while waits && !cx.inner().rt().heap.gc_asked() {
                        assert!(left > 0, "no GC waits");
                        left -= 1;
                        cx.new_string(&"y".repeat(4096))?;
                    }
                    for budget in [1, 0] {
                        cx.inner().budget = budget;
                        assert_eq!(cx.call_back(&cb, [])?.bits(), int(7));
                    }
                    assert_eq!(cx.inner().rt().heap.gc_asked(), waits);
                    Ok(())
                })
                .expect("no throw");
                seen().len()
            })
        });
        assert_eq!(got, [2, 0], "{}", d.name());
    }
}

/// The samples in a row of direct calls from T1 code: a call from T0 starts the count again, and a sample
/// in a loop of the function says nothing.
#[test]
fn the_word_counts_the_direct_calls_in_a_row() {
    if !jit_runs() {
        return;
    }
    use HotReason::{CallPoll as T1, DispatchCall as T0, LoopPoll as Loop};
    let run = |reasons: &'static [HotReason]| {
        on_big_stack(move || {
            reset(Mode::Count);
            let exec = ExecOptions::jit().tier_hooks(&COUNT, TierStart::Sampled);
            let iso = loaded(config(Dispatch::Sibling, false), exec);
            for &r in reasons {
                crate::tier::sample(&iso.rt, info(&iso, 1), r);
            }
            let w = word(&iso, 1);
            assert_eq!((w.state(), w.cause()), (TierState::Idle, 0));
            (w.hotness(), w.direct())
        })
    };
    assert_eq!(run(&[T1]), (1, 1));
    assert_eq!(run(&[T0]), (1, 0));
    assert_eq!(run(&[Loop, Loop]), (2, 0));
    assert_eq!(run(&[T1, Loop, T1, Loop]), (4, 2));
    assert_eq!(run(&[T1, T1, T0]), (3, 0));
    assert_eq!(run(&[T1, T0, T1, T1, T1]), (5, 3));
    // After the highest value the hotness goes on at 32,768, a power of 2: the choice asks again.
    let max = crate::tier::HOTNESS_MAX;
    assert_eq!((max, max / 2 + 1), (65_535, 1 << 15));
    for (samples, hotness) in [
        (65_535, max),
        (65_536, 1 << 15),
        (65_537, (1 << 15) + 1),
        (65_536 + (1 << 15), 1 << 15),
    ] {
        assert_eq!(run(Box::leak(vec![T1; samples].into())), (hotness, 255));
        assert_eq!(run(Box::leak(vec![Loop; samples].into())), (hotness, 0));
    }
}

// ---- the looks of a server (`TierCx::runs_on`) -------------------------------------------------

thread_local! {
    /// The function that the hook wants code for, and the runs that it asks for.
    static WANTED: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    /// The answers.
    static ANSWERS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}

static RUNS_ON: TierHooks = TierHooks {
    on_hot: |cx, f, reason| {
        let (id, runs) = WANTED.get();
        if f.function_id() == id && reason != HotReason::VectorMade {
            let yes = cx.runs_on(f, runs);
            ANSWERS.with(|a| a.borrow_mut().push(yes));
        }
    },
    on_osr: no_osr,
    on_invalidate: no_invalidate,
};

/// Runs `test` for each dispatch with an isolate that ran [`program`], where each function has a vector
/// and the hook wants code for `id` after `runs` runs.
fn looks(id: u32, runs: u32, test: fn(&mut Isolate)) {
    if !jit_runs() {
        return;
    }
    for d in Dispatch::ALL {
        let c = IsolateConfig {
            feedback_threshold: 1,
            ..config(*d, false)
        };
        on_big_stack(move || {
            let exec = ExecOptions::jit().tier_hooks(&RUNS_ON, TierStart::Sampled);
            let mut iso = loaded(c, exec);
            for name in ["f", "g", "h"] {
                call(&mut iso, name, None);
            }
            WANTED.set((id, runs));
            test(&mut iso);
        });
    }
}

/// The answers since the last call.
fn answers() -> Vec<bool> {
    ANSWERS.with(RefCell::take)
}

/// A call of `f` with 1 unit left: the sample of the call makes the function wait, and the poll of its
/// first pass takes the look. The other 2 passes are in the look.
fn look_at_f(iso: &mut Isolate) {
    call(iso, "f", Some(1));
    assert_eq!(answers(), [false, false]);
    assert_eq!(word(iso, 1).state(), TierState::Waiting);
}

/// A host that names no end of a request gets a yes at once, also after checkpoints.
#[test]
fn a_host_with_no_requests_has_no_look() {
    looks(1, 1_000_000, |iso| {
        for _ in 0..3 {
            iso.perform_microtask_checkpoint().expect("no throw");
            call(iso, "f", Some(1));
            assert!(iso.cx.budget > 9_000);
            assert_eq!(answers(), [true, true]);
            assert_eq!(word(iso, 1).state(), TierState::Idle);
        }
    });
}

/// In a look each call of the function and each pass of its loop is 1 run, no unit of another
/// function is, and the hotness does not change.
#[test]
fn a_look_counts_each_unit_of_the_function_once() {
    // `f` has 4 units: its call and 3 passes. The look has 2 of the first call.
    looks(1, 2 + 4 + 4, |iso| {
        iso.request_ended();
        look_at_f(iso);
        let hotness = word(iso, 1).hotness();
        call(iso, "f", None);
        call(iso, "g", None);
        assert_eq!(answers(), []);
        call(iso, "f", None);
        assert_eq!(answers(), [true]);
        assert_eq!(word(iso, 1).hotness(), hotness);
        // The look is over: a full period, whose first poll is no sample.
        call(iso, "f", None);
        assert!(iso.cx.budget > 9_000);
        assert_eq!((answers(), word(iso, 1).hotness()), (vec![], hotness));
        call(iso, "f", Some(1));
        assert_eq!(word(iso, 1).hotness(), hotness + 2);
    });
    // `h`, called in `g`: the poll at the call takes the look, then 1 run for each call of `g`.
    looks(3, 3, |iso| {
        iso.request_ended();
        call(iso, "g", Some(1));
        assert_eq!(answers(), [false]);
        iso.request_ended();
        call(iso, "g", Some(1));
        assert_eq!(answers(), [false]);
        for want in [vec![], vec![], vec![true], vec![]] {
            call(iso, "g", None);
            assert_eq!(answers(), want);
        }
    });
    // `h`, called from Rust.
    looks(3, 3, |iso| {
        iso.request_ended();
        call(iso, "h", Some(0));
        assert_eq!(answers(), [false]);
        iso.request_ended();
        call(iso, "h", Some(0));
        assert_eq!(answers(), [false]);
        for want in [vec![], vec![], vec![true], vec![]] {
            call(iso, "h", None);
            assert_eq!(answers(), want);
        }
    });
    // The same with a unit of the library before each call. That unit polls, and not the call.
    looks(3, 3, |iso| {
        iso.request_ended();
        call(iso, "h", Some(0));
        call(iso, "h", None);
        assert_eq!(answers(), [false]);
        iso.request_ended();
        call(iso, "h", None);
        iso.request_ended();
        iso.rt.look.period(80_000);
        iso.request_ended();
        call(iso, "h", Some(0));
        assert_eq!(answers(), [false]);
        for want in [vec![], vec![], vec![true]] {
            iso.with_cx(|cx| cx.poll_interrupt()).expect("no throw");
            assert_eq!(iso.cx.budget, 1);
            call(iso, "h", None);
            assert_eq!(answers(), want);
        }
    });
}

/// The unit after the poll of a period looks for a function that waits. For another one it is no sample.
#[test]
fn the_start_of_a_look_adds_to_no_hotness() {
    looks(1, 3, |iso| {
        iso.request_ended();
        look_at_f(iso);
        call(iso, "f", None);
        assert_eq!(answers(), [true]);
        call(iso, "f", None);
        let hotness = word(iso, 3).hotness();
        // The poll is at the last pass of `f`.
        call(iso, "f", Some(4));
        assert_eq!((iso.cx.budget, answers()), (1, vec![false]));
        WANTED.set((3, 3));
        call(iso, "h", None);
        assert_eq!((word(iso, 3).hotness(), answers()), (hotness, vec![]));
    });
}

/// The end of the request ends the look with no, and the next one comes some periods later.
#[test]
fn a_look_ends_with_its_request() {
    looks(1, 3, |iso| {
        iso.request_ended();
        look_at_f(iso);
        iso.request_ended();
        call(iso, "f", None);
        assert!(iso.cx.budget > 9_000);
        assert_eq!(answers(), []);
        // The pause: 80,000 units, 1 period of them has begun. A poll in each of these periods, with a
        // full budget after it. In each of them a request ends.
        for _ in 0..7 {
            iso.request_ended();
            call(iso, "f", Some(1));
            assert!(iso.cx.budget > 9_000);
        }
        assert_eq!(answers(), [false; 14]);
        iso.request_ended();
        call(iso, "f", Some(1));
        assert_eq!(answers(), [false, false]);
        call(iso, "f", None);
        assert_eq!(answers(), [true]);
        call(iso, "f", None);
        // The request ends right after the poll that takes the look, so the look counts nothing. The next
        // one comes with no pause.
        call(iso, "f", Some(4));
        assert_eq!(answers(), [false]);
        iso.request_ended();
        call(iso, "f", None);
        assert!(iso.cx.budget > 9_000);
        assert_eq!(answers(), []);
        look_at_f(iso);
        call(iso, "f", None);
        assert_eq!(answers(), [true]);
    });
}

/// `n` calls of `g`, each 2 units: its call and that of `h`.
fn calls_of_g(iso: &mut Isolate, n: usize) {
    for _ in 0..n {
        call(iso, "g", None);
    }
}

/// After 1,000 units with no end of a request the next run is enough. After 2,000 with no run the look
/// ends, also in a request that never does.
#[test]
fn long_work_needs_no_more_runs() {
    looks(1, 1_000_000, |iso| {
        iso.request_ended();
        look_at_f(iso);
        calls_of_g(iso, 450);
        call(iso, "f", None);
        assert_eq!(answers(), []);
        calls_of_g(iso, 50);
        call(iso, "f", None);
        assert_eq!(answers(), [true]);
    });
    looks(1, 1_000_000, |iso| {
        iso.request_ended();
        look_at_f(iso);
        calls_of_g(iso, 1_001);
        assert!(iso.cx.budget > 9_000);
        call(iso, "f", None);
        assert_eq!(answers(), []);
    });
}

/// The poll of a period opens a look, and the next unit is work of the library: no function takes the look,
/// and it costs no later sample. The call with the last unit of the period samples its callee as ever.
#[test]
fn a_look_that_nobody_takes_costs_no_sample() {
    looks(1, 3, |iso| {
        iso.request_ended();
        look_at_f(iso);
        iso.request_ended();
        call(iso, "f", Some(1));
        iso.rt.look.period(80_000);
        for name in ["h", "g"] {
            iso.request_ended();
            iso.cx.budget = 1;
            for want in [1..2, 9_000..11_000] {
                iso.with_cx(|cx| cx.poll_interrupt()).expect("no throw");
                assert!(want.contains(&iso.cx.budget), "{name}");
            }
            let hotness = word(iso, 3).hotness();
            // `h`, called from Rust, and by `g` with the last unit after the one of `g`.
            call(iso, name, Some(if name == "h" { 1 } else { 2 }));
            assert_eq!(word(iso, 3).hotness(), hotness + 1, "{name}");
        }
    });
}

/// More than 1 whole period with no end of a request: yes at once, with no look. The units count, not the
/// polls: the periods are short near a GC.
#[test]
fn long_work_needs_no_look() {
    looks(1, 1_000_000, |iso| {
        iso.request_ended();
        look_at_f(iso);
        // The pause after this look goes on to the end of the test, so no other look comes.
        iso.request_ended();
        call(iso, "f", Some(1));
        assert_eq!(answers(), []);
        for short in [0, 90] {
            iso.request_ended();
            for _ in 0..short {
                iso.rt.look.period(100);
            }
            // The sample of the call, and the one of the poll, where the next period begins.
            for want in [[false, false], [false, true], [true, true]] {
                call(iso, "f", Some(1));
                assert!(iso.cx.budget > 9_000);
                assert_eq!(answers(), want, "{short}");
            }
        }
        // The pause is over, but a function has its yes in long work, so none takes a look.
        iso.rt.look.period(80_000);
        call(iso, "f", Some(1));
        assert!(iso.cx.budget > 9_000);
        assert_eq!(answers(), [true, true]);
    });
}

/// Units of the library are no runs, and about 1,000 of them end the look.
#[test]
fn library_work_does_not_count_in_a_look() {
    looks(1, 3, |iso| {
        iso.request_ended();
        look_at_f(iso);
        let poll = |iso: &mut Isolate, n: usize| {
            iso.with_cx(|cx| (0..n).try_for_each(|_| cx.poll_interrupt()))
                .expect("no throw");
        };
        poll(iso, 1_000);
        assert!(iso.cx.budget <= 1);
        assert_eq!(answers(), []);
        call(iso, "f", None);
        assert_eq!(answers(), [true]);
        call(iso, "f", None);
        look_at_f(iso);
        poll(iso, 1_100);
        assert!(iso.cx.budget > 9_000);
        call(iso, "f", None);
        assert_eq!(answers(), []);
    });
}

/// The table of the slot operands against the operands of each opcode: the last one that names a slot.
#[test]
fn the_slot_operand_is_the_last_slot_of_the_opcode() {
    use ep9_bytecode::{OPCODE_COUNT, OPCODES, OperandParam};
    let mut with = 0;
    for (op, info) in OPCODES.iter().enumerate() {
        let operands = info.operands.iter().enumerate();
        let last = operands.rev().find_map(|(i, o)| match o.param {
            OperandParam::Slot(kind) => Some((i as u8, kind)),
            _ => None,
        });
        assert_eq!(crate::tier::SLOT_OPERAND[op], last, "{op:#x}");
        with += usize::from(last.is_some());
    }
    assert!(with > 20 && with < OPCODE_COUNT, "{with}");
}

/// New code outside the ranges of the loaded units goes into the registry alone, and the ranges are there
/// when somebody asks. Code between them, and code over one of them, finds them all.
#[test]
fn a_registration_outside_the_units_does_not_wait_for_them() {
    use crate::dispatch::{RangeRegistry, RegistryError};
    let entry = |start, len| CodeEntry {
        start,
        len,
        kind: DispatchKind::Interp,
        function: 0,
    };
    let unit = || {
        let mut r = RangeRegistry::new();
        r.register_unit([entry(1000, 10), entry(1020, 10), entry(1010, 5)].into_iter());
        assert_eq!(r.waiting(), 3);
        r
    };
    // On both sides, and next to a range.
    let mut r = unit();
    for (n, start) in [100, 990, 1030, 5000].into_iter().enumerate() {
        assert_eq!(r.register(entry(start, 10)), Ok(()));
        assert_eq!((r.waiting(), n), (3, n));
    }
    // An error that needs no unit.
    assert_eq!(
        r.register(entry(5005, 10)),
        Err(RegistryError::Overlap(5000))
    );
    assert_eq!(r.register(entry(9000, 0)), Err(RegistryError::Empty));
    assert_eq!(r.waiting(), 3);
    let start = |r: &RangeRegistry, pc| r.lookup(pc).map(|e| e.start);
    assert_eq!(
        [995, 1005, 1012, 1016, 1029, 1030].map(|pc| start(&r, pc)),
        [
            Some(990),
            Some(1000),
            Some(1010),
            None,
            Some(1020),
            Some(1030)
        ]
    );
    assert_eq!((r.waiting(), r.len()), (0, 7));
    // Between the ranges, over one, and over all of them.
    for (code, want) in [
        (entry(1015, 5), Ok(())),
        (entry(1025, 10), Err(RegistryError::Overlap(1020))),
        (entry(995, 10), Err(RegistryError::Overlap(1000))),
        (entry(900, 500), Err(RegistryError::Overlap(1020))),
    ] {
        let mut r = unit();
        assert_eq!(r.register(code), want, "{code:?}");
        assert_eq!((r.waiting(), r.len()), (0, 3 + usize::from(want.is_ok())));
    }
    // A second unit makes the span larger; after an answer a new unit starts a new one.
    let mut r = unit();
    r.register_unit([entry(3000, 10)].into_iter());
    assert_eq!(r.register(entry(2000, 10)), Ok(()));
    assert_eq!(r.waiting(), 0);
    r.register_unit([entry(8000, 10)].into_iter());
    assert_eq!(r.register(entry(4000, 10)), Ok(()));
    assert_eq!((r.waiting(), r.len()), (1, 7));
}
