//! Tests of the T1 CALL car (the S4 design section 5 and section 16; the plan of the car):
//! the code form byte of the dispatch slot, the stub bytes 0xFD (ENTER) and 0xFB (RESUME),
//! the T0 push of a form T callee, the stub-byte walk rule and RuntimeTable entry 22
//! `call_push`. Every test name starts with `t1_call_`.
//!
//! | Tests | What they show |
//! |---|---|
//! | `t1_call_slot_*` | the form byte: offset 1, between kind (0) and entry (8); `install` writes form N, `install_form` the form it gets, `uninstall_code` gives form N |
//! | `t1_call_install_*` | `InstallError::Form`: form T with an AOT kind, and any form T on Windows; a refusal changes no slot and no registry entry |
//! | `t1_call_stub_*` | the stub bytes: 0xFD ENTER and 0xFB RESUME are no opcode, each threaded table has a handler for each, and a byte >= 0xFB is a stub (the walk rule) |
//! | `t1_call_t0_*` | a form T callee (Rust code with the T0 handler ABI, below) gets the T0 result on every call shape (`Call*` with 0, 1, 2 and a list of arguments, `CallProperty*`, `CallAnyReceiver`, `CallWithSpread`, a forwarded `call` and `apply`, `new`, `new` with a spread, a throw caught in the T0 caller and one not caught); a threaded dispatch runs its code through the ENTER stub with a T0 push (no Rust entry), the match loop runs its bytecode (D4); with the human fast paths on and off, the forwards take the T0 path (a64 `call_fast`, x86-64 `forward_or_call`) and the `slow::call` forward |
//! | `t1_call_class_constructor_*` | a call (not `new`) of a class constructor with a form T slot throws its TypeError on every call shape; its code never runs |
//! | `t1_call_from_rust_*` | a call from Rust (`call_with`) and a `call_any` of form N code run a form T callee in one nested run through the ENTER stub (its frame returns to the Exit stub); result and exception as T0 |
//! | `t1_call_marker_*` | a frame whose return pc is a resume marker (a static `[0xFB, ..]`): `error::unwind` finds the handler of the caller through its offset slot, or goes on to the Exit stub; `error::capture` gives the caller's call site; a construct stub frame that returns to a marker throws the error of a derived constructor's result at the caller's `Construct` (its handler catches it) |
//! | `t1_call_match_resume` | the match loop: a callee frame that returns to a resume marker; the caller goes on after its call (D-6) with the T0 result |
//! | `t1_call_push_*` | RuntimeTable entry 22 `call_push` from form T code: a push (a T0, form T, bound or `new` callee: result 0, the callee's start in `Cx::out_*`, the lowest new frame returns to the marker R), a call that runs to its end (host, form N, another realm: the result), a throw (the handler in the frame, or the `Exit` stub), a full VM stack; the record runs once in the window; budget 0 runs the poll; debug builds refuse a bad offset, another opcode and a resume address with no marker; such an internal error walks on to the handler of a T0 caller |
//!
//! The form T code of these tests is Rust with the T0 handler ABI (`interp::Handler`): it does
//! what the bytecode of its function does, counts its runs ([`RUNS`]), and leaves as form T
//! code leaves: a return pops the frame and jumps to `cx.table[*ret]` with the caller frame; a
//! throw calls entry 7 `unwind` and jumps to `cx.table[*out_pc]` with `Cx::out_fp`. Debug
//! builds have no tail calls, so these jumps are calls there (the guard runs each test on a
//! 512 MiB stack).

use ep9_bytecode::{FunctionCode, FunctionId, VerifiedUnit};

use crate::dispatch::{CodeRegistry, DispatchKind, DispatchSlot, FORM_NESTED, FORM_THREADED};
use crate::native::{InstallError, form_ok, install_code, install_code_form, uninstall_code};
use crate::tests::{Asm, config, isolate, meta, unit};
use crate::tier::CodeForm;
use crate::unit::FunctionInfo;
use crate::{Dispatch, Isolate};

// ---- the program ---------------------------------------------------------------------------

/// `function f() { return 1 }` as the global `f`.
fn program() -> VerifiedUnit {
    let mut f = Asm::new(meta("f", 0, 0, 0, 0));
    f.b.lda_smi(1).return_();
    let fns: [(&str, FunctionCode); 1] = [("f", f.finish())];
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

/// An isolate that ran [`program`].
fn loaded(d: Dispatch) -> Isolate {
    let mut iso = isolate(config(d, false));
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "t1c.js").map(|_| ()))
        .unwrap();
    iso
}

/// The FunctionInfo of the global function `name`.
fn info<'i>(iso: &'i Isolate, name: &str) -> &'i FunctionInfo {
    let f = iso.global_raw(name).unwrap().to_bits();
    assert!(crate::object::is_function(f), "{name}");
    crate::object::function_info(f)
}

/// The byte at offset `at` of the slot `s`, read as the call path reads it (a byte load).
fn slot_byte(s: &DispatchSlot, at: usize) -> u8 {
    // SAFETY: `at` < 16, the size of the slot; a slot byte is a plain u8 (a `Cell<u8>` or
    // padding-free part of the `entry` word), and nothing writes the slot during the read.
    unsafe { core::ptr::from_ref(s).cast::<u8>().add(at).read() }
}

/// Fake code starts: the registry only names ranges; no test here calls the code.
static TEXT: [u8; 64] = [0; 64];

fn text_at(i: usize) -> usize {
    core::ptr::from_ref(&TEXT[i]).addr()
}

// ---- the slot ------------------------------------------------------------------------------

#[test]
fn t1_call_slot_form_byte() {
    assert_eq!(DispatchSlot::KIND_OFFSET, 0);
    assert_eq!(DispatchSlot::FORM_OFFSET, 1);
    assert_eq!(DispatchSlot::ENTRY_OFFSET, 8);
    assert_eq!(core::mem::size_of::<DispatchSlot>(), 16);
    assert_eq!((FORM_NESTED, FORM_THREADED), (0, 1));
    assert_eq!((CodeForm::Nested.byte(), CodeForm::Threaded.byte()), (0, 1));

    let s = DispatchSlot::new(DispatchKind::Interp, 0x1000);
    assert_eq!((s.form(), slot_byte(&s, 1)), (FORM_NESTED, 0));
    s.install_form(DispatchKind::Baseline, 0x2000, FORM_THREADED);
    assert_eq!(
        (
            s.kind(),
            s.form(),
            s.entry(),
            slot_byte(&s, 0),
            slot_byte(&s, 1)
        ),
        (Some(DispatchKind::Baseline), FORM_THREADED, 0x2000, 1, 1)
    );
    // `install` (the pub writer) writes form N.
    s.install(DispatchKind::Baseline, 0x3000);
    assert_eq!((s.form(), slot_byte(&s, 1)), (FORM_NESTED, 0));
    s.install_form(DispatchKind::Baseline, 0x2000, FORM_THREADED);
    s.install(DispatchKind::Interp, 0x1000);
    assert_eq!(
        (s.kind(), s.form()),
        (Some(DispatchKind::Interp), FORM_NESTED)
    );
    assert_eq!(DispatchSlot::empty().form(), FORM_NESTED);

    // An installed function: install_code_form writes T, uninstall_code gives N.
    let iso = loaded(Dispatch::DEFAULT);
    let fi = info(&iso, "f");
    let n = iso.rt.registry.borrow().len();
    assert_eq!(
        (fi.slot.kind(), fi.slot.form()),
        (Some(DispatchKind::Interp), 0)
    );
    let at = text_at(0);
    if form_ok(DispatchKind::Baseline, CodeForm::Threaded).is_ok() {
        // SAFETY: no call of `f` runs while the fake range is installed.
        let e = unsafe {
            install_code_form(
                &iso.rt,
                fi,
                DispatchKind::Baseline,
                CodeForm::Threaded,
                at..at + 1,
            )
        }
        .unwrap();
        assert_eq!((e.kind, e.start), (DispatchKind::Baseline, at));
        assert_eq!((fi.slot.kind_byte(), fi.slot.form()), (1, FORM_THREADED));
        assert_eq!(fi.slot.entry(), at);
        uninstall_code(&iso.rt, fi).unwrap();
        assert_eq!(
            (fi.slot.kind(), fi.slot.form()),
            (Some(DispatchKind::Interp), 0)
        );
        assert_eq!(fi.slot.entry(), fi.code.addr());
    }
    // install_code is form N.
    // SAFETY: as above.
    unsafe { install_code(&iso.rt, fi, DispatchKind::Baseline, at..at + 1) }.unwrap();
    assert_eq!((fi.slot.kind_byte(), fi.slot.form()), (1, FORM_NESTED));
    uninstall_code(&iso.rt, fi).unwrap();
    assert_eq!(iso.rt.registry.borrow().len(), n);
}

#[test]
fn t1_call_install_refuses_a_wrong_form() {
    use CodeForm::{Nested, Threaded};
    use DispatchKind::{AotBaseline, Baseline};
    let threaded_baseline = if cfg!(windows) {
        Err(InstallError::Form(Threaded))
    } else {
        Ok(())
    };
    assert_eq!(form_ok(Baseline, Nested), Ok(()));
    assert_eq!(form_ok(AotBaseline, Nested), Ok(()));
    assert_eq!(form_ok(Baseline, Threaded), threaded_baseline);
    assert_eq!(
        form_ok(AotBaseline, Threaded),
        Err(InstallError::Form(Threaded))
    );

    let iso = loaded(Dispatch::DEFAULT);
    let fi = info(&iso, "f");
    let n = iso.rt.registry.borrow().len();
    let at = text_at(1);
    let refused: &[DispatchKind] = if cfg!(windows) {
        &[Baseline, AotBaseline]
    } else {
        &[AotBaseline]
    };
    for &kind in refused {
        // SAFETY: refused before anything changes; no call of `f` runs.
        let r = unsafe { install_code_form(&iso.rt, fi, kind, Threaded, at..at + 1) };
        assert_eq!(r, Err(InstallError::Form(Threaded)), "{kind:?}");
        assert_eq!(
            (fi.slot.kind(), fi.slot.form()),
            (Some(DispatchKind::Interp), 0)
        );
        assert_eq!(fi.slot.entry(), fi.code.addr());
        assert_eq!(iso.rt.registry.borrow().len(), n);
    }
    // The other refusals keep their order: a wrong kind is `Kind`, before the form.
    // SAFETY: refused before anything changes.
    let r = unsafe { install_code_form(&iso.rt, fi, DispatchKind::Opt, Nested, at..at + 1) };
    assert_eq!(r, Err(InstallError::Kind(DispatchKind::Opt)));
}

