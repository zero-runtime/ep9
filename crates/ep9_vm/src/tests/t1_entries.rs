//! Tests of the RuntimeTable entries 20 `construct` and 21 `unwind_frame`
//! (`layout::RuntimeTableTail`; routes T1-CONSTRUCT-RECORD and T1-UNWIND-AT-FP). Every test
//! name starts with `t1_entries_`.
//!
//! The T1 code of these tests is Rust with the [`NativeEntry`](crate::layout::NativeEntry)
//! ABI ([`emulate`]), shaped like the form N code of the translator: it runs the bytecode of
//! its frame one instruction at a time through the entries of the inline table copy in the Cx
//! (`layout::CX_RT_INLINE`):
//!
//! ```text
//! for each instruction at `off` (cap: 100_000 per activation)
//!   a call of call_any   record_call(off, slot) == TRUE; r = call_any(off, undefined)
//!                        r != 0: acc = r, next      0: return throw_seam(off)
//!   Construct            Entry:   r = construct(off, acc), the step result below
//!                        CallAny: r = call_any(off, acc); 0: return throw_seam(off)
//!   Throw                throw(off, acc) (0); return throw_seam(off)
//!   Return               return acc
//!   else                 r = family_number / family_access / step1 (off, acc)
//!   step result 0        the same frame and Stay: continue there with out_acc
//!                        else: return run_t0(off, out_acc)            (the leave seam)
//! throw_seam(off)        a = unwind_frame(off) (Frame) or unwind(off) (Old)
//!                        WALKED += the caller steps from fp to Cx.out_fp
//!                        return run_t0(off, a)
//! ```
//!
//! | Tests | What they show |
//! |---|---|
//! | `t1_entries_construct_*` | entry 20 gives the T0 result of each construct (a hit, a cold construct, a derived constructor that returns null, a constructor that throws, with the handler in the frame, in a T0 caller or nowhere) and leaves the construct site in the T0 state (each branch of `construct_ic::miss`: a new handler, a hit, not cached, a handler refresh, megamorphic); through `call_any` the site misses that state (the A-1 control); another opcode is an internal error |
//! | `t1_entries_unwind_frame_*` | entry 21 stops at its frame: a throw through n nested T1 frames walks n frames, entry 7 walks about n*n/2 (the B1 control); the results are the T0 results; with nothing pending it is an internal error |

use core::cell::{Cell, RefCell};

use ep9_bytecode::{
    FunctionCode, FunctionFlags, FunctionId, FunctionKind, HandlerKind, Opcode, OperandKind,
    Register, RegisterList, VerifiedUnit,
};

use crate::construct_ic::{cs, handler_i32};
use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::feedback;
use crate::frame::{HOLE, TRUE, UNDEFINED, int32_bits, int32_of};
use crate::interp::EXIT_STUB;
use crate::kinds;
use crate::layout::{self, NativeCx, RtFn0, RtFn1};
use crate::native::install_code;
use crate::object;
use crate::runtime::Atom;
use crate::shape;
use crate::tests::{Asm, config, isolate, meta, unit};
use crate::tier::{self, Family};
use crate::unit::FunctionInfo;
use crate::{Dispatch, Exception, Isolate, IsolateConfig, Value};

// ---- the guard -----------------------------------------------------------------------------

/// Runs `f` on a thread with a 512 MiB stack; fails the test if it has no result after 60 s
/// (the queue has no job time limit). A hung thread ends with the test process. A panic in
/// the worker drops the sender, so the wait ends at once (`Disconnected`).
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

// ---- the T1 code ---------------------------------------------------------------------------

/// How the T1 code runs a `Construct`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctors {
    /// Entry 20 `construct`, then the step result rule.
    Entry,
    /// `call_any` (the form of the T1 S4b PR 4 translator; the A-1 control).
    CallAny,
}

/// What the T1 code does with a step result 0 whose next state is in its own frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Jumps {
    /// Continue there (a jump, or a handler of the frame).
    Stay,
    /// Leave: `run_t0`.
    Leave,
}

/// The unwind of the throw seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unwinds {
    /// Entry 21 `unwind_frame`: the walk stops at the frame.
    Frame,
    /// Entry 7 `unwind`: the walk goes on below the frame (the B1 control).
    Old,
}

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
    /// 0, a frame below `fp` that is not the `Exit` stub.
    Below,
    /// `call_any` gave a value.
    Call,
    /// `call_any` gave 0.
    CallThrew,
}

/// The fault that a test puts into the T1 code: at offset 0 of function `k`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    /// `construct(0, acc)`: offset 0 holds no `Construct`.
    ConstructAt(u32),
    /// The throw seam at offset 0 with nothing pending.
    UnwindAt(u32),
}

