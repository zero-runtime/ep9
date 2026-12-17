//! Tests of T1 stage S4b PR 4a (the S4 design §4, §5, §10, §11 row 5): the RuntimeTable
//! entries 14-19 (`layout::RuntimeTableTail`), the step entry (`interp::step_one`), and the
//! `tier-stats` count. Every test name starts with `t1_step_`.
//!
//! The T1 code of these tests is Rust with the [`NativeEntry`](crate::layout::NativeEntry)
//! ABI ([`emulate`]): it runs the bytecode of its frame one instruction at a time through the
//! entries of the inline table copy in the Cx (`layout::CX_RT_INLINE`), as form N code does:
//!
//! ```text
//! for each instruction at `off`:
//!   a call (FormN)  record_call(off, slot) == TRUE; acc = call_any(off, acc)
//!                   0: a = unwind(off); return run_t0(off, a)        (the throw seam)
//!                      (a handler below the frame: run_t0 pends it again, 0)
//!   else            r = step1 / family_number / family_access (off, acc)
//!                   r != 0: acc = r, next instruction               (plain)
//!                   0: the state in Cx.out_fp, out_pc, out_acc
//!                      same frame (Stay): continue there            (jump)
//!                      else: return run_t0(off, out_acc)            (the leave seam)
//! ```
//!
//! | Tests | What they show |
//! |---|---|
//! | `t1_step_runs_*` | each mode of the T1 code gives the T0 result (every dispatch, GC stress on and off) for: a loop (plain and jump results), a call that pushes a T0 frame, a throw with the handler in the frame, in the T0 caller, in a T1 caller, and in no frame, a throw that leaves a T1 frame with no handler for a T0 catcher below it, and a `Wide` and an `ExtraWide` instruction; the result kind of each step |
//! | `t1_step_family_*` | in builds with debug assertions, a family entry refuses an opcode of another family (an internal error), also after a prefix; [`family_of`](crate::tier::family_of) names exactly the members of the S4 design §11 row 4c |
//! | `t1_step_sites_*` | `record_call` and `poll_loop` give TRUE at their site and an internal error at another slot |
//! | `t1_step_tier_stats_*` | `Cx.tier_ops[OPS_T0]` counts each T0 instruction with the feature `tier-stats`, and nothing without it; a step counts nothing |
//! | `t1_step_entries_refuse_*` | in builds with debug assertions, entries 14 and 16-20 refuse an `off` inside an instruction (the opcode byte after a prefix) with an internal error |

use core::cell::{Cell, RefCell};

use ep9_bytecode::{FunctionId, HandlerKind, Opcode, OperandKind, Register, VerifiedUnit};

use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::frame::{TRUE, UNDEFINED};
use crate::interp::EXIT_STUB;
use crate::layout::{self, NativeCx, RtFn0, RtFn1};
use crate::native::install_code;
use crate::tests::{Asm, config, isolate, meta, on_big_stack, unit};
use crate::tier::{self, Family};
use crate::unit::FunctionInfo;
use crate::{Dispatch, Exception, Isolate, Value};

// ---- the T1 code ---------------------------------------------------------------------------

/// How the T1 code runs a call with a Call slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Calls {
    /// `step1`, as every other instruction.
    Step,
    /// Form N: `record_call`, then `call_any`.
    FormN,
}

/// What the T1 code does with a step result 0 whose next state is in its own frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Jumps {
    /// Continue there (a jump, or a handler of the frame).
    Stay,
    /// Leave: `run_t0`.
    Leave,
}

/// The modes of the T1 code.
const MODES: [(Calls, Jumps); 4] = [
    (Calls::Step, Jumps::Stay),
    (Calls::Step, Jumps::Leave),
    (Calls::FormN, Jumps::Stay),
    (Calls::FormN, Jumps::Leave),
];

/// The kind of one entry result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Not 0: frame `fp` at the next instruction.
    Plain,
    /// 0, the next state in frame `fp` (a jump or a handler).
    Jump,
    /// 0, the next state in a frame above `fp` (a call pushed it).
    Push,
    /// 0, the `Exit` stub with a value (a return of `fp`).
    Exit,
    /// 0, the `Exit` stub with accumulator 0 (an exception left `fp`).
    Escape,
    /// 0, a frame below `fp` that is not the `Exit` stub (the entry-frame patch prevents it).
    Below,
    /// `call_any` gave a value.
    Call,
    /// `call_any` gave 0.
    CallThrew,
    /// The throw seam: `unwind` found the handler in a frame below `fp`; the value is what
    /// `run_t0` gave (0: it pends the exception again, so the native caller unwinds to that
    /// handler).
    UnwoundBelow(u64),
}

/// The fault that a test puts into the T1 code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    /// Every opcode goes to the Access family entry.
    Family,
    /// `record_call` gets the slot after the site's.
    CallSite,
    /// Before a `JumpLoop`: `poll_loop` with the site's slot (`Some(0)`) or the next one.
    PollSite(u32),
    /// At the first instruction with a prefix: entry `rt` (a `layout::RT_*` offset) with the
    /// offset of its opcode byte (an offset inside the instruction).
    Inside(usize),
}

thread_local! {
    static MODE: Cell<(Calls, Jumps)> = const { Cell::new((Calls::Step, Jumps::Stay)) };
    static FAULT: Cell<Fault> = const { Cell::new(Fault::None) };
    /// (T1 function, opcode, result kind) of each entry call.
    static LOG: RefCell<Vec<(u32, Opcode, Kind)>> = const { RefCell::new(Vec::new()) };
}

/// The word at byte `at` of the Cx of `cx`.
///
/// # Safety
/// `cx` is the NativeCx pointer of a native entry, and `at` a word offset of `Cx`.
unsafe fn cx_word(cx: *mut NativeCx, at: usize) -> usize {
    // SAFETY: caller contract.
    unsafe { cx.cast::<u8>().add(at).cast::<usize>().read() }
}

/// Entry `rt` (a `layout::RT_*` offset) of the inline table copy, as an [`RtFn1`].
///
/// # Safety
/// As [`cx_word`]; the entry at `rt` has the type [`RtFn1`].
unsafe fn rt1(cx: *mut NativeCx, rt: usize) -> RtFn1 {
    // SAFETY: caller contract: the inline copy holds the process table's function pointers.
    unsafe { core::mem::transmute::<usize, RtFn1>(cx_word(cx, layout::CX_RT_INLINE + rt)) }
}

