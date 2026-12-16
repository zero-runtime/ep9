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