thread_local! {
    static CTORS: Cell<Ctors> = const { Cell::new(Ctors::Entry) };
    static JUMPS: Cell<Jumps> = const { Cell::new(Jumps::Stay) };
    static UNWINDS: Cell<Unwinds> = const { Cell::new(Unwinds::Frame) };
    static FAULT: Cell<Fault> = const { Cell::new(Fault::None) };
    /// The caller steps from the frame of each throw seam to `Cx::out_fp` after its unwind.
    static WALKED: Cell<u64> = const { Cell::new(0) };
    /// (T1 function, opcode, result kind) of each entry call.
    static LOG: RefCell<Vec<(u32, Opcode, Kind)>> = const { RefCell::new(Vec::new()) };
}

/// Instructions per activation of the T1 code before it gives up (a panic, which aborts the
/// process in an `extern` function: no hang).
const CAP: u32 = 100_000;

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

/// True for the opcodes of the call seam (the `call_any` opcodes but `Construct` and
/// `CallWithSpread`, as the translator).
fn call_seam(op: Opcode) -> bool {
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
    )
}

/// The Slot operand of `insn`.
fn slot_operand(insn: &ep9_bytecode::Instruction<'_>) -> u32 {
    let ops = insn.opcode.info().operands;
    let i = ops
        .iter()
        .position(|o| matches!(o.kind, OperandKind::Slot))
        .expect("a Slot operand");
    insn.operand(i) as u32
}

/// The caller steps from frame `fp` down to frame `to` (0 if `to` is `fp`).
fn steps(fp: *mut u64, to: *mut u64) -> u64 {
    let mut p = FrameRef(fp);
    let mut n = 0;
    while p.0 != to {
        assert!(
            !p.0.is_null() && n < u64::from(CAP),
            "no frame {to:?} below {fp:?}"
        );
        p = p.caller();
        n += 1;
    }
    n
}