/// Entry `rt` of the inline table copy, as an [`RtFn0`].
///
/// # Safety
/// As [`rt1`], for an [`RtFn0`] entry.
unsafe fn rt0(cx: *mut NativeCx, rt: usize) -> RtFn0 {
    // SAFETY: caller contract.
    unsafe { core::mem::transmute::<usize, RtFn0>(cx_word(cx, layout::CX_RT_INLINE + rt)) }
}

fn log(k: u32, op: Opcode, kind: Kind) {
    LOG.with(|l| l.borrow_mut().push((k, op, kind)));
}

/// True for the opcodes of the `record_call` entry.
fn records_call(op: Opcode) -> bool {
    use Opcode as O;
    matches!(
        op,
        O::CallAnyReceiver
            | O::CallProperty
            | O::CallProperty0
            | O::CallProperty1
            | O::CallProperty2
            | O::CallUndefinedReceiver
            | O::CallUndefinedReceiver0
            | O::CallUndefinedReceiver1
            | O::CallUndefinedReceiver2
            | O::CallWithSpread
    )
}

/// The Slot operand of `insn`.
fn slot_of(insn: &ep9_bytecode::Instruction<'_>) -> u64 {
    let ops = insn.opcode.info().operands;
    let i = ops
        .iter()
        .position(|o| matches!(o.kind, OperandKind::Slot))
        .expect("a Slot operand");
    u64::from(insn.operand(i) as u32)
}

/// The T1 code of function `k` (see the module docs), with the mode in [`MODE`] and the
/// fault in [`FAULT`].
///
/// # Safety
/// The NativeEntry contract: `cx` and the live frame `fp` of a function with bytecode.
unsafe fn emulate(cx: *mut NativeCx, fp: *mut u64, k: u32) -> u64 {
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let (calls, jumps) = MODE.get();
    let fault = FAULT.get();
    // SAFETY: the entries of the inline table copy (`rt` names one of the type), called with
    // this entry's `cx`, its live frame and an offset of its bytecode (caller contract).
    let e1 = |rt: usize, off: u32, v: u64| unsafe { rt1(cx, rt)(cx, fp, off, v) };
    // SAFETY: as above.
    let e0 = |rt: usize, off: u32| unsafe { rt0(cx, rt)(cx, fp, off) };
    let mut off = 0u32;
    let mut acc = UNDEFINED;
    // `Fault::Inside` applies once: at the first instruction with a prefix.
    let mut inside = match fault {
        Fault::Inside(at) => Some(at),
        _ => None,
    };
    loop {
        let insn = ep9_bytecode::decode_at(code, off).expect("verified code");
        let op = insn.opcode;
        let next = off + insn.size();
        if let (Some(at), true) = (inside, insn.scale != ep9_bytecode::OperandScale::Single) {
            inside = None;
            // `record_call` and `poll_loop` take a slot; the step rule entries the accumulator.
            let sites = at == layout::RT_RECORD_CALL || at == layout::RT_POLL_LOOP;
            let r = e1(at, off + 1, if sites { 0 } else { acc });
            if r == 0 {
                // 16 and 17: 0 with the error pending. The step rule entries: the `Exit` stub
                // with accumulator 0 (as the Escape path below).
                return if sites {
                    0
                } else {
                    e1(layout::RT_RUN_T0, off, 0)
                };
            }
            // Only a build with no check gets here.
            acc = r;
            off = next;
            continue;
        }
        if calls == Calls::FormN && records_call(op) {
            let slot = slot_of(&insn) + u64::from(fault == Fault::CallSite);
            let r = e1(layout::RT_RECORD_CALL, off, slot);
            if r == 0 {
                return 0;
            }
            assert_eq!(r, TRUE, "record_call gives TRUE");
            let r = e1(layout::RT_CALL_ANY, off, acc);
            if r != 0 {
                log(k, op, Kind::Call);
                acc = r;
                off = next;
                continue;
            }
            log(k, op, Kind::CallThrew);
            let a = e0(layout::RT_UNWIND, off);
            // SAFETY: Cx words of this entry's `cx`.
            let (to_fp, to_pc) = unsafe {
                (
                    cx_word(cx, layout::CX_OUT_FP),
                    cx_word(cx, layout::CX_OUT_PC) as *const u8,
                )
            };
            let below = to_fp < fp.addr() && !core::ptr::eq(to_pc, EXIT_STUB.as_ptr());
            let r = e1(layout::RT_RUN_T0, off, a);
            if below {
                log(k, op, Kind::UnwoundBelow(r));
            }
            return r;
        }
        if let (Fault::PollSite(d), Opcode::JumpLoop) = (fault, op) {
            let slot = slot_of(&insn) + u64::from(d);
            let r = e1(layout::RT_POLL_LOOP, off, slot);
            if r == 0 {
                return 0;
            }
            assert_eq!(r, TRUE, "poll_loop gives TRUE");
        }
        let at = match (fault, tier::family_of(op)) {
            (Fault::Family, _) | (_, Some(Family::Access)) => layout::RT_FAMILY_ACCESS,
            (_, Some(Family::Number)) => layout::RT_FAMILY_NUMBER,
            (_, None) => layout::RT_STEP1,
        };
        let r = e1(at, off, acc);
        if r != 0 {
            log(k, op, Kind::Plain);
            acc = r;
            off = next;
            continue;
        }
        // SAFETY: Cx words of this entry's `cx`.
        let (to_fp, to_pc, to_acc) = unsafe {
            (
                cx_word(cx, layout::CX_OUT_FP) as *mut u64,
                cx_word(cx, layout::CX_OUT_PC) as *const u8,
                cx_word(cx, layout::CX_OUT_ACC) as u64,
            )
        };
        let kind = if core::ptr::eq(to_pc, EXIT_STUB.as_ptr()) {
            if to_acc == 0 {
                Kind::Escape
            } else {
                Kind::Exit
            }
        } else if to_fp.addr() < fp.addr() {
            Kind::Below
        } else if to_fp.addr() > fp.addr() {
            Kind::Push
        } else {
            Kind::Jump
        };
        log(k, op, kind);
        if kind == Kind::Jump && jumps == Jumps::Stay {
            acc = to_acc;
            off = (to_pc.addr() - fi.code.addr()) as u32;
            continue;
        }
        return e1(layout::RT_RUN_T0, off, to_acc);
    }
}

