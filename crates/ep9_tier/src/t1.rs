//! The T1 hook tables and the library `on_hot` (the T1 S4 design, section 12: "the TierHooks
//! table: on_hot = request -> translate -> finalize_jit -> publish"; H38 D6, D8, R10, R14).
//! `crate::exec_options` installs one of the 2 tables.
//!
//! ```text
//! on_hot (SAMPLED: LoopPoll and CallPoll only, H38 D8; FORCED: every offer)
//!   offer: skip a function that is not Idle (installed or refused) or has no vector (R10)
//!   compile:
//!     CompileRequest (Control::Nested, DataReg::Vector) -> ep9_baseline::translate   refusal 1-7
//!     Held::take                                                                     8 STATE
//!       unwind rows -> UnwindSpec                                                    11 WRITE
//!       space.reserve                                                                9 SPACE
//!       finalize_jit at the reserved address                                         10 FINALIZE
//!       write + close, register_unwind                                               11 WRITE
//!       publish (D6: registry, profiler no-op, slot last)                            12 PUBLISH
//!     held.put_back (on every path after the take)
//!   Ok: COMPILED + 1     Err(cause): TierCx::refuse(f, cause), REFUSED[cause] + 1
//! ```
//!
//! This module has no panic of its own: a release build aborts on a panic (H23), and a debug
//! build would leak the tier state (`Held`). Every failure it sees is a refusal with a cause;
//! the function runs in T0. The callees still assert facts of the translator and of the D6
//! order: on Windows, `UnwindInfoBuilder` asserts the prolog order and the alloc size; the
//! publish sink (`vm.rs`) asserts the D6 order, and a `Held` deref asserts a held state. The
//! translator of today meets each one (a fixed prolog; `publish` keeps the D6 order).

use core::sync::atomic::Ordering;

use ep9_baseline::ops::{UnwindReg, UnwindRow};
use ep9_baseline::{
    Arch, CompileRequest, Control, DataReg, RtEntries, TestControls, Translation, ValueBits,
    VmLayout, translate,
};
use ep9_masm::{JitEnv, finalize_jit};
use ep9_vm::Value;
use ep9_vm::layout;
use ep9_vm::tier::{FunctionRef, HotReason, TierCx, TierHooks, TierState};

use crate::exec::{CAUSES, COMPILED, REFUSED};
use crate::space::{Closed, UnwindSpec};
use crate::vm::{Held, publish};

/// The target of the code.
#[cfg(target_arch = "aarch64")]
const HOST: Arch = Arch::A64;
/// The target of the code.
#[cfg(target_arch = "x86_64")]
const HOST: Arch = Arch::X64;

/// Refusal: `Held::take` failed (no code chunk: the process code range is full, or the slot
/// holds the state of another tier manager).
pub(crate) const CAUSE_STATE: u8 = ep9_baseline::Refusal::LAST_CAUSE + 1;
/// Refusal: the code space of the isolate is full (`CodeSpace::reserve`, H38-Q4).
pub(crate) const CAUSE_SPACE: u8 = CAUSE_STATE + 1;
/// Refusal: `finalize_jit` failed.
pub(crate) const CAUSE_FINALIZE: u8 = CAUSE_SPACE + 1;
/// Refusal: the unwind rows have no host form, or the write, the close or the unwind
/// registration failed.
pub(crate) const CAUSE_WRITE: u8 = CAUSE_FINALIZE + 1;
/// Refusal: the publish failed (the VM refused the registry step).
pub(crate) const CAUSE_PUBLISH: u8 = CAUSE_WRITE + 1;

const _: () =
    assert!((CAUSE_PUBLISH as usize) < CAUSES && CAUSE_PUBLISH <= ep9_vm::tier::CAUSE_MAX);

