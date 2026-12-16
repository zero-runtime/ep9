//! The T1 hook of the translator run tests (`tests/t1_run.rs`; the T1 S4 design section 18 row
//! 4): at each offer under `TierStart::FirstEntry` it fills a `CompileRequest` from the
//! `FunctionRef` and `ep9_vm::layout`, translates it with `ep9_baseline`, finalizes the text
//! with `finalize_jit` at the address that the code space reserved, maps the unwind rows to the
//! host unwind form, and publishes it through `ep9_tier::publish` (the D6 order). A refusal
//! goes to `TierCx::refuse` with its cause. The hook is test code: the library `on_hot` and the
//! `--force-tier=baseline` flag come with a later PR.
//!
//! The plan of a thread says which function ids to compile, and the test controls: the R1
//! leave offset and a VM layout change (the negative control: code made with another int32 tag
//! gives another result, so a result shows which tier ran).

use std::cell::RefCell;

use ep9_baseline::ops::{UnwindReg, UnwindRow};
use ep9_baseline::{
    Arch, CompileRequest, Control, DataReg, RtEntries, TestControls, ValueBits, VmLayout, translate,
};
use ep9_masm::{JitEnv, finalize_jit};
use ep9_tier::{Held, UnwindSpec};
use ep9_vm::layout as l;
use ep9_vm::tier::{FunctionRef, HotReason, TierCx, TierHooks, TierStart, TierState};
use ep9_vm::{ExecOptions, Isolate, IsolateConfig, Value};

/// The host target.
#[cfg(target_arch = "aarch64")]
pub const HOST: Arch = Arch::A64;
/// The host target.
#[cfg(target_arch = "x86_64")]
pub const HOST: Arch = Arch::X64;

/// What the hook compiles on this thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct Plan {
    /// Compile only this function id (`None`: every function).
    pub only: Option<u32>,
    /// Rule R1: leave for T0 at this bytecode offset of the compiled functions.
    pub leave_at: Option<u32>,
    /// The negative control: an int32 tag with these low bits set (0: the real layout).
    pub tag_bits: u32,
}

/// One offer the hook took.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The function id in its unit.
    pub function_id: u32,
    /// The bytecode length of the function.
    pub len: u32,
    /// The code range, or the refusal, or the publish error.
    pub result: Result<core::ops::Range<usize>, String>,
}

thread_local! {
    static PLAN: RefCell<Option<Plan>> = const { RefCell::new(None) };
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
}

/// Sets the plan of this thread (`None`: the hook does nothing).
pub fn plan(p: Option<Plan>) {
    PLAN.with(|x| *x.borrow_mut() = p);
    SEEN.with(|s| s.borrow_mut().clear());
}

/// What the hook did on this thread since the last [`plan`].
pub fn seen() -> Vec<Seen> {
    SEEN.with(|s| s.borrow().clone())
}