/// T1 entries with the NativeEntry ABI: one per installed function (a code start is one
/// registry range). Each passes its own number, so no two have the same body (LLVM
/// MergeFunctions could give them one address otherwise).
macro_rules! t1_entries {
    ($($name:ident = $k:literal;)*) => {$(
        #[cfg(target_arch = "x86_64")]
        unsafe extern "sysv64" fn $name(cx: *mut NativeCx, fp: *mut u64) -> u64 {
            // SAFETY: the NativeEntry contract (caller).
            unsafe { emulate(cx, fp, $k) }
        }
        #[cfg(not(target_arch = "x86_64"))]
        unsafe extern "C" fn $name(cx: *mut NativeCx, fp: *mut u64) -> u64 {
            // SAFETY: the NativeEntry contract (caller).
            unsafe { emulate(cx, fp, $k) }
        }
    )*};
}

t1_entries! {
    t1_sum = 1;
    t1_outer = 2;
    t1_h = 4;
    t1_th = 5;
    t1_c1 = 7;
    t1_id = 8;
    t1_twice = 9;
    t1_wide = 10;
    t1_mid = 11;
}

/// The code start of the function at `addr` (an incremental-link thunk on Windows x64 jumps
/// to it).
fn code_start(addr: usize) -> usize {
    #[cfg(all(target_arch = "x86_64", windows))]
    {
        // SAFETY: `addr` is the address of a function of this binary: at least 5 bytes of text.
        let b = unsafe { core::slice::from_raw_parts(addr as *const u8, 5) };
        if b[0] == 0xE9 {
            let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]);
            return addr.wrapping_add(5).wrapping_add_signed(rel as isize);
        }
    }
    addr
}

// ---- the program ---------------------------------------------------------------------------

/// The functions (globals; the number is the function id and the T1 entry's number):
///
/// ```text
/// 1 sum(n)    s = 0; for (i = 0; i < n; i++) s = i + s; return 100 + s    (T1)
/// 2 outer(x)  return inner(x) + 1                                          (T1)
/// 3 inner(x)  return 2 * x                                                 (T0)
/// 4 h()       try { throw 7 } catch (e) { return e + 1 }                   (T1)
/// 5 th()      throw 7                                                      (T1)
/// 6 c0()      try { th() } catch (e) { return e + 1 }                      (T0)
/// 7 c1()      try { th() } catch (e) { return e + 1 }                      (T1)
/// 8 id(x)     return x                                                     (T1)
/// 9 twice()   return id(5) + 1                                             (T1)
/// 10 wide()   return 40000 + 1000: an ExtraWide LdaSmi, a Wide AddSmi      (T1)
/// 11 mid()    return th()                                                  (T1)
/// 12 c2()     try { mid() } catch (e) { return e + 1 }                     (T0)
/// ```
fn program() -> VerifiedUnit {
    let mut sum = Asm::new(meta("sum", 1, 0, 0, 0));
    let n = sum.b.parameter(0);
    let (s, i) = (sum.b.new_register(), sum.b.new_register());
    sum.b.lda_zero().star(s).lda_zero().star(i);
    let head = sum.b.bound_label();
    let exit = sum.b.new_label();
    sum.b.ldar(n).test_less_than(i, sum.cmp).jump_if_false(exit);
    sum.b.ldar(s).add(i, sum.bin).star(s);
    sum.b
        .ldar(i)
        .inc(sum.bin)
        .star(i)
        .jump_loop(head, 0, sum.loop_);
    sum.b.bind(exit);
    sum.lda_num(100.0);
    sum.b.add(s, sum.bin).return_();

    let mut outer = Asm::new(meta("outer", 1, 0, 0, 0));
    let x = outer.b.parameter(0);
    let f = outer.f;
    outer.lda_global("inner");
    outer.b.star(f).call_undefined_receiver1(f, x, outer.call);
    outer.b.add_smi(1, outer.bin).return_();

    let mut inner = Asm::new(meta("inner", 1, 0, 0, 0));
    let x = inner.b.parameter(0);
    inner.b.lda_smi(2).mul(x, inner.bin).return_();

    let mut h = Asm::new(meta("h", 0, 0, 0, 0));
    let ctx = h.b.new_register();
    try_catch_plus_one(&mut h, ctx, |a| {
        a.b.lda_smi(7).throw();
    });

    let mut th = Asm::new(meta("th", 0, 0, 0, 0));
    th.b.lda_smi(7).throw();

    let mut callers = Vec::new();
    for name in ["c0", "c1"] {
        let mut c = Asm::new(meta(name, 0, 0, 0, 0));
        let ctx = c.b.new_register();
        try_catch_plus_one(&mut c, ctx, |a| {
            let f = a.f;
            a.lda_global("th");
            a.b.star(f).call_undefined_receiver0(f, a.call);
        });
        callers.push(c);
    }
    let c1 = callers.pop().unwrap();
    let c0 = callers.pop().unwrap();

    let mut id = Asm::new(meta("id", 1, 0, 0, 0));
    let x = id.b.parameter(0);
    id.b.ldar(x).return_();

    let mut twice = Asm::new(meta("twice", 0, 0, 0, 0));
    let (f, a0) = (twice.f, twice.a.get(0));
    twice.b.lda_smi(5).star(a0);
    twice.lda_global("id");
    twice.b.star(f).call_undefined_receiver1(f, a0, twice.call);
    twice.b.add_smi(1, twice.bin).return_();

    let mut wide = Asm::new(meta("wide", 0, 0, 0, 0));
    wide.b.lda_smi(40000).add_smi(1000, wide.bin).return_();

    let mut mid = Asm::new(meta("mid", 0, 0, 0, 0));
    let f = mid.f;
    mid.lda_global("th");
    mid.b
        .star(f)
        .call_undefined_receiver0(f, mid.call)
        .return_();

    let mut c2 = Asm::new(meta("c2", 0, 0, 0, 0));
    let ctx = c2.b.new_register();
    try_catch_plus_one(&mut c2, ctx, |a| {
        let f = a.f;
        a.lda_global("mid");
        a.b.star(f).call_undefined_receiver0(f, a.call);
    });

    let fns = [
        ("sum", sum),
        ("outer", outer),
        ("inner", inner),
        ("h", h),
        ("th", th),
        ("c0", c0),
        ("c1", c1),
        ("id", id),
        ("twice", twice),
        ("wide", wide),
        ("mid", mid),
        ("c2", c2),
    ];
    let mut sc = Asm::script(0);
    for (k, (name, _)) in fns.iter().enumerate() {
        let c = sc.b.function_constant(FunctionId(k as u32 + 1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global(name);
    }
    sc.b.lda_undefined().return_();
    let mut all = vec![sc.finish()];
    all.extend(fns.into_iter().map(|(_, a)| a.finish()));
    unit("", all)
}

/// `try { body } catch (e) { return e + 1 }` around what `body` emits; then `return undefined`.
fn try_catch_plus_one(a: &mut Asm, ctx: Register, body: impl FnOnce(&mut Asm)) {
    let (start, end, handler) = (a.b.new_label(), a.b.new_label(), a.b.new_label());
    a.b.lda_current_context().star(ctx);
    a.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
    a.b.bind(start);
    body(a);
    a.b.bind(end);
    a.b.lda_undefined().return_();
    a.b.bind(handler);
    a.b.add_smi(1, a.bin).return_();
}

/// The T1 functions and their entries.
fn t1_functions() -> [(&'static str, usize); 9] {
    let e = |f: usize| code_start(f);
    let all = [
        ("sum", e(t1_sum as *const () as usize)),
        ("outer", e(t1_outer as *const () as usize)),
        ("h", e(t1_h as *const () as usize)),
        ("th", e(t1_th as *const () as usize)),
        ("c1", e(t1_c1 as *const () as usize)),
        ("id", e(t1_id as *const () as usize)),
        ("twice", e(t1_twice as *const () as usize)),
        ("wide", e(t1_wide as *const () as usize)),
        ("mid", e(t1_mid as *const () as usize)),
    ];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a.1, b.1, "{} and {} have one code start", a.0, b.0);
        }
    }
    all
}