// ---- the stub bytes ------------------------------------------------------------------------

#[test]
fn t1_call_stub_bytes() {
    use crate::interp::{
        Dispatch as D, FIRST_STUB, MARKER_LEN, OP_ENTER_NATIVE, OP_RESUME_NATIVE, is_stub_byte,
    };
    assert_eq!(
        (OP_ENTER_NATIVE, OP_RESUME_NATIVE, FIRST_STUB),
        (0xFD, 0xFB, 0xFB)
    );
    assert_eq!(MARKER_LEN, if cfg!(target_arch = "x86_64") { 1 } else { 4 });
    for b in 0..=255u8 {
        let op = ep9_bytecode::Opcode::from_u8(b);
        assert_eq!(is_stub_byte(b), b >= 0xFB, "{b:#x}");
        assert!(
            !(is_stub_byte(b) && op.is_some()),
            "{b:#x} is a stub and an opcode"
        );
    }
    // Each threaded table has its own handler for 0xFD and 0xFB, not the BadOpcode handler of
    // a byte that is no opcode (0xFA).
    for d in D::ALL.iter().copied().filter(|&d| d != D::Match) {
        for f in [crate::exec::Feedback::FULL, crate::exec::Feedback::ICS_ONLY] {
            let t = d.table(f);
            let bad = t[0xFA] as usize;
            assert_ne!(t[0xFD] as usize, bad, "{d:?} {f:?} 0xFD");
            assert_ne!(t[0xFB] as usize, bad, "{d:?} {f:?} 0xFB");
            assert_ne!(t[0xFD] as usize, t[0xFB] as usize, "{d:?} {f:?}");
        }
    }
}

// ---- form T code in Rust (the T0 handler ABI) ----------------------------------------------

use ep9_bytecode::{FunctionFlags, FunctionKind, HandlerKind, Opcode, RegisterList};

use crate::error::FrameRef;
use crate::frame::{UNDEFINED, int32_bits, native_of, native_ptr, slot};
use crate::interp::{Cx, EXIT_STUB};
use crate::layout::{self, NativeCx, RtFn0, RtFn1};
use crate::{Exception, Value};

thread_local! {
    /// (runs, runs whose frame returns to the Exit stub) of the form T code of this thread.
    static RUNS: core::cell::Cell<(u32, u32)> = const { core::cell::Cell::new((0, 0)) };
}

/// Counts a run of form T code in the frame `fp`.
fn count_run(fp: *mut u64) {
    let exit = core::ptr::eq(FrameRef(fp).return_pc(), EXIT_STUB.as_ptr());
    RUNS.with(|r| {
        let (n, e) = r.get();
        r.set((n + 1, e + u32::from(exit)));
    });
}

/// Takes the counts of [`RUNS`].
fn take_runs() -> (u32, u32) {
    RUNS.with(|r| r.replace((0, 0)))
}

/// Runs `f` on a thread with a 512 MiB stack; fails the test if it has no result after 60 s
/// (the time guard), and with the thread's panic if it panics.
fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(60)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Disconnected) => match t.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the thread sent no result and did not panic"),
        },
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after 60 s"),
    }
}

/// The return seam of form T code: pop the frame `fp`, jump to the handler of its return pc.
///
/// # Safety
/// `fp` is the live frame of form T code that a T0 push or a Rust entry made.
unsafe fn ret_seam(cx: &mut Cx, fp: *mut u64, acc: u64) -> u64 {
    // SAFETY: caller contract: header slots of a live frame.
    let (ret, caller) = unsafe {
        (
            native_ptr::<u8>(*fp.offset(slot::RETURN_PC)),
            native_ptr::<u64>(*fp.offset(slot::CALLER_FP)),
        )
    };
    // SAFETY: a return pc is an instruction start or a VM stub; its handler takes this state.
    unsafe {
        let h = cx.table[*ret as usize];
        h(cx, ret, caller, acc)
    }
}

/// The leave seam of form T code: jump to `cx.table[*out_pc]` with `Cx::out_fp`.
///
/// # Safety
/// An entry just set `Cx::out_fp` and `Cx::out_pc`.
unsafe fn leave_seam(cx: &mut Cx, acc: u64) -> u64 {
    let (fp, pc) = (cx.out_fp, cx.out_pc);
    // SAFETY: caller contract.
    unsafe {
        let h = cx.table[*pc as usize];
        h(cx, pc, fp, acc)
    }
}

/// Entry `rt` of the inline table copy of the Cx at `cx`.
///
/// # Safety
/// `cx` is a live Cx; `rt` is a `layout::RT_*` offset of an entry of type `T`.
unsafe fn entry<T: Copy>(cx: *mut NativeCx, rt: usize) -> T {
    // SAFETY: caller contract: the inline copy holds the process table's function pointers.
    unsafe {
        cx.cast::<u8>()
            .add(layout::CX_RT_INLINE + rt)
            .cast::<T>()
            .read()
    }
}

/// The offset of the first `op` in the bytecode of the frame `fp`.
fn offset_of_op(fp: *mut u64, op: Opcode) -> u32 {
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let mut off = 0;
    loop {
        let insn = ep9_bytecode::decode_at(code, off).expect("verified code");
        if insn.opcode == op {
            return off;
        }
        off += insn.size();
    }
}

/// The throw seam of form T code at the `Throw` of its frame `fp`: entry 4 `throw`, entry 7
/// `unwind` (the full walk, plan D-5), then the leave seam.
///
/// # Safety
/// `fp` is the live frame of form T code.
unsafe fn throw_seam(cx: &mut Cx, fp: *mut u64, v: u64) -> u64 {
    let off = offset_of_op(fp, Opcode::Throw);
    let ncx = core::ptr::from_mut(cx).cast::<NativeCx>();
    // SAFETY: the entries of the inline table with this code's Cx, frame and offset.
    let a = unsafe {
        let throw: RtFn1 = entry(ncx, layout::RT_THROW);
        assert_eq!(throw(ncx, fp, off, v), 0, "throw gives 0");
        let unwind: RtFn0 = entry(ncx, layout::RT_UNWIND);
        unwind(ncx, fp, off)
    };
    // SAFETY: `unwind` set the next state.
    unsafe { leave_seam(cx, a) }
}

/// `k(x) { return x }`.
unsafe fn body_k(cx: &mut Cx, _pc: *const u8, fp: *mut u64, _acc: u64) -> u64 {
    count_run(fp);
    // SAFETY: parameter 0 of the live frame (a missing argument is undefined there).
    let x = unsafe { *fp.offset(slot::PARAM0) };
    // SAFETY: `fp` is the frame of this code.
    unsafe { ret_seam(cx, fp, x) }
}

/// `kt(x) { throw x }`.
unsafe fn body_kt(cx: &mut Cx, _pc: *const u8, fp: *mut u64, _acc: u64) -> u64 {
    count_run(fp);
    // SAFETY: parameter 0 of the live frame.
    let x = unsafe { *fp.offset(slot::PARAM0) };
    // SAFETY: `fp` is the frame of this code.
    unsafe { throw_seam(cx, fp, x) }
}

/// `K(x) { return undefined }` (a construct gives the receiver), and the class constructor
/// `C` of [`t1_call_class_constructor_throws`] (it never runs there).
unsafe fn body_ctor(cx: &mut Cx, _pc: *const u8, fp: *mut u64, _acc: u64) -> u64 {
    count_run(fp);
    // SAFETY: `fp` is the frame of this code.
    unsafe { ret_seam(cx, fp, UNDEFINED) }
}

/// The resume marker R of form T code (the `0xFB` byte first; aarch64 `udf #0xFB` is
/// `FB 00 00 00`). The tests below only read it: no code jumps to it.
static MARKER: [u8; 8] = [0xFB, 0, 0, 0, 0, 0, 0, 0];

thread_local! {
    /// The call site offsets of the caller frame that `error::capture` gave in [`body_kw`]:
    /// (with the bytecode return pc, with the resume marker as return pc).
    static SITES: core::cell::Cell<(Option<u32>, Option<u32>)> =
        const { core::cell::Cell::new((None, None)) };
}

/// The source offset of the call site in the second frame of the stack (the caller of the
/// top frame), from `error::capture`.
fn caller_site(cx: &Cx) -> Option<u32> {
    let mut sites = vec![];
    crate::error::capture(cx.rt(), 2, |_, site| sites.push(site.map(|s| s.offset)));
    sites.get(1).copied().flatten()
}

/// `kw(x) { throw x }` as code that a form T caller called: the caller wrote its offset slot
/// (the offset of its call), and the return pc of this frame is a resume marker. The code
/// writes both itself (the caller here is T0 code), then throws.
unsafe fn body_kw(cx: &mut Cx, _pc: *const u8, fp: *mut u64, _acc: u64) -> u64 {
    count_run(fp);
    let caller = FrameRef(fp).caller().0;
    let off = offset_of_op(caller, Opcode::CallUndefinedReceiver1);
    cx.rt().stack().set_fp(fp);
    let before = caller_site(cx);
    // SAFETY: header slots of the live frames `fp` and `caller`.
    unsafe {
        *caller.offset(slot::BYTECODE_OFFSET) = int32_bits(off as i32);
        *fp.offset(slot::RETURN_PC) = native_of(MARKER.as_ptr());
    }
    let after = caller_site(cx);
    SITES.with(|s| s.set((before, after)));
    // SAFETY: parameter 0 of the live frame; `fp` is the frame of this code.
    unsafe { throw_seam(cx, fp, *fp.offset(slot::PARAM0)) }
}

/// The form T entries of the bodies above, with the handler ABI of the target.
macro_rules! form_t {
    ($($name:ident = $body:ident;)*) => {$(
        #[cfg(all(target_arch = "x86_64", panic = "unwind"))]
        unsafe extern "sysv64-unwind" fn $name(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
            // SAFETY: the handler contract (caller).
            unsafe { $body(cx, pc, fp, acc) }
        }
        #[cfg(all(target_arch = "x86_64", not(panic = "unwind")))]
        unsafe extern "sysv64" fn $name(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
            // SAFETY: the handler contract (caller).
            unsafe { $body(cx, pc, fp, acc) }
        }
        #[cfg(not(target_arch = "x86_64"))]
        unsafe fn $name(cx: &mut Cx, pc: *const u8, fp: *mut u64, acc: u64) -> u64 {
            // SAFETY: the handler contract (caller).
            unsafe { $body(cx, pc, fp, acc) }
        }
    )*};
}