/// The table of `--tier=baseline` (`TierStart::Sampled`).
pub(crate) static SAMPLED: TierHooks = TierHooks {
    on_hot: on_hot_sampled,
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// The table of `--force-tier=baseline` (`TierStart::FirstEntry`).
pub(crate) static FORCED: TierHooks = TierHooks {
    on_hot: on_hot_forced,
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// H38 D8: a function with a vector that runs at a budget poll is hot.
fn on_hot_sampled(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason) {
    if matches!(reason, HotReason::LoopPoll | HotReason::CallPoll) {
        offer(cx, f);
    }
}

/// The forced tier: every offer (the vector at the first call, the first entry).
fn on_hot_forced(cx: &mut TierCx<'_>, f: FunctionRef<'_>, _: HotReason) {
    offer(cx, f);
}

/// One compile per function: an installed or refused function stays as it is, and a function
/// with no vector waits for the offer of its vector (H38 R10).
fn offer(cx: &mut TierCx<'_>, f: FunctionRef<'_>) {
    if f.tier().state() != TierState::Idle || !f.has_vector() {
        return;
    }
    match compile(cx, f, layout(), false) {
        Ok(()) => {
            COMPILED.fetch_add(1, Ordering::Relaxed);
        }
        Err(cause) => {
            cx.refuse(f, cause);
            if let Some(n) = REFUSED.get(usize::from(cause)) {
                n.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Translates `f` with the VM facts `layout` and publishes its code: `Ok` when calls of `f`
/// enter the code, else the refusal cause. The one place that builds the `CompileRequest`.
pub(crate) fn compile(
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    layout: VmLayout,
    count: bool,
) -> Result<(), u8> {
    let req = CompileRequest {
        bytecode: f.bytecode(),
        handlers: f.handlers(),
        register_count: f.register_count(),
        parameter_count: f.parameter_count(),
        flags: f.flags(),
        has_vector: f.has_vector(),
        debug: false,
        arch: HOST,
        control: Control::Nested,
        data: DataReg::Vector,
        count,
        layout,
        tests: TestControls { leave_at: None },
    };
    let t = translate(&req).map_err(|e| e.cause())?;
    let mut held = Held::take(cx).map_err(|_| CAUSE_STATE)?;
    let r = place(&mut held, cx, f, &t);
    held.put_back(cx);
    r
}

/// Places the code of `t` in the space of `held` and publishes it for `f` (the D6 order).
fn place(
    held: &mut Held,
    cx: &mut TierCx<'_>,
    f: FunctionRef<'_>,
    t: &Translation,
) -> Result<(), u8> {
    let spec = unwind_spec(&t.unwind).ok_or(CAUSE_WRITE)?;
    let reserved = held
        .space()
        .reserve(t.desc.text.len(), spec)
        .map_err(|_| CAUSE_SPACE)?;
    let env = Env {
        at: reserved.addr() as u64,
    };
    let code = finalize_jit(&t.desc, &env).map_err(|_| CAUSE_FINALIZE)?;
    let unwound = reserved
        .write(&code.text)
        .and_then(Closed::register_unwind)
        .map_err(|_| CAUSE_WRITE)?;
    // SAFETY: the translator's code has the NativeEntry ABI and runs the bytecode of `f`
    // (`req.bytecode` is `f.bytecode()`; every instruction goes through its template, a table
    // entry or the leave to T0) and follows the RuntimeTable rules (each table call passes its
    // own cx, frame and offset; no Value in a caller-saved register across a call, H38 R2). It
    // was finalized at the address the space reserved for it. Its space is in the isolate's
    // tier state, which `compile` puts back into the slot after this call, so the code stays
    // mapped and unchanged while the isolate lives (a put back into a full slot leaks the
    // state, so the space is never freed then either).
    let published = unsafe { publish(unwound, cx, f, "ep9 t1", |_, _| {}) };
    held.count(&published);
    published.map(|_| ()).map_err(|_| CAUSE_PUBLISH)
}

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
        cx_tier_ops: layout::CX_TIER_OPS as u32,
        fp_function_info: layout::FP_FUNCTION_INFO as i32,
        fp_callee: layout::FP_CALLEE as i32,
        fp_new_target: layout::FP_NEW_TARGET as i32,
        header_words: layout::FRAME_HEADER_WORDS as u32,
        fi_vector: layout::FI_VECTOR as u32,
        fi_code: layout::FI_CODE as u32,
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
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: layout::HOLE,
            int32_tag: Value::int32(0).to_bits(),
        },
    }
}

/// The JIT env of T1 code: the table slot of entry i is `CX_RT_INLINE + 8i` (K4).
struct Env {
    at: u64,
}

impl JitEnv for Env {
    fn code_address(&self) -> u64 {
        self.at
    }
    fn stub(&self, _: u32) -> Option<u64> {
        None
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
    fn root_slot(&self, _: u32) -> Option<i64> {
        None
    }
    fn deopt_entry(&self) -> u64 {
        0
    }
    fn heap_const(&self, _: u32) -> Option<u64> {
        None
    }
}

/// The unwind info of the T1 record rows, in the host form; `None` if a row has no host form.
fn unwind_spec(rows: &[UnwindRow]) -> Option<UnwindSpec> {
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
                UnwindRow::Push { .. } | UnwindRow::Alloc { .. } => continue,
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
                UnwindRow::Push { .. } | UnwindRow::Alloc { .. } => {}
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
        let mut b = UnwindInfoBuilder::new();
        for row in rows {
            match *row {
                UnwindRow::Push { at, reg: r } => {
                    let n = match r {
                        UnwindReg::Rbp => reg::RBP,
                        UnwindReg::R13 => reg::R13,
                        UnwindReg::R14 => reg::R14,
                        UnwindReg::R15 => reg::R15,
                        _ => return None,
                    };
                    b.push_nonvol(u8::try_from(at).ok()?, n);
                }
                UnwindRow::Alloc { at, size } => {
                    b.alloc(u8::try_from(at).ok()?, size);
                }
                _ => {}
            }
        }
        // SAFETY: the codes follow the prolog of the enter seam (push rbp, mov rbp rsp, 3
        // pushes, sub rsp 8); the epilogue has the form the Win64 unwinder reads from the bytes.
        Some(unsafe { UnwindSpec::win64(b.encode()) })
    }
}

#[cfg(test)]
mod tests {
    //! The library hook in isolates (G-T: each body runs on a worker thread with a 512 MiB
    //! stack and a 60 s guard). The counts are process totals, so a test that reads them
    //! holds `LOCK` (only the tests of this module and of `exec` run in this binary, and only
    //! this module runs hooks).

    use super::*;
    use crate::exec::{TierFlags, exec_options, report};
    use ep9_vm::tier::TierStart;
    use ep9_vm::{ExecOptions, Isolate, IsolateConfig, Preset};
    use std::sync::Mutex;

    static LOCK: Mutex<()> = Mutex::new(());

    const FORCE: TierFlags = TierFlags {
        t1: false,
        force: true,
    };
    const PLAIN: TierFlags = TierFlags {
        t1: true,
        force: false,
    };

    /// Runs `f` on a thread with a 512 MiB stack; fails the test if it has no result after
    /// 60 s. A hung thread ends with the test process. A panic in the worker drops the
    /// sender, so the wait ends at once.
    fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(512 << 20)
            .spawn(move || {
                let _ = tx.send(f());
            })
            .unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("time guard: no result after 60 s ({e})"))
    }

    /// Runs `src` as a script in a new isolate with `exec`: its completion value as an int32,
    /// or the message of the uncaught exception.
    fn run(exec: ExecOptions, src: &str) -> Result<Option<i32>, String> {
        let mut iso = Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate");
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
    ];

    /// Each script gives its T0 result under the forced tier, and each one gets T1 code (its
    /// own compiled count goes up), so no script passes in T0 alone.
    #[test]
    fn forced_tier_gives_the_t0_results() {
        let _l = lock();
        for src in SCRIPTS {
            let before = report().compiled;
            let (want, got) = t0_and(FORCE, src);
            let after = report().compiled;
            assert!(matches!(want, Ok(Some(_))), "{src}: T0 gives {want:?}");
            assert_eq!(got, want, "{src}: the forced tier against T0");
            assert!(
                after > before,
                "{src}: the forced tier compiled nothing ({before} -> {after})"
            );
        }
    }

    /// The test table: the private `compile` with an int32 tag with bit 1 set, so code made by
    /// it gives 7 for `LdaSmi 5`.
    static TAGGED: TierHooks = TierHooks {
        on_hot: |cx, f, _| {
            if f.tier().state() != TierState::Idle || !f.has_vector() {
                return;
            }
            let mut lay = layout();
            lay.values.int32_tag |= 2;
            if let Err(cause) = compile(cx, f, lay, false) {
                cx.refuse(f, cause);
            }
        },
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };

    #[test]
    fn the_library_code_runs() {
        let _l = lock();
        let src = "function five() { return 5; }
                   let r = 0; for (let k = 0; k < 3; k++) r = r * 10 + five(); r;";
        let (t0, forced) = t0_and(FORCE, src);
        assert_eq!(t0, Ok(Some(555)));
        assert_eq!(forced, Ok(Some(555)));
        // The negative control: the first call is the offer (T0), the next 2 run the code of
        // `compile`.
        let exec = ExecOptions::jit().tier_hooks(&TAGGED, TierStart::FirstEntry);
        let tagged = guarded(move || run(exec, src));
        assert_eq!(tagged, Ok(Some(577)));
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
    fn a_refusal_is_counted_by_cause() {
        let _l = lock();
        let src = "function* g() { yield 1; yield 2; }
                   let r = 0; for (let k = 0; k < 3; k++) { for (const v of g()) r = r + v; } r;";
        let cause = usize::from(ep9_baseline::Refusal::Generator.cause());
        assert_eq!(cause, 2);
        let before = report().refused[cause];
        let (want, got) = t0_and(FORCE, src);
        let after = report().refused[cause];
        assert_eq!(want, Ok(Some(9)));
        assert_eq!(got, want);
        assert!(
            after > before,
            "no refusal with cause {cause} ({before} -> {after})"
        );
    }

    #[test]
    fn a_full_space_refuses_and_runs_t0() {
        let _l = lock();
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
        let cause = usize::from(CAUSE_SPACE);
        let before = report();
        let (want, got) = t0_and(FORCE, &src);
        let after = report();
        assert!(matches!(want, Ok(Some(_))), "T0 gives {want:?}");
        assert_eq!(got, want);
        assert!(
            after.refused[cause] > before.refused[cause],
            "no refusal with cause {cause} (space full): {before} -> {after}"
        );
        assert!(after.compiled > before.compiled, "{before} -> {after}");
    }
}