/// The FunctionInfo of the global function `name`.
fn info<'i>(iso: &'i Isolate, name: &str) -> &'i FunctionInfo {
    let f = iso.global_raw(name).unwrap().to_bits();
    assert!(crate::object::is_function(f), "{name}");
    crate::object::function_info(f)
}

/// An isolate that ran [`program`], with the T1 functions installed if `t1`.
fn loaded(d: Dispatch, stress: bool, t1: bool) -> Isolate {
    let mut iso = isolate(config(d, stress));
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "t1.js").map(|_| ()))
        .unwrap();
    if t1 {
        for (name, start) in t1_functions() {
            // SAFETY: `start` is a function of this binary with the NativeEntry ABI that runs
            // the bytecode of `name` against its frame through the table entries, and the text
            // lives as long as the process. One byte: the registry only names the range.
            let r = unsafe {
                install_code(
                    &iso.rt,
                    info(&iso, name),
                    DispatchKind::AotBaseline,
                    start..start + 1,
                )
            };
            r.unwrap();
        }
    }
    iso
}

/// The calls of the runs tests: the global and its arguments.
const CALLS: [(&str, &[i32]); 10] = [
    ("sum", &[5]),
    ("sum", &[0]),
    ("outer", &[20]),
    ("h", &[]),
    ("c0", &[]),
    ("c1", &[]),
    ("twice", &[]),
    ("th", &[]),
    ("wide", &[]),
    ("c2", &[]),
];

/// The result of one call as text: the value, or `throw <message>`.
fn text(iso: &Isolate, r: Result<Value, Exception>) -> String {
    match r {
        Ok(v) => iso.display_raw(v),
        Err(e) => format!("throw {}", e.message),
    }
}

/// Calls `name` with `args`; checks the heap after it.
fn call(iso: &mut Isolate, name: &str, args: &[i32]) -> String {
    let f = iso.global_raw(name).unwrap();
    let args: Vec<Value> = args.iter().map(|&a| Value::int32(a)).collect();
    let r = iso.call_raw(f, Value::UNDEFINED, &args);
    let t = text(iso, r);
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    t
}

/// Runs [`CALLS`] in an isolate with T0 only and in one with the T1 functions (mode `mode`);
/// gives both result lists and the log of each T1 call.
#[allow(clippy::type_complexity)]
fn run_both(
    d: Dispatch,
    stress: bool,
    mode: (Calls, Jumps),
) -> (Vec<String>, Vec<String>, Vec<Vec<(u32, Opcode, Kind)>>) {
    on_big_stack(move || {
        MODE.set(mode);
        FAULT.set(Fault::None);
        let mut t0 = loaded(d, stress, false);
        let want: Vec<String> = CALLS.iter().map(|(n, a)| call(&mut t0, n, a)).collect();
        let mut t1 = loaded(d, stress, true);
        let mut got = Vec::new();
        let mut logs = Vec::new();
        for (n, a) in CALLS {
            LOG.with(|l| l.borrow_mut().clear());
            got.push(call(&mut t1, n, a));
            logs.push(LOG.with(|l| l.borrow_mut().split_off(0)));
        }
        (want, got, logs)
    })
}

/// The kinds of the log entries of function `k` with opcode `op`.
fn kinds(log: &[(u32, Opcode, Kind)], k: u32, op: Opcode) -> Vec<Kind> {
    log.iter()
        .filter(|e| e.0 == k && e.1 == op)
        .map(|e| e.2)
        .collect()
}

// ---- the runs ------------------------------------------------------------------------------