form_t! {
    t_k = body_k;
    t_kt = body_kt;
    t_ctor = body_ctor;
    t_kw = body_kw;
}

/// `cf(g, n) { return g(n) }` as form N code (the `NativeEntry` ABI): its call is a
/// `call_any` (0: an exception is pending, and so is the result).
unsafe fn body_cf(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    let off = offset_of_op(fp, Opcode::CallUndefinedReceiver1);
    // SAFETY: the entry of the inline table with this code's Cx, frame and offset.
    unsafe {
        let call_any: RtFn1 = entry(cx, layout::RT_CALL_ANY);
        call_any(cx, fp, off, UNDEFINED)
    }
}

#[cfg(target_arch = "x86_64")]
unsafe extern "sysv64" fn n_cf(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: the NativeEntry contract (caller).
    unsafe { body_cf(cx, fp) }
}
#[cfg(not(target_arch = "x86_64"))]
unsafe extern "C" fn n_cf(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: the NativeEntry contract (caller).
    unsafe { body_cf(cx, fp) }
}

// ---- the programs --------------------------------------------------------------------------

/// A host function in the form of `Function.prototype.call` (as `tests::calls`): a call of it
/// with a bytecode function as receiver is forwarded (`slow::call` forward, and after its first
/// run, which records it, `call::forward_frame` on the T0 path).
fn fcall<'s>(
    cx: &mut crate::Cx<'s>,
    this: crate::Local<'s>,
    args: crate::Args<'s>,
    _nt: crate::Local<'s>,
) -> crate::JsResult<crate::Local<'s>> {
    if !this.is_callable() {
        return Err(cx.throw_type_error("fcall: not callable"));
    }
    cx.forward_call(args)
}

/// A host function in the form of `Function.prototype.apply`.
fn fapply<'s>(
    cx: &mut crate::Cx<'s>,
    this: crate::Local<'s>,
    args: crate::Args<'s>,
    _nt: crate::Local<'s>,
) -> crate::JsResult<crate::Local<'s>> {
    if !this.is_callable() {
        return Err(cx.throw_type_error("fapply: not callable"));
    }
    cx.forward_apply(args)
}

/// `hid(x)`: x (a host callee that runs to its end).
fn hid<'s>(
    _cx: &mut crate::Cx<'s>,
    _this: crate::Local<'s>,
    args: crate::Args<'s>,
    _nt: crate::Local<'s>,
) -> crate::JsResult<crate::Local<'s>> {
    Ok(args.get(0))
}

thread_local! {
    /// [`mark`] writes the resume marker (else it does nothing).
    static MARK: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    /// [`mark`] writes the resume marker into the construct stub frame below the frame that
    /// called it; the count of these writes.
    static MARK_STUB: core::cell::Cell<(bool, u32)> = const { core::cell::Cell::new((false, 0)) };
}

/// `mark()`: when [`MARK`] is set, makes the frame that called it return to the resume marker
/// as a form T caller would: the caller of that frame gets the offset of its call in its
/// offset slot, and the frame gets [`MARKER`] as return pc. When [`MARK_STUB`] is set, the
/// frame that called it is a constructor that `new` pushed: the construct stub frame below it
/// gets [`MARKER`] as return pc, and the caller of the stub the offset of its `Construct`, as
/// entry 22 and form T code do for a `new` in form T code.
fn mark<'s>(
    cx: &mut crate::Cx<'s>,
    _this: crate::Local<'s>,
    _args: crate::Args<'s>,
    _nt: crate::Local<'s>,
) -> crate::JsResult<crate::Local<'s>> {
    let (stub_mode, n) = MARK_STUB.with(|m| m.get());
    if stub_mode {
        let host = FrameRef(cx.inner().rt().stack().fp());
        let stub = host.caller().caller();
        let caller = stub.caller().0;
        assert!(core::ptr::eq(stub.info(), &*cx.inner().rt().construct_stub));
        let off = offset_of_op(caller, Opcode::Construct);
        // SAFETY: header slots of the live frames below the host frame.
        unsafe {
            *caller.offset(slot::BYTECODE_OFFSET) = int32_bits(off as i32);
            *stub.0.offset(slot::RETURN_PC) = native_of(MARKER.as_ptr());
        }
        MARK_STUB.with(|m| m.set((true, n + 1)));
    }
    if MARK.with(|m| m.get()) {
        let host = FrameRef(cx.inner().rt().stack().fp());
        let callee = host.caller().0;
        let caller = FrameRef(callee).caller().0;
        let off = offset_of_op(caller, Opcode::CallUndefinedReceiver1);
        // SAFETY: header slots of the live frames below the host frame.
        unsafe {
            *caller.offset(slot::BYTECODE_OFFSET) = int32_bits(off as i32);
            *callee.offset(slot::RETURN_PC) = native_of(MARKER.as_ptr());
        }
    }
    Ok(crate::Local::undefined())
}

/// [`fcall`], [`fapply`], [`mark`] and [`hid`] as the definitions of a builtin table, installed as
/// globals: a forwarder records only a function made from a table definition. The 2 forwarders have the
/// mark of `apply` and `call`.
pub(super) static HOST: crate::BuiltinTable = crate::BuiltinTable::new(
    "t1c-host",
    &[crate::BuiltinModule {
        name: "t1c-host",
        block: 104,
        defs: &[
            crate::BuiltinDef::method("fcall", 1, fcall),
            crate::BuiltinDef::method("fapply", 2, fapply),
            crate::BuiltinDef::method("mark", 0, mark),
            crate::BuiltinDef::method("hid", 1, hid),
        ],
        intrinsics: &[],
        props: &[crate::ObjectProps {
            target: crate::IntrinsicId::GlobalObject,
            props: &[
                crate::PropDef::method(crate::PropKey::Str("fcall"), 0),
                crate::PropDef::method(crate::PropKey::Str("fapply"), 1),
                crate::PropDef::method(crate::PropKey::Str("mark"), 2),
                crate::PropDef::method(crate::PropKey::Str("hid"), 3),
            ],
        }],
    }],
)
.with_leaves(&super::calls::FORWARD_MARKS);

/// The call shapes of a caller `(n) => ...` of the global `g`.
#[derive(Clone, Copy, Debug)]
enum Shape {
    /// `g()`
    U0,
    /// `g(n)`
    U1,
    /// `g(n, n)`
    U2,
    /// `g(n, n, n)` (`CallUndefinedReceiver`, a list)
    UL,
    /// `O.g()`
    P0,
    /// `O.g(n)`
    P1,
    /// `O.g(n, n)`
    P2,
    /// `O.g(n, n, n)` (`CallProperty`, a list)
    PL,
    /// `g(n)` as `CallAnyReceiver` (receiver undefined)
    Any,
    /// `g(...[])`
    Spread,
    /// `g.fcall(undefined, n)`: a forwarded call
    Fwd,
    /// `g.fapply(null, undefined)`: a forwarded apply, 0 arguments
    Apply,
    /// `try { return g(n) } catch (e) { return e + 2 }`
    Try,
    /// `new g(n)`
    New,
    /// `new g(...[])`
    NewSpread,
    /// `g(n) + 10` (for the match-resume test)
    Add,
}

/// The caller `name(n)` that calls the global `g` in `shape`; the call has the source
/// position 77.
fn caller(name: &str, shape: Shape, g: &str) -> FunctionCode {
    let mut a = Asm::new(meta(name, 1, 0, 0, 100));
    let n = a.b.parameter(0);
    let l = a.b.new_register_list(3);
    let o = a.b.new_register();
    let f = a.f;
    let list = |k: u32| RegisterList::new(l.get(0).local_index().unwrap(), k);
    let (start, end, handler) = (a.b.new_label(), a.b.new_label(), a.b.new_label());
    if matches!(shape, Shape::Try) {
        let ctx = a.b.new_register();
        a.b.lda_current_context().star(ctx);
        a.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
        a.b.bind(start);
    }
    match shape {
        Shape::P0 | Shape::P1 | Shape::P2 | Shape::PL => {
            a.lda_global("O");
            a.b.star(o);
            a.get_named(o, g);
        }
        Shape::Fwd => {
            a.lda_global(g);
            a.b.star(l.get(0)).lda_undefined().star(l.get(1));
            a.lda_global("fcall");
        }
        Shape::Apply => {
            a.lda_global(g);
            a.b.star(l.get(0)).lda_null().star(l.get(1));
            a.b.lda_undefined().star(l.get(2));
            a.lda_global("fapply");
        }
        _ => {
            a.lda_global(g);
        }
    }
    a.b.star(f);
    match shape {
        Shape::UL | Shape::PL => {
            let first = if matches!(shape, Shape::PL) { 1 } else { 0 };
            if first == 1 {
                a.b.ldar(o).star(l.get(0));
            }
            for i in first..3 {
                a.b.ldar(n).star(l.get(i));
            }
        }
        Shape::Any => {
            a.b.lda_undefined().star(l.get(0)).ldar(n).star(l.get(1));
        }
        Shape::Spread => {
            a.b.lda_undefined().star(l.get(0));
            a.b.create_empty_array_literal(a.lit).star(l.get(1));
        }
        Shape::New => {
            a.b.ldar(n).star(l.get(0)).ldar(f);
        }
        Shape::NewSpread => {
            a.b.create_empty_array_literal(a.lit).star(l.get(0)).ldar(f);
        }
        _ => {}
    }
    a.b.set_expression_position(77);
    let slot = a.call;
    match shape {
        Shape::U0 => a.b.call_undefined_receiver0(f, slot),
        Shape::U1 | Shape::Try | Shape::Add => a.b.call_undefined_receiver1(f, n, slot),
        Shape::U2 => a.b.call_undefined_receiver2(f, n, n, slot),
        Shape::UL => a.b.call_undefined_receiver(f, list(3), 3, slot),
        Shape::P0 => a.b.call_property0(f, o, slot),
        Shape::P1 => a.b.call_property1(f, o, n, slot),
        Shape::P2 => a.b.call_property2(f, o, n, n, slot),
        Shape::PL => a.b.call_property(f, list(3), 3, slot),
        Shape::Any => a.b.call_any_receiver(f, list(2), 2, slot),
        Shape::Spread => a.b.call_with_spread(f, list(2), 2, slot),
        Shape::Fwd => a.b.call_property2(f, l.get(0), l.get(1), n, slot),
        Shape::Apply => a.b.call_property2(f, l.get(0), l.get(1), l.get(2), slot),
        Shape::New => a.b.construct(f, list(1), 1, slot),
        Shape::NewSpread => a.b.construct_with_spread(f, list(1), 1, slot),
    };
    if matches!(shape, Shape::Add) {
        a.b.add_smi(10, a.bin);
    }
    a.b.return_();
    if matches!(shape, Shape::Try) {
        a.b.bind(end);
        a.b.lda_undefined().return_();
        a.b.bind(handler);
        a.b.add_smi(2, a.bin).return_();
    }
    a.finish()
}