/// The T1 code of function `k` (see the module docs), with the modes in [`CTORS`], [`JUMPS`]
/// and [`UNWINDS`] and the fault in [`FAULT`].
///
/// # Safety
/// The NativeEntry contract: `cx` and the live frame `fp` of a function with bytecode.
unsafe fn emulate(cx: *mut NativeCx, fp: *mut u64, k: u32) -> u64 {
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let (ctors, jumps, unwinds, fault) = (CTORS.get(), JUMPS.get(), UNWINDS.get(), FAULT.get());
    // SAFETY: the entries of the inline table copy (`rt` names one of the type), called with
    // this entry's `cx`, its live frame and an offset of its bytecode (caller contract).
    let e1 = |rt: usize, off: u32, v: u64| unsafe { rt1(cx, rt)(cx, fp, off, v) };
    // SAFETY: as above.
    let e0 = |rt: usize, off: u32| unsafe { rt0(cx, rt)(cx, fp, off) };
    // SAFETY: Cx words of this entry's `cx`.
    let out = || unsafe {
        (
            cx_word(cx, layout::CX_OUT_FP) as *mut u64,
            cx_word(cx, layout::CX_OUT_PC) as *const u8,
            cx_word(cx, layout::CX_OUT_ACC) as u64,
        )
    };
    let throw_seam = |off: u32| {
        let a = match unwinds {
            Unwinds::Frame => e0(layout::RT_UNWIND_FRAME, off),
            Unwinds::Old => e0(layout::RT_UNWIND, off),
        };
        let (to_fp, _, _) = out();
        WALKED.set(WALKED.get() + steps(fp, to_fp));
        e1(layout::RT_RUN_T0, off, a)
    };
    let mut off = 0u32;
    let mut acc = UNDEFINED;
    let mut n = 0u32;
    loop {
        n += 1;
        assert!(n <= CAP, "T1 code of function {k}: over {CAP} instructions");
        let insn = ep9_bytecode::decode_at(code, off).expect("verified code");
        let op = insn.opcode;
        let next = off + insn.size();
        let r = match (fault, op) {
            (Fault::ConstructAt(f), _) if f == k && off == 0 => e1(layout::RT_CONSTRUCT, off, acc),
            (Fault::UnwindAt(f), _) if f == k && off == 0 => return throw_seam(off),
            (_, op) if call_seam(op) => {
                let r = e1(layout::RT_RECORD_CALL, off, u64::from(slot_operand(&insn)));
                if r == 0 {
                    return 0;
                }
                assert_eq!(r, TRUE, "record_call gives TRUE");
                let r = e1(layout::RT_CALL_ANY, off, UNDEFINED);
                if r != 0 {
                    log(k, op, Kind::Call);
                    acc = r;
                    off = next;
                    continue;
                }
                log(k, op, Kind::CallThrew);
                return throw_seam(off);
            }
            (_, Opcode::Construct) if ctors == Ctors::CallAny => {
                let r = e1(layout::RT_CALL_ANY, off, acc);
                if r != 0 {
                    log(k, op, Kind::Call);
                    acc = r;
                    off = next;
                    continue;
                }
                log(k, op, Kind::CallThrew);
                return throw_seam(off);
            }
            (_, Opcode::Construct) => e1(layout::RT_CONSTRUCT, off, acc),
            (_, Opcode::Throw) => {
                assert_eq!(e1(layout::RT_THROW, off, acc), 0, "throw gives 0");
                return throw_seam(off);
            }
            (_, Opcode::Return) => return acc,
            (_, op) => match tier::family_of(op) {
                Some(Family::Access) => e1(layout::RT_FAMILY_ACCESS, off, acc),
                Some(Family::Number) => e1(layout::RT_FAMILY_NUMBER, off, acc),
                None => e1(layout::RT_STEP1, off, acc),
            },
        };
        if r != 0 {
            log(k, op, Kind::Plain);
            acc = r;
            off = next;
            continue;
        }
        let (to_fp, to_pc, to_acc) = out();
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
/// registry range). Each passes its own number, so no two have the same body.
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
    t1_mk = 5;
    t1_mkt = 6;
    t1_r = 8;
    t1_m = 10;
    t1_hh = 12;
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

/// The id of `mk` in [`program`].
const MK: usize = 5;
/// The ids of `mk` and `hh`, as the T1 code numbers them.
const MK_K: u32 = 5;
const HH_K: u32 = 12;

/// The functions (globals; the number is the function id and the T1 entry's number):
///
/// ```text
/// 1  P(x, y)   this.x = x; this.y = y                                   (T0)
/// 2  Q(x, y)   this.y = x                                               (T0)
/// 3  D()       a derived constructor (strict): return null              (T0)
/// 4  E()       throw 9                                                  (T0)
/// 5  mk(C)     a0 = 3; a1 = 2; acc = C; return new C(a0, a1).y          (T1)
/// 6  mkt(C)    try { acc = C; return new C() } catch (e) { return e }   (T1)
/// 7  cd(C)     try { return mk(C) } catch (e) { return e }              (T0)
/// 8  r(n)      if (n) return r(n - 1); throw 7                          (T1)
/// 9  cr()      try { return r(50) } catch (e) { return e + 1 }          (T0)
/// 10 m(n)      try { return r(n) } catch (e) { return e + 2 }           (T1)
/// 11 cm()      return m(20)                                             (T0)
/// 12 hh()      try { throw 7 } catch (e) { return e + 3 }               (T1)
/// 13 sp(C)     C.prototype = {}                                         (T0)
/// ```
///
/// `acc = C` before each `new`: new.target is the constructor, else the IC never hits.
fn program() -> VerifiedUnit {
    let mut p = Asm::new(meta("P", 2, 0, 0, 0));
    let this = p.b.receiver();
    p.b.ldar(p.b.parameter(0));
    p.set_named(this, "x");
    p.b.ldar(p.b.parameter(1));
    p.set_named(this, "y");
    p.b.lda_undefined().return_();

    let mut q = Asm::new(meta("Q", 2, 0, 0, 0));
    let this = q.b.receiver();
    q.b.ldar(q.b.parameter(0));
    q.set_named(this, "y");
    q.b.lda_undefined().return_();

    let mut dm = meta("D", 0, 0, 0, 0);
    dm.kind = FunctionKind::DerivedConstructor;
    dm.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
    let mut d = Asm::new(dm);
    d.b.lda_null().return_();

    let mut e = Asm::new(meta("E", 0, 0, 0, 0));
    e.b.lda_smi(9).throw();

    let mut mk = Asm::new(meta("mk", 1, 0, 0, 0));
    let c = mk.b.parameter(0);
    let args = mk.b.new_register_list(2);
    let o = mk.b.new_register();
    mk.b.lda_smi(3)
        .star(args.get(0))
        .lda_smi(2)
        .star(args.get(1));
    mk.b.ldar(c).construct(c, args, 2, mk.call).star(o);
    mk.get_named(o, "y");
    mk.b.return_();

    let mut mkt = Asm::new(meta("mkt", 1, 0, 0, 0));
    let c = mkt.b.parameter(0);
    let ctx = mkt.b.new_register();
    try_catch(&mut mkt, ctx, 0, |a| {
        a.b.ldar(c)
            .construct(c, RegisterList::EMPTY, 0, a.call)
            .return_();
    });

    let mut cd = Asm::new(meta("cd", 1, 0, 0, 0));
    let c = cd.b.parameter(0);
    let ctx = cd.b.new_register();
    try_catch(&mut cd, ctx, 0, |a| {
        call1(a, "mk", c);
        a.b.return_();
    });

    let mut r = Asm::new(meta("r", 1, 0, 0, 0));
    let n = r.b.parameter(0);
    let a0 = r.a.get(0);
    let done = r.b.new_label();
    r.b.ldar(n).jump_if_to_boolean_false(done);
    r.b.ldar(n).sub_smi(1, r.bin).star(a0);
    call1(&mut r, "r", a0);
    r.b.return_();
    r.b.bind(done);
    r.b.lda_smi(7).throw();

    let mut cr = Asm::new(meta("cr", 0, 0, 0, 0));
    let ctx = cr.b.new_register();
    try_catch(&mut cr, ctx, 1, |a| {
        let a0 = a.a.get(0);
        a.b.lda_smi(50).star(a0);
        call1(a, "r", a0);
        a.b.return_();
    });

    let mut m = Asm::new(meta("m", 1, 0, 0, 0));
    let n = m.b.parameter(0);
    let ctx = m.b.new_register();
    try_catch(&mut m, ctx, 2, |a| {
        call1(a, "r", n);
        a.b.return_();
    });

    let mut cm = Asm::new(meta("cm", 0, 0, 0, 0));
    let a0 = cm.a.get(0);
    cm.b.lda_smi(20).star(a0);
    call1(&mut cm, "m", a0);
    cm.b.return_();

    let mut hh = Asm::new(meta("hh", 0, 0, 0, 0));
    let ctx = hh.b.new_register();
    try_catch(&mut hh, ctx, 3, |a| {
        a.b.lda_smi(7).throw();
    });

    let mut sp = Asm::new(meta("sp", 1, 0, 0, 0));
    let c = sp.b.parameter(0);
    sp.b.create_empty_object_literal();
    sp.set_named(c, "prototype");
    sp.b.lda_undefined().return_();

    let fns: [(&str, FunctionCode); 13] = [
        ("P", p.finish()),
        ("Q", q.finish()),
        ("D", d.finish()),
        ("E", e.finish()),
        ("mk", mk.finish()),
        ("mkt", mkt.finish()),
        ("cd", cd.finish()),
        ("r", r.finish()),
        ("cr", cr.finish()),
        ("m", m.finish()),
        ("cm", cm.finish()),
        ("hh", hh.finish()),
        ("sp", sp.finish()),
    ];
    let mut sc = Asm::script(0);
    for (k, (name, _)) in fns.iter().enumerate() {
        let c = sc.b.function_constant(FunctionId(k as u32 + 1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global(name);
    }
    sc.b.lda_undefined().return_();
    let mut all = vec![sc.finish()];
    all.extend(fns.into_iter().map(|(_, f)| f));
    unit("", all)
}

/// `acc = name(x)` for the global function `name` (clobbers `f`).
fn call1(a: &mut Asm, name: &str, x: Register) {
    let f = a.f;
    a.lda_global(name);
    a.b.star(f).call_undefined_receiver1(f, x, a.call);
}

/// `try { body } catch (e) { return e + add }` (`return e` for 0) around what `body` emits;
/// then `return undefined`.
fn try_catch(a: &mut Asm, ctx: Register, add: i32, body: impl FnOnce(&mut Asm)) {
    let (start, end, handler) = (a.b.new_label(), a.b.new_label(), a.b.new_label());
    a.b.lda_current_context().star(ctx);
    a.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
    a.b.bind(start);
    body(a);
    a.b.bind(end);
    a.b.lda_undefined().return_();
    a.b.bind(handler);
    if add != 0 {
        a.b.add_smi(add, a.bin);
    }
    a.b.return_();
}

/// The T1 functions and their entries.
fn t1_functions() -> [(&'static str, usize); 5] {
    let e = |f: usize| code_start(f);
    let all = [
        ("mk", e(t1_mk as *const () as usize)),
        ("mkt", e(t1_mkt as *const () as usize)),
        ("r", e(t1_r as *const () as usize)),
        ("m", e(t1_m as *const () as usize)),
        ("hh", e(t1_hh as *const () as usize)),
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

/// The config of these tests: eager vectors (threshold 0), so a second `new` at a site can
/// hit.
fn cfg(d: Dispatch, stress: bool) -> IsolateConfig {
    IsolateConfig {
        feedback_threshold: 0,
        ..config(d, stress)
    }
}

/// An isolate that ran [`program`], with the T1 functions installed if `t1`.
fn loaded(d: Dispatch, stress: bool, t1: bool) -> Isolate {
    let mut iso = isolate(cfg(d, stress));
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "t1e.js").map(|_| ()))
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

/// The result of one call as text: the value (an Error as `error <header>`), or
/// `throw <message>`.
fn text(iso: &mut Isolate, r: Result<Value, Exception>) -> String {
    match r {
        Ok(v) if kinds::is_error(v.to_bits()) => {
            format!(
                "error {}",
                crate::error::error_header(&mut iso.cx, v.to_bits())
            )
        }
        Ok(v) => iso.display_raw(v),
        Err(e) => format!("throw {}", e.message),
    }
}

/// Calls `name` with `arg` (a global function, or an int32 for `Some`); no GC after it.
fn call_raw(iso: &mut Isolate, name: &str, arg: Option<&str>, n: Option<i32>) -> String {
    let f = iso.global_raw(name).unwrap();
    let args: Vec<Value> = arg
        .map(|g| iso.global_raw(g).unwrap())
        .into_iter()
        .chain(n.map(Value::int32))
        .collect();
    let r = iso.call_raw(f, Value::UNDEFINED, &args);
    text(iso, r)
}

/// [`call_raw`], then a full GC and the heap check.
fn call(iso: &mut Isolate, name: &str, arg: Option<&str>, n: Option<i32>) -> String {
    let t = call_raw(iso, name, arg, n);
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    t
}

/// The Call slot of the `Construct` of `mk`.
fn mk_site() -> u32 {
    let u = program();
    let code = &u.unit().functions[MK].bytecode;
    let insn = ep9_bytecode::Instructions::new(code)
        .map(|i| i.unwrap())
        .find(|i| i.opcode == Opcode::Construct)
        .expect("the Construct of mk");
    slot_operand(&insn)
}

/// The construct site of `mk` as text: the key (`P`, `Q`, `D`, the hole, undefined, other) and
/// the value (a CONSTRUCT_SITE handler: kind, count, field index, the field count of the
/// initial shape, and whether the prototype of that shape is the key's `prototype` now
/// (`proto now`) or not (`proto old`); or the int32 count); and the construct count (cold
/// constructs).
fn site_text(iso: &Isolate, slot: u32) -> (String, i32) {
    let units = iso.rt.units.borrow();
    let fi = &units.last().unwrap().infos[MK];
    let Some(v) = feedback::vector(fi) else {
        return ("no vector".into(), 0);
    };
    let (kb, value) = (feedback::key(v, slot), feedback::value(v, slot));
    let global = |n: &str| iso.global_raw(n).unwrap().to_bits();
    let key = match kb {
        k if k == global("P") => "P".to_string(),
        k if k == global("Q") => "Q".to_string(),
        k if k == global("D") => "D".to_string(),
        HOLE => "hole".to_string(),
        UNDEFINED => "undefined".to_string(),
        k => format!("other {k:#x}"),
    };
    if kinds::is_cell_bits(value) && kinds::cell_kind(value) == kinds::IC_HANDLER.get() {
        let shape = object::rd(object::cell(value), cs::SHAPE);
        let (fields, proto) = if shape::is_shape(shape) {
            let now = kinds::is_function(kb)
                && object::own_get(kb, iso.rt.atom(Atom::Prototype))
                    .is_some_and(|p| p.0 == shape::proto(shape));
            (
                shape::count(shape).to_string(),
                if now { "now" } else { "old" },
            )
        } else {
            ("dead".to_string(), "dead")
        };
        let count = handler_i32(value, cs::COUNT);
        let t = format!(
            "{key}: handler kind {} count {count} field {} shape fields {fields} proto {proto}",
            handler_i32(value, cs::KIND),
            handler_i32(value, cs::FIELD),
        );
        (t, count)
    } else if int32_bits(int32_of(value)) == value {
        (format!("{key}: int32 {}", int32_of(value)), int32_of(value))
    } else {
        (format!("{key}: value {value:#x}"), 0)
    }
}

/// The construct sequence of the site tests: (constructor, times).
const SEQ: [(&str, usize); 3] = [("P", 10), ("Q", 3), ("P", 5)];

/// Runs [`SEQ`] (calls of `mk` from Rust: the T1 code runs in every build) with no GC between
/// the calls; gives the results, the site text after each group, the last count, the GC count
/// change, and the log.
#[allow(clippy::type_complexity)]
fn run_site(
    d: Dispatch,
    t1: bool,
    ctors: Ctors,
) -> (Vec<String>, Vec<String>, i32, u64, Vec<(u32, Opcode, Kind)>) {
    guarded(move || {
        CTORS.set(ctors);
        JUMPS.set(Jumps::Stay);
        UNWINDS.set(Unwinds::Frame);
        FAULT.set(Fault::None);
        let slot = mk_site();
        let mut iso = loaded(d, false, t1);
        iso.collect_garbage();
        LOG.with(|l| l.borrow_mut().clear());
        let before = iso.gc_stats().collections;
        let mut results = Vec::new();
        let mut sites = Vec::new();
        let mut count = 0;
        for (ctor, times) in SEQ {
            for _ in 0..times {
                results.push(call_raw(&mut iso, "mk", Some(ctor), None));
            }
            let (t, c) = site_text(&iso, slot);
            sites.push(t);
            count = c;
        }
        let gcs = iso.gc_stats().collections - before;
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        (
            results,
            sites,
            count,
            gcs,
            LOG.with(|l| l.borrow_mut().split_off(0)),
        )
    })
}

// ---- entry 20 ------------------------------------------------------------------------------

/// Entry 20 leaves the construct site of `mk` in the state that T0 leaves: after 10 `new P`,
/// 3 `new Q` and 5 `new P`, the key, the handler (kind, count, field, initial shape) and the
/// count are the T0 ones after each group (no GC in either run). The count is below the 18
/// constructs, so hits ran through the entry, and the entry never gives a frame push.
#[test]
fn t1_entries_construct_site_state_is_the_t0_state() {
    for &d in Dispatch::ALL {
        let label = d.name();
        let (want, want_sites, want_count, gcs0, _) = run_site(d, false, Ctors::Entry);
        let (got, sites, count, gcs1, log) = run_site(d, true, Ctors::Entry);
        assert_eq!((gcs0, gcs1), (0, 0), "{label}: no GC in the compared runs");
        let results: Vec<&str> = SEQ
            .iter()
            .flat_map(|&(c, n)| std::iter::repeat_n(if c == "P" { "2" } else { "3" }, n))
            .collect();
        assert_eq!(want, results, "{label}: T0");
        assert_eq!(got, results, "{label}: T1");
        assert!(
            !want_sites.iter().any(|s| s.starts_with("no vector")),
            "{label}: {want_sites:?}"
        );
        assert!(
            want_sites[0].starts_with("P: handler kind"),
            "{label}: {want_sites:?}"
        );
        assert_eq!(sites, want_sites, "{label}: the site state");
        assert_eq!(count, want_count, "{label}");
        let total: usize = SEQ.iter().map(|s| s.1).sum();
        assert!(
            (count as usize) < total,
            "{label}: count {count}: no hit ran"
        );
        let ctors: Vec<Kind> = log
            .iter()
            .filter(|e| e.0 == MK_K && e.1 == Opcode::Construct)
            .map(|e| e.2)
            .collect();
        assert_eq!(ctors, vec![Kind::Plain; total], "{label}: {log:?}");
    }
}

/// The A-1 control: the same runs with `Construct` through `call_any` give the same results,
/// but the site does not get the T0 state. So the test above can fail.
#[test]
fn t1_entries_construct_through_call_any_misses_the_site_state() {
    for &d in Dispatch::ALL {
        let label = d.name();
        let (want, want_sites, _, _, _) = run_site(d, false, Ctors::Entry);
        let (got, sites, _, gcs, log) = run_site(d, true, Ctors::CallAny);
        assert_eq!(gcs, 0, "{label}");
        assert_eq!(got, want, "{label}");
        assert_ne!(sites, want_sites, "{label}: the A-1 finding");
        assert!(
            log.iter()
                .any(|e| e.0 == MK_K && e.1 == Opcode::Construct && e.2 == Kind::Call),
            "{label}: {log:?}"
        );
    }
}

/// The step lists of the second site test, each on a fresh isolate: (function, constructor
/// argument). List 0: `D` is a derived constructor, so `cacheable` refuses its hole `this` and
/// `miss` gives the monomorphic, not cached state (each `mk(D)` throws the TypeError after
/// `miss` ran); then `P` makes the site megamorphic. List 1: `sp(P)` gives `P` a new
/// `prototype`, so the next `new P` misses the handler and `miss` refreshes it (shape, field,
/// count); the `new P` after that hits.
const STEPS: [&[(&str, &str)]; 2] = [
    &[("mk", "D"), ("mk", "D"), ("mk", "P")],
    &[
        ("mk", "P"),
        ("mk", "P"),
        ("sp", "P"),
        ("mk", "P"),
        ("mk", "P"),
    ],
];

/// Runs `steps` (calls from Rust) with no GC between the calls; gives the results, the site
/// text after each step, the GC count change and the log.
#[allow(clippy::type_complexity)]
fn run_steps(
    d: Dispatch,
    t1: bool,
    ctors: Ctors,
    steps: &'static [(&'static str, &'static str)],
) -> (Vec<String>, Vec<String>, u64, Vec<(u32, Opcode, Kind)>) {
    guarded(move || {
        CTORS.set(ctors);
        JUMPS.set(Jumps::Stay);
        UNWINDS.set(Unwinds::Frame);
        FAULT.set(Fault::None);
        let slot = mk_site();
        let mut iso = loaded(d, false, t1);
        iso.collect_garbage();
        LOG.with(|l| l.borrow_mut().clear());
        let before = iso.gc_stats().collections;
        let mut results = Vec::new();
        let mut sites = Vec::new();
        for &(f, c) in steps {
            results.push(call_raw(&mut iso, f, Some(c), None));
            sites.push(site_text(&iso, slot).0);
        }
        let gcs = iso.gc_stats().collections - before;
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        (
            results,
            sites,
            gcs,
            LOG.with(|l| l.borrow_mut().split_off(0)),
        )
    })
}

/// Entry 20 leaves the construct site of `mk` in the T0 state on the other two branches of
/// `construct_ic::miss` too: the monomorphic, not cached state (`new D`) and the refresh of
/// the handler after a change of `P.prototype` ([`STEPS`]). The results and the site text
/// after each step are the T0 ones (no GC in any run). The T0 texts show that each branch ran.
/// Through `call_any` the site misses that state, so this test can fail.
#[test]
fn t1_entries_construct_site_other_branches_are_the_t0_state() {
    let derived = "throw TypeError: Derived constructors may only return object or undefined";
    // List 1, T0: (count, prototype of the handler's shape) after each step.
    let refresh = [(1, "now"), (1, "now"), (1, "old"), (2, "now"), (2, "now")];
    for &d in Dispatch::ALL {
        for (i, steps) in STEPS.into_iter().enumerate() {
            let label = format!("{} steps {i}", d.name());
            let (want, want_sites, gcs0, _) = run_steps(d, false, Ctors::Entry, steps);
            let (got, sites, gcs1, log) = run_steps(d, true, Ctors::Entry, steps);
            let (ctl, ctl_sites, gcs2, _) = run_steps(d, true, Ctors::CallAny, steps);
            assert_eq!((gcs0, gcs1, gcs2), (0, 0, 0), "{label}: no GC in the runs");
            if i == 0 {
                assert_eq!(want, [derived, derived, "2"], "{label}: T0");
                assert_eq!(
                    want_sites,
                    ["D: int32 1", "D: int32 2", "hole: int32 3"],
                    "{label}: T0"
                );
            } else {
                assert_eq!(want, ["2", "2", "undefined", "2", "2"], "{label}: T0");
                assert_eq!(want_sites.len(), refresh.len(), "{label}: {want_sites:?}");
                for (s, (c, p)) in want_sites.iter().zip(refresh) {
                    assert!(
                        s.starts_with("P: handler kind")
                            && s.contains(&format!(" count {c} "))
                            && s.ends_with(&format!(" proto {p}")),
                        "{label}: T0: {want_sites:?}"
                    );
                }
            }
            assert_eq!(got, want, "{label}: T1");
            assert_eq!(sites, want_sites, "{label}: the site state");
            // Each `new` of mk ran through entry 20, with no frame push.
            let got_kinds: Vec<Kind> = log
                .iter()
                .filter(|e| e.0 == MK_K && e.1 == Opcode::Construct)
                .map(|e| e.2)
                .collect();
            let want_kinds: Vec<Kind> = steps
                .iter()
                .filter(|s| s.0 == "mk")
                .map(|s| {
                    if s.1 == "D" {
                        Kind::Escape
                    } else {
                        Kind::Plain
                    }
                })
                .collect();
            assert_eq!(got_kinds, want_kinds, "{label}: {log:?}");
            assert_eq!(ctl, want, "{label}: call_any");
            assert_ne!(
                ctl_sites, want_sites,
                "{label}: call_any misses the site state"
            );
        }
    }
}

/// The calls of the runs test: (function, constructor argument).
const RUNS: [(&str, &str); 7] = [
    ("mk", "P"),
    ("mk", "Q"),
    ("mkt", "D"),
    ("mkt", "E"),
    ("cd", "D"),
    ("cd", "E"),
    ("mk", "P"),
];

/// Entry 20 gives the T0 result of each construct, under every dispatch, with GC stress on
/// and off, with each jump mode: a hit and a cold construct, a derived constructor that
/// returns null (the TypeError, thrown at the `Construct` after the callee frame popped) and
/// a constructor that throws, each with the handler in the T1 frame (`mkt`) and in a T0
/// caller (`cd`). The heap checks after each call.
#[test]
fn t1_entries_construct_runs_give_the_t0_results() {
    let derived = "error TypeError: Derived constructors may only return object or undefined";
    let want = ["2", "3", derived, "9", derived, "9", "2"];
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            for jumps in [Jumps::Stay, Jumps::Leave] {
                let label = format!("{} stress={stress} {jumps:?}", d.name());
                let (t0, t1, log) = guarded(move || {
                    CTORS.set(Ctors::Entry);
                    JUMPS.set(jumps);
                    UNWINDS.set(Unwinds::Frame);
                    FAULT.set(Fault::None);
                    let run = |t1: bool| {
                        let mut iso = loaded(d, stress, t1);
                        LOG.with(|l| l.borrow_mut().clear());
                        let r: Vec<String> = RUNS
                            .iter()
                            .map(|&(f, c)| call(&mut iso, f, Some(c), None))
                            .collect();
                        (r, LOG.with(|l| l.borrow_mut().split_off(0)))
                    };
                    let (t0, _) = run(false);
                    let (t1, log) = run(true);
                    (t0, t1, log)
                });
                assert_eq!(t0, want, "{label}: T0");
                assert_eq!(t1, want, "{label}: T1");
                assert!(
                    log.iter().all(|e| e.2 != Kind::Push && e.2 != Kind::Below),
                    "{label}: {log:?}"
                );
                // mkt(E): the handler of mkt (a jump in the frame); mkt(D) too.
                let mkt: Vec<Kind> = log
                    .iter()
                    .filter(|e| e.0 == 6 && e.1 == Opcode::Construct)
                    .map(|e| e.2)
                    .collect();
                assert_eq!(mkt, [Kind::Jump, Kind::Jump], "{label}: {log:?}");
            }
        }
    }
}

/// Entry 20 at an instruction that is not a `Construct` (offset 0 of `mk`, an `LdaSmi`) is an
/// internal error; the next call runs.
#[test]
fn t1_entries_construct_refuses_another_opcode() {
    for &d in Dispatch::ALL {
        let r = guarded(move || {
            CTORS.set(Ctors::Entry);
            JUMPS.set(Jumps::Stay);
            UNWINDS.set(Unwinds::Frame);
            let mut iso = loaded(d, false, true);
            FAULT.set(Fault::ConstructAt(MK_K));
            let bad = call(&mut iso, "mk", Some("P"), None);
            FAULT.set(Fault::None);
            (bad, call(&mut iso, "mk", Some("P"), None))
        });
        let want = (
            "throw Error: ep9 internal error: native code passed opcode LdaSmi at bytecode \
             offset 0 to the construct entry"
                .to_string(),
            "2".to_string(),
        );
        assert_eq!(r, want, "{}", d.name());
    }
}

// ---- entry 21 ------------------------------------------------------------------------------

/// Entry 21 stops at its frame: a throw at the bottom of `levels` nested T1 frames (`r(n)`
/// down to `r(0)`) with the handler below them calls the throw seam once per level, and each
/// call walks 1 frame: `levels` steps. Entry 7 walks from each level down to the handler:
/// `levels * (levels + 1) / 2` steps. The results are the T0 results. `cr()` has 51 levels
/// (`r(50)` to `r(0)`) under a T0 handler; `cm()` and `m(20)` have 21 under the T1 handler of
/// `m`, whose own throw seam finds it in its frame (0 steps); `hh()` has the handler in its
/// frame (0 steps).
#[test]
fn t1_entries_unwind_frame_walks_one_frame_per_level() {
    // A T0 call of a T1 function enters its T1 code, but not always in a `spike-native`
    // build: there T0 may run the bytecode of a native callee (Spike B, D4), so the count of a
    // T0 caller is not checked there (`None`). Calls from Rust enter it always.
    let t0_enters = !cfg!(feature = "spike-native");
    let tri = |n: u64| n * (n + 1) / 2;
    let calls: [(&str, Option<i32>, &str, Option<u64>); 4] = [
        ("cr", None, "8", t0_enters.then_some(51)),
        ("cm", None, "9", t0_enters.then_some(21)),
        ("m", Some(20), "9", Some(21)),
        ("hh", None, "10", Some(0)),
    ];
    for &d in Dispatch::ALL {
        for unwinds in [Unwinds::Frame, Unwinds::Old] {
            let label = format!("{} {unwinds:?}", d.name());
            let (t0, t1, walked) = guarded(move || {
                CTORS.set(Ctors::Entry);
                JUMPS.set(Jumps::Stay);
                UNWINDS.set(unwinds);
                FAULT.set(Fault::None);
                let mut iso = loaded(d, false, false);
                let t0: Vec<String> = calls
                    .iter()
                    .map(|&(f, n, _, _)| call(&mut iso, f, None, n))
                    .collect();
                let mut iso = loaded(d, false, true);
                let mut t1 = Vec::new();
                let mut walked = Vec::new();
                for &(f, n, _, _) in &calls {
                    WALKED.set(0);
                    t1.push(call(&mut iso, f, None, n));
                    walked.push(WALKED.get());
                }
                (t0, t1, walked)
            });
            let want: Vec<&str> = calls.iter().map(|c| c.2).collect();
            assert_eq!(t0, want, "{label}: T0");
            assert_eq!(t1, want, "{label}: T1");
            for (c, got) in calls.iter().zip(walked) {
                let Some(levels) = c.3 else {
                    continue;
                };
                let want = match unwinds {
                    Unwinds::Frame => levels,
                    Unwinds::Old => tri(levels),
                };
                assert_eq!(got, want, "{label}: {}", c.0);
            }
        }
    }
}

/// Entry 21 with nothing pending (the throw seam at offset 0 of `hh`, before its `try`) throws
/// an internal error, which leaves the frame; the next call runs.
#[test]
fn t1_entries_unwind_frame_with_nothing_pending_is_an_internal_error() {
    for &d in Dispatch::ALL {
        let r = guarded(move || {
            CTORS.set(Ctors::Entry);
            JUMPS.set(Jumps::Stay);
            UNWINDS.set(Unwinds::Frame);
            let mut iso = loaded(d, false, true);
            FAULT.set(Fault::UnwindAt(HH_K));
            let bad = call(&mut iso, "hh", None, None);
            FAULT.set(Fault::None);
            (bad, call(&mut iso, "hh", None, None))
        });
        let want = (
            "throw Error: ep9 internal error: native code unwinds at offset 0 with no exception"
                .to_string(),
            "10".to_string(),
        );
        assert_eq!(r, want, "{}", d.name());
    }
}