/// The T1 code gives the T0 result of each call in each mode, under every dispatch with GC
/// stress on and off, and each step has the result kind of the S4 design §4: a loop gives
/// plain and jump results; a call that pushes a T0 frame gives Push (then `run_t0` runs the
/// callee and the rest of the function in T0); a throw with the handler in the frame gives
/// Jump, one with no handler in the frame gives Escape (the handler is then found in the T0
/// caller, the T1 caller, or nowhere); a `Return` gives Exit with the value, also under
/// `call_any`, where the return pc of the frame is the caller's next instruction (the
/// entry-frame patch: without it the step gives the caller's frame). No step gives a frame
/// below its own. A `Wide` and an `ExtraWide` instruction give plain results (the prefix
/// branch of the step and of the family test). After `call_any` gave 0 in a frame with no
/// handler under a T0 catcher, `unwind` finds the handler below the frame and `run_t0` gives
/// 0 (it pends the exception again; the `run_t0` rule of the S4 design §5).
#[test]
fn t1_step_runs_give_the_t0_results() {
    use ep9_bytecode::OperandScale as S;
    assert_eq!(
        scales(10),
        [
            (Opcode::LdaSmi, S::ExtraWide),
            (Opcode::AddSmi, S::Wide),
            (Opcode::Return, S::Single)
        ],
        "the prefixed instructions of wide()"
    );
    let want = [
        "110", "100", "41", "8", "8", "8", "6", "throw 7", "41000", "8",
    ];
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            for mode in MODES {
                let label = format!("{} stress={stress} {mode:?}", d.name());
                let (t0, t1, logs) = run_both(d, stress, mode);
                assert_eq!(t0, want, "{label}: T0");
                assert_eq!(t1, want, "{label}: T1");
                for log in &logs {
                    assert!(log.iter().all(|e| e.2 != Kind::Below), "{label}: {log:?}");
                }
                check_kinds(&label, mode, &logs);
            }
        }
    }
}

/// The result kinds of [`t1_step_runs_give_the_t0_results`] (`logs` in [`CALLS`] order).
fn check_kinds(label: &str, (calls, jumps): (Calls, Jumps), logs: &[Vec<(u32, Opcode, Kind)>]) {
    use Kind::*;
    use Opcode as O;
    let stay = jumps == Jumps::Stay;
    // sum(5): plain results; the loop jumps (Stay: 5 back edges, then the exit jump), or the
    // first jump leaves (Leave).
    let l = &logs[0];
    assert!(
        kinds(l, 1, O::Ldar).iter().all(|&k| k == Plain),
        "{label}: {l:?}"
    );
    assert!(
        kinds(l, 1, O::Add).iter().all(|&k| k == Plain),
        "{label}: {l:?}"
    );
    let back = kinds(l, 1, O::JumpLoop);
    let exit = kinds(l, 1, O::JumpIfFalse);
    if stay {
        assert_eq!(back, [Jump; 5], "{label}: {l:?}");
        assert_eq!(
            exit,
            [Plain, Plain, Plain, Plain, Plain, Jump],
            "{label}: {l:?}"
        );
        assert_eq!(kinds(l, 1, O::Return), [Exit], "{label}: {l:?}");
        assert_eq!(kinds(l, 1, O::LdaConstant), [Plain], "{label}: {l:?}");
    } else {
        assert_eq!(back, [Jump], "{label}: {l:?}");
        assert_eq!(exit, [Plain], "{label}: {l:?}");
        assert!(kinds(l, 1, O::Return).is_empty(), "{label}: {l:?}");
    }
    // outer(20): the call pushes the frame of `inner` (Step), or `call_any` runs it (FormN).
    let l = &logs[2];
    let call = kinds(l, 2, O::CallUndefinedReceiver1);
    match calls {
        Calls::Step => {
            assert_eq!(call, [Push], "{label}: {l:?}");
            assert!(kinds(l, 2, O::Return).is_empty(), "{label}: {l:?}");
        }
        Calls::FormN => {
            assert_eq!(call, [Call], "{label}: {l:?}");
            assert_eq!(kinds(l, 2, O::AddSmi), [Plain], "{label}: {l:?}");
            assert_eq!(kinds(l, 2, O::Return), [Exit], "{label}: {l:?}");
        }
    }
    // h(): the handler is in the frame.
    let l = &logs[3];
    assert_eq!(kinds(l, 4, O::Throw), [Jump], "{label}: {l:?}");
    assert_eq!(
        kinds(l, 4, O::Return).len(),
        usize::from(stay),
        "{label}: {l:?}"
    );
    // A T0 call of a T1 function enters its T1 code, except in a `spike-native` build: there
    // T0 runs the bytecode of a native callee (Spike B, D4), so these logs hold only what the
    // T1 caller itself ran (`call_any`, FormN).
    let t0_enters = !cfg!(feature = "spike-native");
    // c0(): the T0 caller catches the exception that left `th`.
    let l = &logs[4];
    if t0_enters {
        assert_eq!(kinds(l, 5, O::Throw), [Escape], "{label}: {l:?}");
    }
    // c1(): the T1 caller catches it: in the frame of the step (Step) or after `call_any`
    // gave 0, through `unwind` and `run_t0` (FormN).
    let l = &logs[5];
    let call = kinds(l, 7, O::CallUndefinedReceiver0);
    match calls {
        Calls::Step if t0_enters => assert_eq!(call, [Jump], "{label}: {l:?}"),
        Calls::Step => {}
        Calls::FormN => assert_eq!(call, [CallThrew], "{label}: {l:?}"),
    }
    if t0_enters || calls == Calls::FormN {
        assert_eq!(kinds(l, 5, O::Throw), [Escape], "{label}: {l:?}");
    }
    // twice(): the Return of `id` is Exit, also under `call_any` (FormN).
    let l = &logs[6];
    if t0_enters || calls == Calls::FormN {
        assert_eq!(kinds(l, 8, O::Return), [Exit], "{label}: {l:?}");
    }
    // th() from Rust: no handler.
    let l = &logs[7];
    assert_eq!(kinds(l, 5, O::Throw), [Escape], "{label}: {l:?}");
    // wide(): the ExtraWide `LdaSmi` (step1) and the Wide `AddSmi` (the number family entry)
    // are plain steps.
    let l = &logs[8];
    assert_eq!(kinds(l, 10, O::LdaSmi), [Plain], "{label}: {l:?}");
    assert_eq!(kinds(l, 10, O::AddSmi), [Plain], "{label}: {l:?}");
    assert_eq!(kinds(l, 10, O::Return), [Exit], "{label}: {l:?}");
    // c2(): the T0 caller catches the exception that left `th` and then `mid`, which has no
    // handler: the call step of `mid` gives Escape (Step); or `call_any` gives 0, `unwind`
    // finds the handler in `c2`, below the frame of `mid`, and `run_t0` gives 0 (FormN).
    let l = &logs[9];
    let call = kinds(l, 11, O::CallUndefinedReceiver0);
    match calls {
        Calls::Step if t0_enters => assert_eq!(call, [Escape], "{label}: {l:?}"),
        Calls::FormN if t0_enters => {
            assert_eq!(call, [CallThrew, UnwoundBelow(0)], "{label}: {l:?}");
        }
        _ => {}
    }
}