/// The callees (globals; the form T entry of each, if it has one):
///
/// ```text
/// k(x)    return x                                      t_k
/// kt(x)   throw x                                       t_kt
/// K(x)    return undefined                              t_ctor
/// C(x)    class C { constructor(x) {} }                 t_ctor (never runs: [[Call]] throws)
/// kw(x)   throw x                                       t_kw (the marker walk)
/// km(x)   mark(); return x                              none (the match-resume test)
/// cf(g, n) return g(n)                                  n_cf (form N)
/// k0(x)   return x                                      none (a T0 callee)
/// K0(x)   return undefined                              none (a T0 constructor)
/// kn(x)   return x                                      n_kn (form N)
/// pc1(g, n)  return g(n)                                t_push1-3 (entry 22)
/// pnew(g, n) return new g(n)                            t_push1-3 (entry 22)
/// ptry(g, n) try { return g(n) } catch (e) { return e } t_push1-3 (entry 22)
/// kd(x)   mark(); return x  (a derived constructor)    none (the marker construct error)
/// dtry(g, n) try { return new g(n) } catch (e) { return e.message }    none (T0)
/// otry(g, n) try { return pc1(g, n) } catch (e) { return e.message }   none (T0)
/// ```
fn callees() -> Vec<(&'static str, FunctionCode)> {
    let one = |name: &str, f: &dyn Fn(&mut Asm, ep9_bytecode::Register)| {
        let mut a = Asm::new(meta(name, 1, 0, 0, 100));
        let x = a.b.parameter(0);
        f(&mut a, x);
        a.finish()
    };
    let k = one("k", &|a, x| {
        a.b.ldar(x).return_();
    });
    let kt = one("kt", &|a, x| {
        a.b.ldar(x).throw();
    });
    let kk = one("K", &|a, _| {
        a.b.lda_undefined().return_();
    });
    let mut mc = meta("C", 1, 0, 0, 100);
    mc.kind = FunctionKind::ClassConstructor;
    mc.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
    let mut c = Asm::new(mc);
    c.b.lda_undefined().return_();
    let kw = one("kw", &|a, x| {
        a.b.ldar(x).throw();
    });
    let km = one("km", &|a, x| {
        let f = a.f;
        a.lda_global("mark");
        a.b.star(f).call_undefined_receiver0(f, a.call);
        a.b.ldar(x).return_();
    });
    let mut cf = Asm::new(meta("cf", 2, 0, 0, 100));
    let (g, n) = (cf.b.parameter(0), cf.b.parameter(1));
    cf.b.call_undefined_receiver1(g, n, cf.call).return_();
    let k0 = one("k0", &|a, x| {
        a.b.ldar(x).return_();
    });
    let kk0 = one("K0", &|a, _| {
        a.b.lda_undefined().return_();
    });
    let kn = one("kn", &|a, x| {
        a.b.ldar(x).return_();
    });
    let two = |name: &str, f: &dyn Fn(&mut Asm, ep9_bytecode::Register, ep9_bytecode::Register)| {
        let mut a = Asm::new(meta(name, 2, 0, 0, 100));
        let (g, n) = (a.b.parameter(0), a.b.parameter(1));
        f(&mut a, g, n);
        a.finish()
    };
    let pc1 = two("pc1", &|a, g, n| {
        a.b.call_undefined_receiver1(g, n, a.call).return_();
    });
    let pnew = two("pnew", &|a, g, n| {
        let l = a.b.new_register_list(1);
        a.b.ldar(n).star(l.get(0)).ldar(g);
        a.b.construct(g, l, 1, a.call).return_();
    });
    let ptry = two("ptry", &|a, g, n| {
        let ctx = a.b.new_register();
        let (start, end, handler) = (a.b.new_label(), a.b.new_label(), a.b.new_label());
        a.b.lda_current_context().star(ctx);
        a.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
        a.b.bind(start);
        a.b.call_undefined_receiver1(g, n, a.call).return_();
        a.b.bind(end);
        a.b.lda_undefined().return_();
        a.b.bind(handler);
        a.b.return_();
    });
    let mut md = meta("kd", 1, 0, 0, 100);
    md.kind = FunctionKind::DerivedConstructor;
    md.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
    let mut kd = Asm::new(md);
    let (x, f) = (kd.b.parameter(0), kd.f);
    kd.lda_global("mark");
    kd.b.star(f).call_undefined_receiver0(f, kd.call);
    kd.b.ldar(x).return_();
    // `try { <body> } catch (e) { return e.message }` (T0 callers of the tests below).
    let catch_message =
        |name: &str, body: &dyn Fn(&mut Asm, ep9_bytecode::Register, ep9_bytecode::Register)| {
            two(name, &|a, g, n| {
                let (ctx, e) = (a.b.new_register(), a.b.new_register());
                let (start, end, handler) = (a.b.new_label(), a.b.new_label(), a.b.new_label());
                a.b.lda_current_context().star(ctx);
                a.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
                a.b.bind(start);
                body(a, g, n);
                a.b.bind(end);
                a.b.lda_undefined().return_();
                a.b.bind(handler);
                a.b.star(e);
                a.get_named(e, "message");
                a.b.return_();
            })
        };
    let dtry = catch_message("dtry", &|a, g, n| {
        let l = a.b.new_register_list(1);
        a.b.ldar(n).star(l.get(0)).ldar(g);
        a.b.construct(g, l, 1, a.call).return_();
    });
    let otry = catch_message("otry", &|a, g, n| {
        let f = a.f;
        a.lda_global("pc1");
        a.b.star(f)
            .call_undefined_receiver2(f, g, n, a.call)
            .return_();
    });
    vec![
        ("k", k),
        ("kt", kt),
        ("K", kk),
        ("C", c.finish()),
        ("kw", kw),
        ("km", km),
        ("cf", cf.finish()),
        ("k0", k0),
        ("K0", kk0),
        ("kn", kn),
        ("pc1", pc1),
        ("pnew", pnew),
        ("ptry", ptry),
        ("kd", kd.finish()),
        ("dtry", dtry),
        ("otry", otry),
    ]
}