/// The hook table.
pub static HOOKS: TierHooks = TierHooks {
    on_hot,
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// The VM layout of this build (the facts the translator bakes in).
pub fn layout() -> VmLayout {
    let rt = |off: usize| (off / 8) as u32;
    VmLayout {
        cx_budget: l::CX_BUDGET as u32,
        cx_native_limit: l::CX_NATIVE_LIMIT as u32,
        cx_out_fp: l::CX_OUT_FP as u32,
        cx_out_pc: l::CX_OUT_PC as u32,
        cx_out_acc: l::CX_OUT_ACC as u32,
        cx_unit_data: l::CX_UNIT_DATA as u32,
        cx_table: l::CX_TABLE as u32,
        cx_tier_ops: l::CX_TIER_OPS as u32,
        fp_function_info: l::FP_FUNCTION_INFO as i32,
        fp_callee: l::FP_CALLEE as i32,
        fp_new_target: l::FP_NEW_TARGET as i32,
        fp_caller_fp: l::FP_CALLER_FP as i32,
        fp_return_pc: l::FP_RETURN_PC as i32,
        header_words: l::FRAME_HEADER_WORDS as u32,
        fi_vector: l::FI_VECTOR as u32,
        fi_code: l::FI_CODE as u32,
        native_word_offset: l::NATIVE_WORD_OFFSET,
        rt: RtEntries {
            poll: rt(l::RT_POLL),
            call_any: rt(l::RT_CALL_ANY),
            stack_overflow: rt(l::RT_STACK_OVERFLOW),
            throw: rt(l::RT_THROW),
            unwind: rt(l::RT_UNWIND),
            step1: rt(l::RT_STEP1),
            run_t0: rt(l::RT_RUN_T0),
            record_call: rt(l::RT_RECORD_CALL),
            poll_loop: rt(l::RT_POLL_LOOP),
            family_number: rt(l::RT_FAMILY_NUMBER),
            family_access: rt(l::RT_FAMILY_ACCESS),
            construct: rt(l::RT_CONSTRUCT),
            unwind_frame: rt(l::RT_UNWIND_FRAME),
            call_push: rt(l::RT_CALL_PUSH),
        },
        values: ValueBits {
            undefined: Value::UNDEFINED.to_bits(),
            null: Value::NULL.to_bits(),
            true_: Value::TRUE.to_bits(),
            false_: Value::FALSE.to_bits(),
            hole: l::HOLE,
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
        ((id as usize) < l::RT_INLINE_CAP).then(|| (l::CX_RT_INLINE + 8 * id as usize) as i64)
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

/// The unwind info of the T1 record rows, in the host form.
pub fn unwind_spec(rows: &[UnwindRow]) -> UnwindSpec {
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
        unsafe { UnwindSpec::cfi(p) }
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
                        other => panic!("no Win64 push of {other:?}"),
                    };
                    b.push_nonvol(u8::try_from(at).expect("a short prolog"), n);
                }
                UnwindRow::Alloc { at, size } => {
                    b.alloc(u8::try_from(at).expect("a short prolog"), size);
                }
                _ => {}
            }
        }
        // SAFETY: the codes follow the prolog of the enter seam (push rbp, mov rbp rsp, 3
        // pushes, sub rsp 8); the epilogue has the form the Win64 unwinder reads from the bytes.
        unsafe { UnwindSpec::win64(b.encode()) }
    }
}

fn on_hot(cx: &mut TierCx<'_>, f: FunctionRef<'_>, _: HotReason) {
    let Some(plan) = PLAN.with(|p| *p.borrow()) else {
        return;
    };
    // One compile per function: an installed or refused function stays as it is, and a
    // function with no vector waits for the offer of its vector.
    if plan.only.is_some_and(|id| id != f.function_id())
        || f.tier().state() != TierState::Idle
        || !f.has_vector()
    {
        return;
    }
    let mut lay = layout();
    lay.values.int32_tag |= u64::from(plan.tag_bits);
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
        count: true,
        layout: lay,
        tests: TestControls {
            leave_at: plan.leave_at,
        },
    };
    let result = match translate(&req) {
        Err(e) => {
            cx.refuse(f, e.cause());
            Err(format!("refused {e:?}"))
        }
        Ok(t) => {
            let mut held = Held::take(cx).expect("the tier state");
            let unwound = {
                let r = held
                    .space()
                    .reserve(t.desc.text.len(), unwind_spec(&t.unwind))
                    .expect("reserve");
                let code = finalize_jit(
                    &t.desc,
                    &Env {
                        at: r.addr() as u64,
                    },
                )
                .expect("finalize_jit");
                r.write(&code.text)
                    .expect("write and close")
                    .register_unwind()
                    .expect("register the unwind info")
            };
            // SAFETY: the translator's code has the NativeEntry ABI, runs the bytecode of `f`
            // (every instruction through its template, a table entry or the leave to T0) and
            // follows the RuntimeTable rules (each table call passes its own cx, frame and
            // offset; no Value in a caller-saved register across a call, H38 R2). Its space is
            // in the isolate's tier state, which goes back into the slot below.
            let r = unsafe { ep9_tier::publish(unwound, cx, f, "ep9 t1", |_, _| {}) };
            held.count(&r);
            let out = r.map(|p| p.range()).map_err(|e| format!("{e:?}"));
            held.put_back(cx);
            out
        }
    };
    SEEN.with(|s| {
        s.borrow_mut().push(Seen {
            function_id: f.function_id(),
            len: f.bytecode().len() as u32,
            result,
        })
    });
}

/// An isolate with the jit preset and [`HOOKS`] under `TierStart::FirstEntry` (each function
/// has a vector at its first call, and the hook sees that call).
pub fn isolate() -> Isolate {
    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
    Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate")
}

/// An isolate with no hook: T0 only.
pub fn t0_isolate() -> Isolate {
    Isolate::new_with(IsolateConfig::default(), ExecOptions::jit()).expect("an isolate")
}

/// Runs `src` as a script: its completion value as an int32, or the message of the uncaught
/// exception.
pub fn run(iso: &mut Isolate, src: &str) -> Result<Option<i32>, String> {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
        .map_err(|e| e.message)
}