/// The (opcode, scale) of each instruction of function `id` of [`program`].
fn scales(id: usize) -> Vec<(Opcode, ep9_bytecode::OperandScale)> {
    let u = program();
    let code = &u.unit().functions[id].bytecode;
    ep9_bytecode::Instructions::new(code)
        .map(|i| i.unwrap())
        .map(|i| (i.opcode, i.scale))
        .collect()
}

// ---- the families --------------------------------------------------------------------------

/// A family entry runs only an opcode of its family: the Access entry at the `Ldar` of
/// `id` is an internal error (an exception, the run goes on). After a prefix the test reads
/// the opcode after it: the Access entry at the ExtraWide `LdaSmi` of `wide` names `LdaSmi`.
/// Release builds do not check (T1 S6 head 2): the test does nothing there.
#[test]
fn t1_step_family_entry_refuses_another_family() {
    if !cfg!(debug_assertions) {
        return;
    }
    for &d in Dispatch::ALL {
        let r = on_big_stack(move || {
            MODE.set((Calls::Step, Jumps::Stay));
            let mut iso = loaded(d, false, true);
            FAULT.set(Fault::Family);
            let bad = call(&mut iso, "id", &[3]);
            let bad_wide = call(&mut iso, "wide", &[]);
            FAULT.set(Fault::None);
            (bad, bad_wide, call(&mut iso, "id", &[3]))
        });
        let want = |op: &str| {
            format!(
                "throw Error: ep9 internal error: native code passed opcode {op} at bytecode \
                 offset 0 to the Access family entry"
            )
        };
        let want = (want("Ldar"), want("LdaSmi"), "3".to_string());
        assert_eq!(r, want, "{}", d.name());
    }
}

/// `family_of` names the members of the S4 design §11 row 4c and no other opcode; no member
/// is a prefix, a jump, a call or a return.
#[test]
fn t1_step_family_of_names_the_members() {
    use Opcode as O;
    let number = [
        O::Add,
        O::Sub,
        O::Mul,
        O::Div,
        O::Mod,
        O::Exp,
        O::BitwiseOr,
        O::BitwiseXor,
        O::BitwiseAnd,
        O::ShiftLeft,
        O::ShiftRight,
        O::ShiftRightLogical,
        O::AddSmi,
        O::SubSmi,
        O::MulSmi,
        O::DivSmi,
        O::ModSmi,
        O::ExpSmi,
        O::BitwiseOrSmi,
        O::BitwiseXorSmi,
        O::BitwiseAndSmi,
        O::ShiftLeftSmi,
        O::ShiftRightSmi,
        O::ShiftRightLogicalSmi,
        O::Inc,
        O::Dec,
        O::Negate,
        O::BitwiseNot,
        O::TestEqual,
        O::TestEqualStrict,
        O::TestLessThan,
        O::TestGreaterThan,
        O::TestLessThanOrEqual,
        O::TestGreaterThanOrEqual,
    ];
    let access = [
        O::LdaConstant,
        O::LdaGlobal,
        O::LdaGlobalInsideTypeof,
        O::LdaContextSlot,
        O::LdaImmutableContextSlot,
        O::LdaCurrentContextSlot,
        O::LdaImmutableCurrentContextSlot,
        O::StaContextSlot,
        O::StaCurrentContextSlot,
        O::LdaCurrentContextSlotStar,
        O::LdaContextSlotStar,
        O::GetNamedProperty,
        O::GetNamedPropertyStar,
        O::SetNamedProperty,
        O::DefineNamedOwnProperty,
    ];
    let mut seen = 0;
    for b in 0..=u8::MAX {
        let Some(op) = Opcode::from_u8(b) else {
            continue;
        };
        let want = if number.contains(&op) {
            Some(Family::Number)
        } else if access.contains(&op) {
            Some(Family::Access)
        } else {
            None
        };
        assert_eq!(tier::family_of(op), want, "{op:?}");
        if want.is_some() {
            seen += 1;
            let f = op.info().flags;
            assert!(op.prefix_scale().is_none(), "{op:?}");
            for flag in [
                ep9_bytecode::OpcodeFlags::JUMP,
                ep9_bytecode::OpcodeFlags::CALL,
                ep9_bytecode::OpcodeFlags::RETURN,
            ] {
                assert!(!f.contains(flag), "{op:?}");
            }
        }
    }
    assert_eq!(seen, number.len() + access.len());
}

// ---- the recording entries -----------------------------------------------------------------

/// `record_call` (FormN calls) and `poll_loop` (before each `JumpLoop`) give TRUE with the
/// site's slot, and an internal error with another slot.
#[test]
fn t1_step_sites_record_call_and_poll_loop() {
    for &d in Dispatch::ALL {
        let r = on_big_stack(move || {
            let mut iso = loaded(d, false, true);
            let mut out = Vec::new();
            for (mode, fault, name, args) in [
                ((Calls::FormN, Jumps::Stay), Fault::None, "twice", &[][..]),
                ((Calls::FormN, Jumps::Stay), Fault::CallSite, "twice", &[]),
                ((Calls::Step, Jumps::Stay), Fault::PollSite(0), "sum", &[5]),
                ((Calls::Step, Jumps::Stay), Fault::PollSite(1), "sum", &[5]),
            ] {
                MODE.set(mode);
                FAULT.set(fault);
                out.push(call(&mut iso, name, args));
            }
            FAULT.set(Fault::None);
            out
        });
        let site = |slot: u32, off: u32| {
            format!(
                "throw Error: ep9 internal error: native code passed site slot {slot} at \
                 bytecode offset {off}"
            )
        };
        let (call_slot, call_off, loop_slot, loop_off) = sites();
        let want = [
            "6".to_string(),
            site(call_slot + 1, call_off),
            "110".to_string(),
            site(loop_slot + 1, loop_off),
        ];
        assert_eq!(r, want, "{}", d.name());
    }
}