/// The unit of the callees and of `callers` (name, shape, callee); its script makes each a
/// global, and `O` with each callee as a property.
fn shapes_unit(callers: &[(&str, Shape, &str)]) -> VerifiedUnit {
    let mut fns = callees();
    let n_callees = fns.len();
    for &(name, shape, g) in callers {
        fns.push((name, caller(name, shape, g)));
    }
    let mut sc = Asm::script(SRC.len());
    for (i, (name, _)) in fns.iter().enumerate() {
        let c = sc.b.function_constant(FunctionId(i as u32 + 1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global(name);
    }
    let r = sc.b.new_register();
    sc.b.create_empty_object_literal();
    sc.sta_global("O");
    sc.b.star(r);
    for (name, _) in &fns[..n_callees] {
        sc.lda_global(name);
        sc.set_named(r, name);
    }
    sc.b.lda_undefined().return_();
    let mut all = vec![sc.finish()];
    all.extend(fns.into_iter().map(|(_, f)| f));
    unit(SRC, all)
}

/// The source text of the units of these tests: 128 bytes, so each function may span 0..100
/// and a call may have the position 77.
const SRC: &str = concat!(
    "/* t1 call car tests: a source text of 128 bytes */",
    "                                                                             "
);

/// The T0 handler of `f` as a code start.
fn handler_start(f: crate::interp::Handler) -> usize {
    f as usize
}

/// An isolate of dispatch `d` (GC stress if `stress`; feedback threshold `threshold`) that ran
/// [`shapes_unit`] of `callers`; with `t1`, `k`, `kt`, `K`, `kw`, `pc1`, `pnew` and `ptry` have
/// form T code, and `cf` and `kn` form N code.
fn isolate_with(
    d: Dispatch,
    stress: bool,
    threshold: u32,
    callers: &[(&str, Shape, &str)],
    t1: bool,
) -> Isolate {
    isolate_fb(d, stress, threshold, callers, t1, false)
}

/// [`isolate_with`], with the feedback mode `full` (the T0 records run) if `full`, else the
/// default mode (ICs only).
fn isolate_fb(
    d: Dispatch,
    stress: bool,
    threshold: u32,
    callers: &[(&str, Shape, &str)],
    t1: bool,
    full: bool,
) -> Isolate {
    use crate::exec::{ExecOptions, Feedback};
    let c = crate::IsolateConfig {
        feedback_threshold: threshold,
        builtins: Some(&HOST),
        ..config(d, stress)
    };
    let mut iso = if full {
        let mut iso =
            Isolate::new_with(c, ExecOptions::jitless().feedback(Feedback::FULL)).unwrap();
        iso.register_host_function("print", 1, super::print);
        iso
    } else {
        isolate(c)
    };
    let u = shapes_unit(callers);
    iso.with_cx_checkpoint(|cx| cx.run_script(u, "t1c.js").map(|_| ()))
        .unwrap();
    if t1 {
        let forms = [
            ("k", handler_start(t_k), CodeForm::Threaded),
            ("kt", handler_start(t_kt), CodeForm::Threaded),
            ("K", handler_start(t_ctor), CodeForm::Threaded),
            ("kw", handler_start(t_kw), CodeForm::Threaded),
            ("cf", n_cf as *const () as usize, CodeForm::Nested),
            ("kn", n_kn as *const () as usize, CodeForm::Nested),
            ("pc1", handler_start(t_push1), CodeForm::Threaded),
            ("pnew", handler_start(t_push2), CodeForm::Threaded),
            ("ptry", handler_start(t_push3), CodeForm::Threaded),
        ];
        for (name, start, form) in forms {
            // SAFETY: `start` is a function of this binary with the ABI of `form` (the T0
            // handler ABI, or `NativeEntry`) that does what the bytecode of `name` does and
            // leaves by the seams of its form; the text lives as long as the process. One
            // byte: the registry only names the range.
            let r = unsafe {
                install_code_form(
                    &iso.rt,
                    info(&iso, name),
                    DispatchKind::Baseline,
                    form,
                    start..start + 1,
                )
            };
            r.unwrap();
        }
    }
    iso
}

/// The result of one call as text: the value, or `throw <message>`.
fn text(iso: &mut Isolate, r: Result<Value, Exception>) -> String {
    match r {
        Ok(v) => iso.display_raw(v),
        Err(e) => format!("throw {}", e.message),
    }
}

/// Calls the global `name` with `args`, then a full GC and the heap check.
fn call_global(iso: &mut Isolate, name: &str, args: &[Value]) -> String {
    let f = iso.global_raw(name).unwrap();
    let r = iso.call_raw(f, Value::UNDEFINED, args);
    let t = text(iso, r);
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    t
}

/// One call: (label, result text, form T runs, form T runs that a Rust entry made).
type Row = (String, String, u32, u32);

/// 3 calls of each caller with n = 5, 6, 7 (the first calls are cold: the call ICs and the
/// construct IC fill on them).
fn rows(iso: &mut Isolate, callers: &[(&str, Shape, &str)]) -> Vec<Row> {
    let mut out = vec![];
    for &(name, _, _) in callers {
        for n in [5, 6, 7] {
            take_runs();
            let t = call_global(iso, name, &[Value::int32(n)]);
            let (runs, exits) = take_runs();
            out.push((format!("{name}({n})"), t, runs, exits));
        }
    }
    out
}

/// True if this target runs form T code (not Windows: `native::form_ok`).
fn form_t_here() -> bool {
    form_ok(DispatchKind::Baseline, CodeForm::Threaded).is_ok()
}

/// The T0 callers of `k`, `kt` and `K`: one per call shape.
const T0_CALLERS: [(&str, Shape, &str); 17] = [
    ("u0", Shape::U0, "k"),
    ("u1", Shape::U1, "k"),
    ("u2", Shape::U2, "k"),
    ("ul", Shape::UL, "k"),
    ("p0", Shape::P0, "k"),
    ("p1", Shape::P1, "k"),
    ("p2", Shape::P2, "k"),
    ("pl", Shape::PL, "k"),
    ("any", Shape::Any, "k"),
    ("spread", Shape::Spread, "k"),
    ("fwd", Shape::Fwd, "k"),
    ("apply", Shape::Apply, "k"),
    ("try", Shape::Try, "kt"),
    ("uncaught", Shape::U1, "kt"),
    ("new", Shape::New, "K"),
    ("newspread", Shape::NewSpread, "K"),
    ("newk", Shape::New, "k"),
];

#[test]
fn t1_call_t0_enters_form_t_code() {
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let mut t0 = isolate_with(Dispatch::Match, false, 0, &T0_CALLERS, false);
        let want = rows(&mut t0, &T0_CALLERS);
        let texts: Vec<_> = want.iter().map(|(l, t, ..)| format!("{l} {t}")).collect();
        for w in [
            "u0(5) undefined",
            "u2(6) 6",
            "fwd(7) 7",
            "apply(5) undefined",
            "try(5) 7",
            "uncaught(6) throw 6",
            "new(5) object",
        ] {
            assert!(texts.iter().any(|t| t == w), "{w}: {texts:?}");
        }
        // Both feedback modes: with `full`, the first calls are in the record window of the
        // isolate start, so a T0 push of form T code records after the push with the ENTER stub
        // as pc (`dsl::record_call_next`, plan risk R6).
        for (&d, stress, full) in Dispatch::ALL
            .iter()
            .flat_map(|d| [(d, false, false), (d, true, false), (d, false, true)])
        {
            {
                let mut iso = isolate_fb(d, stress, 0, &T0_CALLERS, true, full);
                let got = rows(&mut iso, &T0_CALLERS);
                let threaded = d != Dispatch::Match;
                for ((label, t, runs, exits), (_, w, ..)) in got.iter().zip(&want) {
                    let at = format!("{} stress={stress} full={full} {label}", d.name());
                    assert_eq!(t, w, "{at}: the T0 result");
                    // Each call runs the callee once: its form T code under a threaded
                    // dispatch (through the ENTER stub), its bytecode under the match loop (D4).
                    assert_eq!(*runs, u32::from(threaded), "{at}: form T runs");
                    // T0 pushes the frame of a form T callee (its return pc is in the caller's
                    // bytecode or the construct stub): no Rust entry. Only the first call of
                    // `fcall` and `fapply` runs the host function, which records it and calls
                    // from Rust. (A spike-native build enters native slots from `slow::call`.)
                    if threaded && !cfg!(feature = "spike-native") {
                        let first_host = (label.starts_with("fwd") || label.starts_with("apply"))
                            && label.ends_with("(5)");
                        assert_eq!(*exits, u32::from(first_host), "{at}: Rust entries");
                    }
                }
            }
        }
    });
}

#[test]
fn t1_call_t0_short_path_enters_form_t_code() {
    // aarch64: `call_short::threaded` pushes the frame for each `Call*` opcode, also for fewer
    // arguments than parameters (`u0`, `p0`). x86-64: the cold path does.
    use crate::interp::call_short::paths::{self, Paths};
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let callers = &T0_CALLERS[..9];
        let mut t0 = isolate_with(Dispatch::Match, false, 0, callers, false);
        let want = rows(&mut t0, callers);
        for &d in Dispatch::ALL {
            let short = super::call_short::has_paths(d)
                && cfg!(all(target_arch = "aarch64", not(feature = "spike-native")));
            for full in [false, true] {
                let mut iso = isolate_fb(d, false, 0, callers, true, full);
                // The first calls make the vectors.
                rows(&mut iso, callers);
                for (i, &(name, ..)) in callers.iter().enumerate() {
                    let at = format!("{} full={full} {name}", d.name());
                    paths::take();
                    take_runs();
                    let t = call_global(&mut iso, name, &[Value::int32(7)]);
                    assert_eq!(t, want[3 * i + 2].1, "{at}");
                    assert_eq!(take_runs().0, u32::from(d != Dispatch::Match), "{at}");
                    let paths = paths::take();
                    if !cfg!(feature = "spike-native") {
                        let mut want = Paths::default();
                        // `any` gives undefined as the receiver of a sloppy function.
                        *if name == "any" {
                            &mut want.rest
                        } else {
                            &mut want.threaded
                        } = u32::from(short);
                        assert_eq!(paths, want, "{at}");
                    }
                }
            }
        }
    });
}

#[test]
fn t1_call_t0_forwards_form_t_code() {
    // 40 forwarded calls and 40 forwarded applies of form T code in one run, with the human
    // fast paths on and off (the FASTDIFF form of `tests::calls`): on, the T0 call path takes
    // most (a64 `call_fast`, x86-64 `forward_or_call`) and `slow::call` the rest (the calls in
    // the record window, the call that makes the callee's vector); off, none is forwarded.
    // Every one runs the form T code with a T0 push, and the results are those of T0.
    use crate::call::{FORWARDED_CALLS, T0_FORWARDED_CALLS};
    const ROUNDS: u32 = 40;
    if !form_t_here() {
        return;
    }
    fn many(name: &str) -> FunctionCode {
        let mut a = Asm::new(meta(name, 1, 0, 0, 100));
        let n = a.b.parameter(0);
        let (g, u, nl) = (a.b.new_register(), a.b.new_register(), a.b.new_register());
        let f = a.f;
        for _ in 0..ROUNDS {
            a.lda_global("k");
            a.b.star(g).lda_undefined().star(u);
            a.lda_global("fcall");
            a.b.star(f).call_property2(f, g, u, n, a.call);
            a.lda_global("k");
            a.b.star(g).lda_null().star(nl);
            a.lda_global("fapply");
            a.b.star(f).call_property2(f, g, nl, u, a.call);
        }
        a.b.ldar(n).return_();
        a.finish()
    }
    let _one = super::calls::RUN_HOST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guarded(|| {
        let run = |d: Dispatch, t1: bool, on: bool| {
            let mut iso = isolate_with(d, false, 8, &[], t1);
            let mut fns = callees();
            fns.push(("many", many("many")));
            // The unit of `many` (its own script: `many` and the callees again, as globals).
            let mut sc = Asm::script(SRC.len());
            let c = sc.b.function_constant(FunctionId(fns.len() as u32));
            sc.b.create_closure(c, sc.closure, 0);
            sc.sta_global("many");
            sc.b.lda_undefined().return_();
            let mut all = vec![sc.finish()];
            all.extend(fns.into_iter().map(|(_, f)| f));
            iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(unit(SRC, all), "t1c-many.js").map(|_| ())
            })
            .unwrap();
            FORWARDED_CALLS.with(|h| h.set(0));
            T0_FORWARDED_CALLS.with(|h| h.set(0));
            take_runs();
            let t = call_global(&mut iso, "many", &[Value::int32(5)]);
            let counts = (
                take_runs(),
                FORWARDED_CALLS.with(|h| h.get()),
                T0_FORWARDED_CALLS.with(|h| h.get()),
            );
            let _ = iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            (t, counts)
        };
        let (want, _) = run(Dispatch::Match, false, true);
        assert_eq!(want, "5");
        for &d in Dispatch::ALL {
            let threaded = d != Dispatch::Match;
            let (t_on, ((runs_on, exits_on), all, t0)) = run(d, true, true);
            let (t_off, ((runs_off, exits_off), off_all, off_t0)) = run(d, true, false);
            let at = d.name();
            assert_eq!((t_on.as_str(), t_off.as_str()), ("5", "5"), "{at}");
            let n = if threaded { 2 * ROUNDS } else { 0 };
            assert_eq!((runs_on, runs_off), (n, n), "{at}: form T runs");
            assert_eq!((off_all, off_t0), (0, 0), "{at}: off: no forward");
            if threaded {
                // Off, the host functions call k from Rust each time.
                assert_eq!(exits_off, 2 * ROUNDS, "{at}");
            }
            // On: the first call of each host function runs it (it records itself); every
            // other call is forwarded, with a T0 push of the form T callee.
            assert_eq!(all, u64::from(2 * ROUNDS - 2), "{at}: forwarded");
            assert!(t0 > 0 && t0 < all, "{at}: {t0} of {all} on the T0 path");
            if threaded {
                assert_eq!(exits_on, 2, "{at}: Rust entries");
            }
        }
    });
}

/// `Cx::call_back` and `call::call_accessor`, the short calls from Rust, run the code of a form T callee once
/// for each call, and form N code through `call_with`, not the bytecode of the function. A callee with no
/// vector yet has each call counted.
#[test]
fn t1_call_from_rust_by_a_callback_and_an_accessor() {
    if !form_t_here() {
        return;
    }
    guarded(|| {
        for &d in Dispatch::ALL {
            let threaded = d != Dispatch::Match;
            for threshold in [0, 3] {
                let mut iso = isolate_with(d, false, threshold, &[], true);
                for (name, form_t) in [("k", true), ("kn", false)] {
                    let at = format!("{} {name} {threshold}", d.name());
                    let fi: *const FunctionInfo = info(&iso, name);
                    // SAFETY: the FunctionInfo of a loaded unit lives as long as the isolate.
                    let fi = unsafe { &*fi };
                    for n in 0..6 {
                        let vector = !fi.feedback.get().is_null();
                        let calls = fi.invocations.get();
                        take_runs();
                        NESTED_RUNS.with(|n| n.set(0));
                        iso.with_cx(|cx| {
                            let f = cx.global_binding(name)?.expect("a function");
                            let cb = cx.callback(f, crate::Local::undefined());
                            let five = crate::Local::from_bits(int32_bits(5));
                            assert_eq!(cx.call_back(&cb, [five])?.bits(), int32_bits(5), "{at}");
                            Ok(())
                        })
                        .unwrap();
                        let runs = take_runs().0;
                        if form_t {
                            assert_eq!(runs, u32::from(threaded), "{at}: call {n}");
                        } else {
                            let runs = NESTED_RUNS.with(core::cell::Cell::take);
                            assert_eq!(runs, 1, "{at}: call {n}");
                        }
                        let counted = fi.invocations.get() != calls || !fi.feedback.get().is_null();
                        assert!(vector || counted, "{at}: call {n} is not counted");
                    }
                    assert!(!fi.feedback.get().is_null(), "{at}: a vector after 6 calls");
                    // A getter gets no argument.
                    take_runs();
                    NESTED_RUNS.with(|n| n.set(0));
                    iso.with_cx(|cx| {
                        let f = cx.global_binding(name)?.expect("a function").bits();
                        let vm = cx.inner();
                        let this = vm.rt().global();
                        assert_eq!(crate::call::call_accessor(vm, f, this, None), UNDEFINED);
                        let r = crate::call::call_accessor(vm, f, this, Some(int32_bits(8)));
                        assert_eq!(r, int32_bits(8), "{at}");
                        Ok(())
                    })
                    .unwrap();
                    if form_t {
                        assert_eq!(take_runs().0, 2 * u32::from(threaded), "{at}: accessors");
                    } else {
                        let runs = NESTED_RUNS.with(core::cell::Cell::take);
                        assert_eq!(runs, 2, "{at}: accessors");
                    }
                }
            }
        }
    });
}

#[test]
fn t1_call_class_constructor_throws() {
    // The slot of the class constructor C is written by hand: no install writes form T code
    // for a class constructor yet (`native::installs_class_code`), so this is the state a later
    // writer makes. A call of C on any shape throws its TypeError and never runs the code.
    const CALLERS: [(&str, Shape, &str); 9] = [
        ("u0", Shape::U0, "C"),
        ("u1", Shape::U1, "C"),
        ("u2", Shape::U2, "C"),
        ("p1", Shape::P1, "C"),
        ("pl", Shape::PL, "C"),
        ("any", Shape::Any, "C"),
        ("spread", Shape::Spread, "C"),
        ("fwd", Shape::Fwd, "C"),
        ("apply", Shape::Apply, "C"),
    ];
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let mut t0 = isolate_with(Dispatch::Match, false, 0, &CALLERS, false);
        let want = rows(&mut t0, &CALLERS);
        for (label, t, ..) in &want {
            assert!(t.contains("TypeError"), "{label}: {t}");
        }
        for &d in Dispatch::ALL {
            let mut iso = isolate_with(d, false, 0, &CALLERS, false);
            let fi: *const FunctionInfo = info(&iso, "C");
            // SAFETY: the FunctionInfo of a loaded unit lives as long as the isolate.
            let fi = unsafe { &*fi };
            let n0 = iso.rt.registry.borrow().len();
            // SAFETY: `t_ctor` has the form T handler ABI; calling `C()` without `new` must still
            // reject before entering it. Under `spike-native`, `install_code_form` still refuses
            // class constructors so `call_fast` cannot bypass the `new` check.
            let res = unsafe {
                install_code_form(
                    &iso.rt,
                    fi,
                    DispatchKind::Baseline,
                    CodeForm::Threaded,
                    handler_start(t_ctor)..handler_start(t_ctor) + 1,
                )
            };
            if cfg!(feature = "spike-native") {
                assert_eq!(res, Err(InstallError::ClassConstructor));
                assert_eq!(iso.rt.registry.borrow().len(), n0);
                assert_eq!(fi.slot.kind(), Some(DispatchKind::Interp));
                fi.slot
                    .install_form(DispatchKind::Baseline, handler_start(t_ctor), FORM_THREADED);
            } else {
                let installed = res.expect("form T installs class constructor (T1-CLASS-CTOR)");
                assert_eq!(installed.start, handler_start(t_ctor));
            }
            let got = rows(&mut iso, &CALLERS);
            if cfg!(feature = "spike-native") {
                fi.slot
                    .install_form(DispatchKind::Interp, fi.code as usize, FORM_NESTED);
            } else {
                crate::native::uninstall_code(&iso.rt, fi).expect("uninstall class constructor");
            }
            for ((label, t, runs, _), (_, w, ..)) in got.iter().zip(&want) {
                assert_eq!(t, w, "{} {label}", d.name());
                assert_eq!(*runs, 0, "{} {label}: the code never runs", d.name());
            }
        }
    });
}

#[test]
fn t1_call_from_rust_runs_form_t() {
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let calls = |iso: &mut Isolate| {
            let mut out = vec![];
            for (name, n) in [("k", 5), ("kt", 6)] {
                take_runs();
                let t = call_global(iso, name, &[Value::int32(n)]);
                out.push((format!("{name}({n})"), t, take_runs()));
                // cf(g, n): form N code whose call_any calls g.
                let g = iso.global_raw(name).unwrap();
                let t = call_global(iso, "cf", &[g, Value::int32(n)]);
                out.push((format!("cf({name}, {n})"), t, take_runs()));
            }
            out
        };
        let mut t0 = isolate_with(Dispatch::Match, false, 0, &[], false);
        let want = calls(&mut t0);
        let texts: Vec<_> = want.iter().map(|(l, t, _)| format!("{l} {t}")).collect();
        assert_eq!(
            texts,
            ["k(5) 5", "cf(k, 5) 5", "kt(6) throw 6", "cf(kt, 6) throw 6"]
        );
        for &d in Dispatch::ALL {
            for stress in [false, true] {
                let mut iso = isolate_with(d, stress, 0, &[], true);
                let got = calls(&mut iso);
                let threaded = d != Dispatch::Match;
                for ((label, t, runs), (_, w, _)) in got.iter().zip(&want) {
                    let at = format!("{} stress={stress} {label}", d.name());
                    assert_eq!(t, w, "{at}: the T0 result");
                    // One nested run from the ENTER stub; the frame returns to the Exit stub.
                    let one = u32::from(threaded);
                    assert_eq!(*runs, (one, one), "{at}: form T runs");
                }
            }
        }
    });
}

#[test]
fn t1_call_marker_return_walk() {
    // kw has form T code; its caller is T0 code. kw writes the caller's offset slot and its own
    // return pc (a resume marker) as a form T caller would, then throws.
    const CALLERS: [(&str, Shape, &str); 2] =
        [("caught", Shape::Try, "kw"), ("uncaught", Shape::U1, "kw")];
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let mut t0 = isolate_with(Dispatch::Match, false, 0, &CALLERS, false);
        let want = rows(&mut t0, &CALLERS);
        let texts: Vec<_> = want.iter().map(|(l, t, ..)| format!("{l} {t}")).collect();
        assert_eq!(texts[0], "caught(5) 7");
        assert_eq!(texts[3], "uncaught(5) throw 5");
        for &d in Dispatch::ALL {
            if d == Dispatch::Match {
                continue; // form T code does not run there (D4)
            }
            let mut iso = isolate_with(d, false, 0, &CALLERS, true);
            let got = rows(&mut iso, &CALLERS);
            for ((label, t, runs, _), (_, w, ..)) in got.iter().zip(&want) {
                // `error::unwind` reads the caller's offset at the marker: the handler of
                // `caught` runs; for `uncaught` the walk goes on to the Exit stub.
                assert_eq!(t, w, "{} {label}", d.name());
                assert_eq!(*runs, 1, "{} {label}", d.name());
                // `error::capture` gives the caller's call site (position 77) with either
                // return pc.
                let sites = SITES.with(|s| s.get());
                assert_eq!(sites, (Some(77), Some(77)), "{} {label}", d.name());
            }
        }
    });
}