/// (Call slot, offset) of the call in `twice`, (JumpLoop slot, offset) of the loop in `sum`.
fn sites() -> (u32, u32, u32, u32) {
    let u = program();
    let find = |id: u32, op: Opcode| {
        let code = &u.unit().functions[id as usize].bytecode;
        let insn = ep9_bytecode::Instructions::new(code)
            .map(|i| i.unwrap())
            .find(|i| i.opcode == op)
            .unwrap();
        (slot_of(&insn) as u32, insn.offset)
    };
    let (cs, co) = find(9, Opcode::CallUndefinedReceiver1);
    let (ls, lo) = find(1, Opcode::JumpLoop);
    (cs, co, ls, lo)
}

// ---- tier-stats ----------------------------------------------------------------------------

/// With the feature `tier-stats`, `Cx.tier_ops[OPS_T0]` counts one per instruction that T0
/// runs: `sum(5)` in T0 adds the number of steps that its T1 code takes, and the T1 run adds
/// nothing (no T0 instruction: Step calls, Stay jumps). Without the feature it stays 0.
#[test]
fn t1_step_tier_stats_counts_t0_instructions() {
    for &d in Dispatch::ALL {
        let (t0, t1, steps) = on_big_stack(move || {
            MODE.set((Calls::Step, Jumps::Stay));
            FAULT.set(Fault::None);
            let ops = |iso: &Isolate| iso.cx.tier.tier_ops[tier::OPS_T0];
            let mut iso = loaded(d, false, false);
            let a = ops(&iso);
            assert_eq!(call(&mut iso, "sum", &[5]), "110");
            let t0 = ops(&iso) - a;
            let mut iso = loaded(d, false, true);
            LOG.with(|l| l.borrow_mut().clear());
            let a = ops(&iso);
            assert_eq!(call(&mut iso, "sum", &[5]), "110");
            let t1 = ops(&iso) - a;
            (t0, t1, LOG.with(|l| l.borrow().len()) as u64)
        });
        let label = d.name();
        assert_eq!(t1, 0, "{label}");
        if tier::STATS {
            assert_eq!(t0, steps, "{label}");
        } else {
            assert_eq!(t0, 0, "{label}");
        }
    }
}

// ---- the offset rule -----------------------------------------------------------------------

/// In builds with debug assertions, entries 14 and 16-20 refuse an `off` inside an
/// instruction (the H13 offset rule; their `# Safety` lines): at the opcode byte after the
/// ExtraWide prefix of `wide`'s `LdaSmi` (offset 1) each gives the internal error, and the
/// isolate goes on (`wide` then gives 41000). Release builds do not check: a call there
/// would decode at the wrong width, so the test does nothing in release.
#[test]
fn t1_step_entries_refuse_an_offset_inside_an_instruction() {
    if !cfg!(debug_assertions) {
        return;
    }
    assert_eq!(
        scales(10)[0],
        (Opcode::LdaSmi, ep9_bytecode::OperandScale::ExtraWide),
        "the first instruction of wide()"
    );
    let entries = [
        layout::RT_STEP1,
        layout::RT_RECORD_CALL,
        layout::RT_POLL_LOOP,
        layout::RT_FAMILY_NUMBER,
        layout::RT_FAMILY_ACCESS,
        layout::RT_CONSTRUCT,
    ];
    for &d in Dispatch::ALL {
        let r = on_big_stack(move || {
            MODE.set((Calls::Step, Jumps::Stay));
            let mut iso = loaded(d, false, true);
            let mut out = Vec::new();
            for at in entries {
                FAULT.set(Fault::Inside(at));
                out.push(call(&mut iso, "wide", &[]));
            }
            FAULT.set(Fault::None);
            out.push(call(&mut iso, "wide", &[]));
            out
        });
        let mut want = vec![
            "throw Error: ep9 internal error: native code passed bytecode offset 1, which is \
             not an instruction start"
                .to_string();
            entries.len()
        ];
        want.push("41000".to_string());
        assert_eq!(r, want, "{}", d.name());
    }
}

// ---- tier-stats: the steps by opcode (T1 S6 head 2) ------------------------------------------

/// With the feature `tier-stats`, `tier::step_counts` counts each step of the T1 code at the
/// first byte of its instruction: at least the steps of this run (the counts are process
/// totals, and other tests step too), and `wide()` counts at its 2 prefixes, not at the opcodes
/// after them. Without the feature it stays 0.
#[test]
fn t1_step_tier_stats_counts_the_steps_by_opcode() {
    let (before, after, log) = super::t1_lean::guarded_for(30, || {
        MODE.set((Calls::Step, Jumps::Stay));
        FAULT.set(Fault::None);
        let mut iso = loaded(Dispatch::DEFAULT, false, true);
        LOG.with(|l| l.borrow_mut().clear());
        let before = tier::step_counts();
        assert_eq!(call(&mut iso, "sum", &[5]), "110");
        assert_eq!(call(&mut iso, "wide", &[]), "41000");
        let after = tier::step_counts();
        (before, after, LOG.with(|l| l.borrow_mut().split_off(0)))
    });
    if !tier::STATS {
        assert_eq!(after, [0; 256]);
        return;
    }
    let mut want = [0u64; 256];
    for (k, op, _) in &log {
        let byte = match (k, op) {
            (10, Opcode::LdaSmi) => Opcode::ExtraWide,
            (10, Opcode::AddSmi) => Opcode::Wide,
            (_, op) => *op,
        };
        want[byte as usize] += 1;
    }
    assert!(want[Opcode::JumpLoop as usize] == 5 && want[Opcode::ExtraWide as usize] == 1);
    for (i, &n) in want.iter().enumerate() {
        assert!(after[i] - before[i] >= n, "byte {i}: {n} steps");
    }
}

// ---- tier-stats: the named steps by IC state (T1 S6 head 3b) ---------------------------------