#[test]
fn t1_call_marker_construct_error() {
    // kd is a derived class constructor (T0 code); its caller dtry is T0 code with a handler
    // around its `new kd(x)`. With `MARK_STUB` on, kd's call of `mark` makes the construct stub
    // frame return to a resume marker as entry 22 does for a `new` in form T code; then kd
    // returns x, which is no object: the stub throws the error of the result at the caller's
    // `Construct` (the TypeError; for undefined the ReferenceError: `super()` did not run), so
    // the handler of dtry catches it in every dispatch, as with the bytecode return pc.
    guarded(|| {
        let calls = |iso: &mut Isolate| {
            let kd = iso.global_raw("kd").unwrap();
            [Value::int32(5), Value::UNDEFINED]
                .into_iter()
                .map(|x| call_global(iso, "dtry", &[kd, x]))
                .collect::<Vec<_>>()
        };
        let mut t0 = isolate_with(Dispatch::Match, false, 0, &[], false);
        let want = calls(&mut t0);
        assert_eq!(
            want[0],
            "Derived constructors may only return object or undefined"
        );
        assert!(
            want[1].starts_with("Must call super constructor"),
            "{}",
            want[1]
        );
        for &d in Dispatch::ALL {
            let mut iso = isolate_with(d, false, 0, &[], false);
            MARK_STUB.with(|m| m.set((true, 0)));
            let got = calls(&mut iso);
            let (_, marks) = MARK_STUB.with(|m| m.replace((false, 0)));
            assert_eq!(marks, 2, "{}: the marker was written", d.name());
            assert_eq!(got, want, "{}", d.name());
        }
    });
}

#[test]
fn t1_call_match_resume() {
    // `add(n) = km(n) + 10`; km calls `mark`, which (when on) makes km's frame return to a
    // resume marker. The match loop resumes add in T0 after its call (D-6).
    const CALLERS: [(&str, Shape, &str); 1] = [("add", Shape::Add, "km")];
    guarded(|| {
        let run = |on: bool| {
            let mut iso = isolate_with(Dispatch::Match, false, 0, &CALLERS, false);
            MARK.with(|m| m.set(on));
            let r = rows(&mut iso, &CALLERS);
            MARK.with(|m| m.set(false));
            r.into_iter()
                .map(|(l, t, ..)| format!("{l} {t}"))
                .collect::<Vec<_>>()
        };
        let want = run(false);
        assert_eq!(want, ["add(5) 15", "add(6) 16", "add(7) 17"]);
        assert_eq!(run(true), want);
    });
}

// ---- entry 22 `call_push` ------------------------------------------------------------------

thread_local! {
    /// The runs of the form N code of `kn` on this thread.
    static NESTED_RUNS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// `kn(x) { return x }` as form N code.
unsafe fn body_kn(_cx: *mut NativeCx, fp: *mut u64) -> u64 {
    NESTED_RUNS.with(|n| n.set(n.get() + 1));
    // SAFETY: parameter 0 of the live frame.
    unsafe { *fp.offset(slot::PARAM0) }
}

#[cfg(target_arch = "x86_64")]
unsafe extern "sysv64" fn n_kn(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: the NativeEntry contract (caller).
    unsafe { body_kn(cx, fp) }
}
#[cfg(not(target_arch = "x86_64"))]
unsafe extern "C" fn n_kn(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: the NativeEntry contract (caller).
    unsafe { body_kn(cx, fp) }
}

/// What the form T code of `pc1`, `pnew` and `ptry` ([`body_push`]) passes to entry 22.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Push {
    /// The offset of the call and the pad after [`MARKER`].
    Good,
    /// The call's offset + 1 (inside the instruction).
    Inside,
    /// An offset past the end of the code.
    Past,
    /// The offset of the `Return` after the call.
    WrongOp,
    /// A resume address with no marker before it.
    NoMarker,
    /// The budget just in the record window (one unit after the isolate start's budget).
    Window,
    /// The budget past the record window.
    NoWindow,
    /// Budget 0: the call polls.
    Budget0,
    /// A VM stack limit right at the frame: the push does not fit.
    StackFull,
}

/// What [`body_push`] saw of one call of entry 22.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Seen {
    /// The result was not 0 (the call ran to its end).
    plain: bool,
    /// `Cx::out_fp` is above the frame (a push).
    pushed: bool,
    /// `Cx::out_pc` is the ENTER stub.
    enter: bool,
    /// `Cx::out_pc` is the first instruction of the function of `Cx::out_fp`.
    first: bool,
    /// `Cx::out_pc` is the `Exit` stub.
    exit: bool,
    /// `Cx::out_fp` is the frame and `Cx::out_pc` a pc in its code (a handler).
    handler: bool,
    /// The accumulator word: undefined / 0.
    acc_undefined: bool,
    acc_zero: bool,
    /// The lowest new frame returns to the marker R; it is the construct stub frame.
    patched: bool,
    stub: bool,
    /// The count of the call's feedback slot: after - before.
    counted: i32,
    /// The budget after the entry is above 0 (from budget 0: the poll ran).
    budget_up: bool,
}

thread_local! {
    static PUSH: core::cell::Cell<Push> = const { core::cell::Cell::new(Push::Good) };
    static SEEN: core::cell::RefCell<Vec<Seen>> = const { core::cell::RefCell::new(Vec::new()) };
}

/// The count in the value half of the call slot of the instruction at `off` of frame `fp`.
fn call_count(fp: *mut u64, off: u32) -> i32 {
    let fi = FrameRef(fp).info();
    let Some(v) = crate::feedback::vector(fi) else {
        return -1;
    };
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let insn = ep9_bytecode::decode_at(code, off).expect("verified code");
    let i = insn
        .opcode
        .info()
        .operands
        .iter()
        .position(|o| matches!(o.kind, ep9_bytecode::OperandKind::Slot))
        .expect("a call has a slot");
    let w = crate::feedback::value(v, insn.operand(i) as u32);
    crate::frame::int32_of(w)
}

/// The form T code of `pc1`, `pnew` and `ptry`: the call seam of form T through entry 22, as
/// [`PUSH`] says; it records what the entry gave ([`SEEN`]). The resume through R and P is no
/// Rust code here: after a push, the test puts the `Exit` stub as the lowest new frame's
/// return pc and runs the callee in a nested T0 run, then goes on as P would (the code of the
/// translator does this with jumps, `ep9_tier` tests). A 0 with no push leaves by the leave
/// seam.
unsafe fn body_push(cx: &mut Cx, fp: *mut u64, k: u32) -> u64 {
    // `k`: the number of the entry, so no two entries have the same body (the registry takes
    // one code start per function).
    core::hint::black_box(k);
    count_run(fp);
    let mode = PUSH.with(|p| p.get());
    let fi = FrameRef(fp).info();
    // SAFETY: as in `offset_of_op`.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let call = ep9_bytecode::Instructions::new(code)
        .filter_map(Result::ok)
        .find(|i| matches!(i.opcode, Opcode::CallUndefinedReceiver1 | Opcode::Construct))
        .map(|i| i.offset)
        .expect("a call");
    let len = FrameRef(fp).info().code_len;
    let off = match mode {
        Push::Inside => call + 1,
        Push::Past => len + 10,
        Push::WrongOp => offset_of_op(fp, Opcode::Return),
        _ => call,
    };
    static NO_MARKER: [u8; 8] = [0; 8];
    let resume = if mode == Push::NoMarker {
        NO_MARKER.as_ptr().wrapping_add(crate::interp::MARKER_LEN)
    } else {
        MARKER.as_ptr().wrapping_add(crate::interp::MARKER_LEN)
    };
    // SAFETY: parameter 0 of the live frame (the callee; new.target of `new g(n)`).
    cx.tier.out_acc = unsafe { *fp.offset(slot::PARAM0) };
    let limit = cx.stack_limit;
    match mode {
        Push::Window => cx.budget = crate::interp::BUDGET - 1,
        Push::NoWindow => cx.budget = crate::interp::BUDGET / 2,
        Push::Budget0 => cx.budget = 0,
        Push::StackFull => cx.stack_limit = fp,
        _ => {}
    }
    let before = call_count(fp, call);
    let ncx = core::ptr::from_mut(cx).cast::<NativeCx>();
    // SAFETY: the entry of the inline table with this code's Cx, frame and offset; `resume`
    // follows the marker (or, in mode NoMarker, the debug check refuses it).
    let r = unsafe {
        let call_push: RtFn1 = entry(ncx, layout::RT_CALL_PUSH);
        call_push(ncx, fp, off, resume as u64)
    };
    cx.stack_limit = limit;
    let (out_fp, out_pc, out_acc) = (cx.out_fp, cx.out_pc, cx.tier.out_acc);
    let pushed = r == 0 && out_fp.addr() > fp.addr();
    let low = pushed.then(|| {
        let mut f = FrameRef(out_fp);
        while f.caller().0 != fp {
            f = f.caller();
        }
        f
    });
    let fi = FrameRef(fp).info();
    let in_code =
        |p: *const u8| p.addr() >= fi.code.addr() && p.addr() < fi.code.addr() + len as usize;
    let seen = Seen {
        plain: r != 0,
        pushed,
        enter: r == 0 && core::ptr::eq(out_pc, crate::interp::ENTER_NATIVE_STUB.as_ptr()),
        first: pushed && core::ptr::eq(out_pc, FrameRef(out_fp).info().code),
        exit: r == 0 && core::ptr::eq(out_pc, EXIT_STUB.as_ptr()),
        handler: r == 0 && out_fp == fp && in_code(out_pc),
        acc_undefined: r == 0 && out_acc == UNDEFINED,
        acc_zero: r == 0 && out_acc == 0,
        patched: low.is_some_and(|f| core::ptr::eq(f.return_pc(), MARKER.as_ptr())),
        stub: low.is_some_and(|f| core::ptr::eq(f.info(), &*cx.rt().construct_stub)),
        counted: call_count(fp, call) - before,
        budget_up: cx.budget > 0,
    };
    SEEN.with(|v| v.borrow_mut().push(seen));
    if r != 0 {
        // SAFETY: `fp` is the frame of this code; the call is followed by `Return`.
        return unsafe { ret_seam(cx, fp, r) };
    }
    if let Some(low) = low {
        // SAFETY: a header slot of the live frame `low`; the frames from `out_fp` down to it
        // are live and the callee starts at `out_pc`.
        let v = unsafe {
            *low.0.offset(slot::RETURN_PC) = native_of(EXIT_STUB.as_ptr());
            crate::interp::run_from(cx, out_pc, out_fp, out_acc)
        };
        if v != 0 {
            // SAFETY: as above.
            return unsafe { ret_seam(cx, fp, v) };
        }
        // The callee threw: the throw seam of the call (entry 7 from `off`, the full walk).
        // SAFETY: the entry with this code's Cx, frame and offset; an exception is pending.
        let a = unsafe {
            let unwind: RtFn0 = entry(ncx, layout::RT_UNWIND);
            unwind(ncx, fp, off)
        };
        // SAFETY: `unwind` set the next state.
        return unsafe { leave_seam(cx, a) };
    }
    // SAFETY: entry 22 set the next state.
    unsafe { leave_seam(cx, out_acc) }
}

/// `body_push` with the handler arguments and the entry number `$k`.
macro_rules! push_bodies {
    ($($body:ident = $k:literal;)*) => {$(
        unsafe fn $body(cx: &mut Cx, _pc: *const u8, fp: *mut u64, _acc: u64) -> u64 {
            // SAFETY: the handler contract (caller).
            unsafe { body_push(cx, fp, $k) }
        }
    )*};
}

push_bodies! {
    body_push1 = 1;
    body_push2 = 2;
    body_push3 = 3;
}

form_t! {
    t_push1 = body_push1;
    t_push2 = body_push2;
    t_push3 = body_push3;
}

/// Runs `pc1`/`pnew`/`ptry` with the callee `g` and n = 5 in `mode` and gives the result text
/// and what entry 22 gave (`None` under T0, where no form T code runs).
fn push_call(iso: &mut Isolate, caller: &str, g: Value, mode: Push) -> (String, Option<Seen>) {
    PUSH.with(|p| p.set(mode));
    SEEN.with(|v| v.borrow_mut().clear());
    let t = call_global(iso, caller, &[g, Value::int32(5)]);
    PUSH.with(|p| p.set(Push::Good));
    let seen = SEEN.with(|v| v.borrow_mut().pop());
    (t, seen)
}

/// An isolate of [`isolate_with`] with the global `kOther` (`k0` of another realm), and a bound
/// function of `k0` (the caller keeps it on its stack: the stack scan roots it).
fn push_isolate(d: Dispatch, stress: bool, t1: bool, full: bool) -> (Isolate, Value) {
    let mut iso = isolate_fb(d, stress, 0, &[], t1, full);
    let k0 = iso.global_raw("k0").unwrap();
    let kb = crate::bound::new_bound_function(&mut iso.cx, k0.to_bits(), UNDEFINED, &[]).unwrap();
    // SAFETY: a FUNCTION that `new_bound_function` just made.
    let kb = unsafe { Value::from_bits_unchecked(kb) };
    let other = shapes_unit(&[]);
    let r = iso.with_cx(|cx| {
        let b = cx.create_realm()?;
        cx.with_realm(b, |cx| cx.run_script(other, "t1c-other.js").map(|_| ()))?;
        let f = cx.get(b, "k0")?;
        let g = cx.global();
        cx.set(g, "kOther", f, true)?;
        Ok(())
    });
    r.unwrap();
    (iso, kb)
}

/// The callees of [`t1_call_push_results`] by global name (`five` is the number 5).
const PUSH_CALLEES: [(&str, &str); 11] = [
    ("pc1", "k0"),
    ("pc1", "k"),
    ("pc1", "hid"),
    ("pc1", "kn"),
    ("pc1", "kb"),
    ("pc1", "kOther"),
    ("pc1", "five"),
    ("ptry", "five"),
    ("pc1", "kt"),
    ("pnew", "K0"),
    ("pnew", "K"),
];

/// The callee value of `name` (`five`: the number 5; `kb`: the bound function `kb`).
fn callee(iso: &Isolate, kb: Value, name: &str) -> Value {
    match name {
        "five" => Value::int32(5),
        "kb" => kb,
        _ => iso.global_raw(name).unwrap(),
    }
}

#[test]
fn t1_call_push_results() {
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let (mut t0, kb0) = push_isolate(Dispatch::Match, false, false, false);
        let want: Vec<String> = PUSH_CALLEES
            .iter()
            .map(|&(c, g)| {
                let g = callee(&t0, kb0, g);
                push_call(&mut t0, c, g, Push::Good).0
            })
            .collect();
        assert_eq!(want[0], "5");
        assert!(want[6].contains("TypeError"), "{}", want[6]);
        for &d in Dispatch::ALL {
            if d == Dispatch::Match {
                continue; // form T code does not run there (D4)
            }
            for stress in [false, true] {
                let (mut iso, kb) = push_isolate(d, stress, true, false);
                for (&(c, g), w) in PUSH_CALLEES.iter().zip(&want) {
                    let at = format!("{} stress={stress} {c}({g}, 5)", d.name());
                    let gv = callee(&iso, kb, g);
                    let (t, seen) = push_call(&mut iso, c, gv, Push::Good);
                    assert_eq!(&t, w, "{at}: the T0 result");
                    let s = seen.unwrap_or_else(|| panic!("{at}: entry 22 ran"));
                    let push = Seen {
                        pushed: true,
                        patched: true,
                        acc_undefined: true,
                        counted: s.counted,
                        budget_up: s.budget_up,
                        ..Seen::default()
                    };
                    let want_seen = match g {
                        // A T0 callee and a bound one (its target is pushed): the bytecode start.
                        "k0" | "kb" => Seen {
                            first: true,
                            ..push
                        },
                        // A form T callee: the ENTER stub.
                        "k" | "kt" => Seen {
                            enter: true,
                            ..push
                        },
                        // `new`: the lowest new frame is the construct stub frame.
                        "K0" => Seen {
                            first: true,
                            stub: true,
                            ..push
                        },
                        "K" => Seen {
                            enter: true,
                            stub: true,
                            ..push
                        },
                        // The call runs to its end: a host function, form N code, a function
                        // of another realm.
                        "hid" | "kn" | "kOther" => Seen {
                            plain: true,
                            counted: s.counted,
                            budget_up: s.budget_up,
                            ..Seen::default()
                        },
                        // Not callable: the handler in the frame (ptry), or the Exit stub.
                        _ if c == "ptry" => Seen {
                            handler: true,
                            counted: s.counted,
                            budget_up: s.budget_up,
                            ..Seen::default()
                        },
                        _ => Seen {
                            exit: true,
                            acc_zero: true,
                            counted: s.counted,
                            budget_up: s.budget_up,
                            ..Seen::default()
                        },
                    };
                    // A spike-native build enters a native slot from `slow::call` (nested), so
                    // there only the results of the form T callees are compared.
                    if !(cfg!(feature = "spike-native") && matches!(g, "k" | "kt" | "K")) {
                        assert_eq!(s, want_seen, "{at}");
                    }
                }
                // A full VM stack: the push does not fit, the RangeError of T0.
                let k0 = iso.global_raw("k0").unwrap();
                let (t, seen) = push_call(&mut iso, "pc1", k0, Push::StackFull);
                assert!(t.starts_with("throw RangeError"), "{t}");
                let s = seen.unwrap();
                assert!(s.exit && s.acc_zero && !s.pushed, "{s:?}");
            }
        }
    });
}

#[test]
fn t1_call_push_records_and_polls() {
    if !form_t_here() {
        return;
    }
    guarded(|| {
        for &d in Dispatch::ALL {
            if d == Dispatch::Match {
                continue;
            }
            let (mut iso, _) = push_isolate(d, false, true, true);
            let k0 = iso.global_raw("k0").unwrap();
            // In the record window the call is recorded once; past it, not at all.
            let (t, s) = push_call(&mut iso, "pc1", k0, Push::Window);
            assert_eq!((t.as_str(), s.unwrap().counted), ("5", 1), "{}", d.name());
            let (t, s) = push_call(&mut iso, "pc1", k0, Push::NoWindow);
            assert_eq!((t.as_str(), s.unwrap().counted), ("5", 0), "{}", d.name());
            // Budget 0: the call polls (the budget is reset) and then pushes the callee.
            let (t, s) = push_call(&mut iso, "pc1", k0, Push::Budget0);
            let s = s.unwrap();
            assert_eq!(t, "5", "{}", d.name());
            assert!(s.budget_up && s.pushed && s.patched, "{}: {s:?}", d.name());
        }
    });
}

#[test]
fn t1_call_push_offsets() {
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let (mut iso, _) = push_isolate(Dispatch::Sibling, false, true, false);
        let k0 = iso.global_raw("k0").unwrap();
        let mut modes = vec![
            (Push::Past, "passed bytecode offset"),
            (Push::WrongOp, "passed opcode Return"),
            (Push::NoMarker, "follows no resume marker"),
        ];
        if cfg!(debug_assertions) {
            modes.push((Push::Inside, "not an instruction start"));
        }
        for (mode, msg) in modes {
            let (t, s) = push_call(&mut iso, "pc1", k0, mode);
            if mode == Push::NoMarker && !cfg!(debug_assertions) {
                // Release builds do not read the marker byte: the call goes on as T0.
                assert_eq!(t, "5");
                continue;
            }
            assert!(
                t.starts_with("throw Error: ep9 internal error") && t.contains(msg),
                "{mode:?}: {t}"
            );
            let s = s.unwrap();
            assert!(s.exit && s.acc_zero && !s.pushed, "{mode:?}: {s:?}");
        }
        // The isolate still runs.
        assert_eq!(push_call(&mut iso, "pc1", k0, Push::Good).0, "5");
    });
}

#[test]
fn t1_call_push_errors_walk_on() {
    // pc1 (form T) passes a bad input to entry 22 (an internal error); its caller otry is T0
    // code with a handler around the call of pc1. The caller of a form T frame is a VM frame,
    // so the walk goes on to the handlers of otry (as for a JS throw in the call).
    if !form_t_here() {
        return;
    }
    guarded(|| {
        let (mut iso, _) = push_isolate(Dispatch::Sibling, false, true, false);
        let k0 = iso.global_raw("k0").unwrap();
        let mut modes = vec![
            (Push::Past, "passed bytecode offset"),
            (Push::WrongOp, "passed opcode Return"),
        ];
        if cfg!(debug_assertions) {
            modes.push((Push::NoMarker, "follows no resume marker"));
            modes.push((Push::Inside, "not an instruction start"));
        }
        for (mode, msg) in modes {
            PUSH.with(|p| p.set(mode));
            let t = call_global(&mut iso, "otry", &[k0, Value::int32(5)]);
            PUSH.with(|p| p.set(Push::Good));
            assert!(
                t.starts_with("ep9 internal error") && t.contains(msg),
                "{mode:?}: {t}"
            );
        }
        // The isolate still runs.
        assert_eq!(call_global(&mut iso, "otry", &[k0, Value::int32(5)]), "5");
    });
}