/// `tier::named_step_counts`: each IC state of a load, a store and a define site counts at its
/// place, an instruction after a prefix too, and no other instruction counts. Zeros without the
/// feature.
#[test]
fn t1_step_tier_stats_counts_the_named_steps_by_state() {
    if !tier::STATS {
        assert_eq!(tier::named_step_counts(), [[0; 14]; 3]);
        return;
    }
    #[cfg(feature = "tier-stats")]
    super::t1_lean::guarded_for(30, named_states);
}

#[cfg(feature = "tier-stats")]
fn named_states() {
    use crate::frame::{HEADER, HOLE, int32_bits, native_of, slot};
    use crate::ic::{hk, new_handler, pc};
    use crate::interp::dsl;
    use ep9_bytecode::FeedbackSlotKind;

    // `ld(x)`, `st(x)`, `df(x)`, and a store to a register that needs a prefix.
    let one = |name: &str, op: u8| {
        let mut a = Asm::new(meta(name, 1, 0, 0, 0));
        let x = a.b.parameter(0);
        let k = a.b.string_constant("p");
        let far = a.b.new_register_list(200).get(199);
        match op {
            0 => _ = a.get_named(x, "p"),
            1 => _ = a.b.lda_smi(1).set_named_property(x, k, a.set_named),
            2 => {
                let s = a.b.feedback_slot(FeedbackSlotKind::DefineNamedOwn);
                a.b.lda_smi(1).define_named_own_property(x, k, s);
            }
            _ => {
                _ =
                    a.b.ldar(x)
                        .star(far)
                        .set_named_property(far, k, a.set_named)
            }
        }
        a.b.return_();
        a
    };
    let names = ["ld", "st", "df", "wd"];
    let mut sc = Asm::script(0);
    let (f, o) = (sc.f, sc.b.new_register());
    for (i, name) in names.iter().enumerate() {
        let c = sc.b.function_constant(FunctionId(i as u32 + 1));
        sc.b.create_closure(c, sc.closure, 0).star(f);
        sc.sta_global(name);
        sc.b.create_empty_object_literal().star(o);
        sc.b.call_undefined_receiver1(f, o, sc.call);
    }
    sc.b.create_empty_object_literal();
    sc.sta_global("o");
    sc.lda_str("s").sta_global("s");
    sc.b.lda_undefined().return_();
    let mut all = vec![sc.finish()];
    all.extend((0..).zip(names).map(|(i, n)| one(n, i).finish()));
    let mut iso = isolate(crate::IsolateConfig {
        feedback_threshold: 0,
        ..config(Dispatch::DEFAULT, false)
    });
    iso.with_cx_checkpoint(|cx| cx.run_script(unit("", all), "named.js").map(|_| ()))
        .unwrap();
    let g = |n: &str| iso.global_raw(n).unwrap().to_bits();
    let (o, s) = (g("o"), g("s"));
    // SAFETY: `o` is a live object of `iso`, which runs nothing.
    let id = unsafe { *((o as usize + layout::SHAPE_ID_BYTE as usize) as *const u32) };
    let key = |x: u64| int32_bits(if x == o { id as i32 } else { 0 });
    let smi = |k: i32| int32_bits(k | 24 << 4);
    let cell = |k: i32| new_handler(&iso.rt, k, UNDEFINED, UNDEFINED, 0);
    let poly = iso.rt.alloc(crate::kinds::POLY_IC, pc::SIZE);
    for (i, w) in [int32_bits(8), smi(1), key(o), smi(1)]
        .into_iter()
        .enumerate()
    {
        crate::object::init(poly, pc::CASES + 8 * i, w);
    }
    let poly = poly.to_value().to_bits();
    // (the object, the key half, the value half, the state).
    let mut rows = vec![
        (UNDEFINED, key(o), smi(1), 0),
        (o, int32_bits(8), smi(1), 0),
        (o, UNDEFINED, UNDEFINED, 0),
        (s, key(s), smi(4), 6),
        (o, key(o), cell(hk::PROTO_LOAD), 7),
        (s, key(s), cell(hk::PROTO_LOAD), 8),
        (o, key(o), cell(hk::MISSING), 9),
        (o, key(o), cell(hk::ADD), 10),
        (o, key(o), cell(hk::GETTER), 11),
        (o, HOLE, poly, 12),
        (s, HOLE, poly, 0),
        (o, HOLE, crate::ic::MEGA, 13),
    ];
    let kinds = [
        (1, 1),
        (2, 2),
        (3, 5),
        (5, 11),
        (9, 3),
        (10, 4),
        (11, 3),
        (12, 4),
        (13, 3),
        (14, 4),
    ];
    rows.extend(kinds.map(|(k, state)| (o, key(o), smi(k), state)));
    for (name, class) in names.into_iter().zip([0, 1, 2, 1]) {
        let fi = info(&iso, name);
        let v = crate::feedback::vector(fi).expect("the function ran");
        // SAFETY: the bytecode of `fi`.
        let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
        let insns: Vec<_> = ep9_bytecode::Instructions::new(code)
            .map(Result::unwrap)
            .collect();
        for &(x, k, h, state) in &rows {
            // A frame of `fi` with `x` in its parameter and in each register.
            let mut frame = [x; 1 + HEADER + 256];
            let fp = 2 + HEADER;
            frame[fp.wrapping_add_signed(slot::FUNCTION_INFO)] = native_of(core::ptr::from_ref(fi));
            let mut named = 0;
            for insn in &insns {
                if insn.operand_count() > 2 {
                    crate::feedback::set_slot(&iso.rt, v, insn.operand(2) as u32, k, h);
                }
                let before = tier::named_step_counts();
                // SAFETY: an instruction of `fi` with its frame.
                let got = unsafe {
                    let (pc, fp) = (
                        fi.code.add(insn.offset as usize),
                        frame.as_mut_ptr().add(fp),
                    );
                    dsl::count_step_at(*pc, pc, fp);
                    dsl::named_site(pc, fp)
                };
                let Some(got) = got else { continue };
                named += 1;
                assert_eq!(got, (class, state), "{name}: {k:#x} {h:#x}");
                // Other tests count too.
                assert!(tier::named_step_counts()[class][state] > before[class][state]);
            }
            assert_eq!(named, 1, "{name}");
        }
    }
}
