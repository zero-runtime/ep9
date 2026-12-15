//! The relocated forms of the encoder (`ep9_masm::enc`) through both finalizers (H38 I1; R8,
//! second half): one function per arch with every field form of the encoder, emitted by the
//! `Assembler`. `finalize_jit` writes each field (a label distance; the RuntimeTable slot from
//! the isolate register); `finalize_unit` gives the same text with 0 text relocations. R3 at the
//! ep9_masm level: the JIT text is the same bytes at 2 code addresses; a direct call to a stub
//! (the negative control) makes the 2 texts differ, so the compare can fail.
#![cfg(any(feature = "jit", feature = "aot"))]

mod common;

use ep9_masm::enc::{a64, x64};
use ep9_masm::{Arch, Assembler, CodeDesc, Form, Target};

/// The runtime function of the calls: RuntimeTable slot 0x800 + 8 * 4 in both test
/// environments (`common::TestJit`, `common::TestUnit`).
const RUNTIME: u32 = 4;

/// The stub of the negative control.
const STUB: u32 = 1;

/// An AArch64 function with each relocated encoder form that both finalizers take: B,
/// B.cond, CBZ, CBNZ, TBZ and TBNZ to labels (Local, forward and back), and a call through
/// the isolate register (`ldr x16, [x28, #slot]`, Runtime, then `blr x16`). With
/// `stub_call`, also a BL to a stub: JIT only (the unit check refuses each BL).
fn a64_function(stub_call: bool) -> CodeDesc {
    use a64::*;
    let w = |r: Result<u32, EncError>| r.expect("encodes");
    let mut a = Assembler::new(Arch::A64);
    let (top, slow, done) = (a.new_label(), a.new_label(), a.new_label());
    a.put32(bti_c());
    a.put32(w(stp(FP, LR, SP, -16, PairMode::Pre)));
    a.put32(w(mov(FP, SP)));
    a.bind(top).unwrap();
    a.a64(w(cbz(X0, 0)), Form::A64Branch19, Target::Local(slow))
        .unwrap();
    a.a64(w(tbnz(X0, 63, 0)), Form::A64Branch14, Target::Local(slow))
        .unwrap();
    a.put32(w(sub_imm(X0, X0, 1, false)));
    a.a64(w(cbnz(X0, 0)), Form::A64Branch19, Target::Local(top))
        .unwrap();
    a.a64(w(tbz(X1, 3, 0)), Form::A64Branch14, Target::Local(top))
        .unwrap();
    a.put32(w(cmp_imm(X1, 7, false)));
    a.a64(
        w(b_cond(Cond::Eq, 0)),
        Form::A64Branch19,
        Target::Local(done),
    )
    .unwrap();
    a.a64(w(b(0)), Form::A64Branch26, Target::Local(top))
        .unwrap();
    a.bind(slow).unwrap();
    a.a64(
        w(ldr(X16, X28, 0)),
        Form::A64Ldst64Imm12,
        Target::Runtime(RUNTIME),
    )
    .unwrap();
    a.put32(w(blr(X16)));
    if stub_call {
        a.a64(w(bl(0)), Form::A64Branch26, Target::Stub(STUB))
            .unwrap();
    }
    a.bind(done).unwrap();
    a.put32(w(ldp(FP, LR, SP, 16, PairMode::Post)));
    a.put32(ret());
    a.finish().unwrap()
}

/// Emits one x86-64 instruction with a field, at its field offset.
fn emit(a: &mut Assembler, i: x64::Insn, form: Form, target: Target) {
    let field = i.field().expect("a field form");
    a.x64(i.as_bytes(), field, form, target).unwrap();
}

/// The x86-64 form of [`a64_function`]: `jcc`, `jmp` and `call` rel32 to labels (Local),
/// and a call through the isolate register (`mov r11, [r15 + disp32]`, Runtime, then
/// `call r11`). Whole instructions go through `Assembler::put`, so each field's instruction
/// start is a known boundary. With `stub_call`, also a `call rel32` to a stub: JIT only (the
/// unit finalizer has no pc-relative Stub form, H34-Q4).
fn x64_function(stub_call: bool) -> CodeDesc {
    use x64::*;
    let ok = |r: Result<Insn, EncError>| r.expect("encodes");
    let mut a = Assembler::new(Arch::X64);
    let (top, slow, done, leaf) = (a.new_label(), a.new_label(), a.new_label(), a.new_label());
    a.put(push(RBP).as_bytes());
    a.put(mov_rr(RBP, RSP).as_bytes());
    a.bind(top).unwrap();
    a.put(test(RDI, RDI).as_bytes());
    emit(
        &mut a,
        ok(jcc_rel32(Cond::E, 0)),
        Form::X64Rel32,
        Target::Local(slow),
    );
    a.put(sub_ri(RDI, 1).as_bytes());
    emit(
        &mut a,
        ok(jcc_rel32(Cond::Ne, 0)),
        Form::X64Rel32,
        Target::Local(top),
    );
    emit(
        &mut a,
        ok(call_rel32(0)),
        Form::X64Rel32,
        Target::Local(leaf),
    );
    emit(
        &mut a,
        ok(jmp_rel32(0)),
        Form::X64Rel32,
        Target::Local(done),
    );
    a.bind(slow).unwrap();
    emit(
        &mut a,
        load_disp32(R11, Mem::new(R15, 0)),
        Form::X64Disp32,
        Target::Runtime(RUNTIME),
    );
    a.put(call_r(R11).as_bytes());
    if stub_call {
        emit(
            &mut a,
            ok(call_rel32(0)),
            Form::X64Rel32,
            Target::Stub(STUB),
        );
    }
    a.bind(done).unwrap();
    a.put(pop(RBP).as_bytes());
    a.put(ret().as_bytes());
    a.bind(leaf).unwrap();
    a.put(mov_ri(RAX, 1).as_bytes());
    a.put(ret().as_bytes());
    a.finish().unwrap()
}

/// The 2 functions without the stub call.
fn functions() -> [CodeDesc; 2] {
    [a64_function(false), x64_function(false)]
}

/// A JIT environment of `common::TestJit` with the text placed at `code`.
#[cfg(feature = "jit")]
struct At(u64);

#[cfg(feature = "jit")]
impl ep9_masm::JitEnv for At {
    fn code_address(&self) -> u64 {
        self.0
    }
    fn stub(&self, id: u32) -> Option<u64> {
        common::TestJit.stub(id)
    }
    fn runtime(&self, id: u32) -> Option<u64> {
        common::TestJit.runtime(id)
    }
    fn runtime_slot(&self, id: u32) -> Option<i64> {
        common::TestJit.runtime_slot(id)
    }
    fn link(&self, index: u32) -> Option<u64> {
        common::TestJit.link(index)
    }
    fn ic_cell(&self, index: u32) -> Option<u64> {
        common::TestJit.ic_cell(index)
    }
    fn root_slot(&self, index: u32) -> Option<i64> {
        common::TestJit.root_slot(index)
    }
    fn deopt_entry(&self) -> u64 {
        common::TestJit.deopt_entry()
    }
    fn heap_const(&self, index: u32) -> Option<u64> {
        common::TestJit.heap_const(index)
    }
}

#[cfg(feature = "jit")]
use ep9_masm::JitEnv as _;

/// Each function has the field forms it should have: the test covers every relocated form of
/// the encoder that T1 v1 uses (H38 D6: no direct call out of a code object).
#[test]
fn the_functions_hold_every_relocated_encoder_form() {
    let [a, x] = functions();
    let forms = |d: &CodeDesc| {
        let mut f: Vec<(Form, bool)> = d
            .relocs
            .iter()
            .map(|r| (r.form, matches!(r.target(), Some(Target::Local(_)))))
            .collect();
        f.sort_by_key(|&(form, local)| (format!("{form:?}"), local));
        f.dedup();
        f
    };
    assert_eq!(
        forms(&a),
        [
            (Form::A64Branch14, true),
            (Form::A64Branch19, true),
            (Form::A64Branch26, true),
            (Form::A64Ldst64Imm12, false),
        ]
    );
    assert_eq!(
        forms(&x),
        [(Form::X64Disp32, false), (Form::X64Rel32, true)]
    );
    // B.cond, CBZ and CBNZ share A64Branch19, and TBZ and TBNZ share A64Branch14: count words.
    assert_eq!(a.relocs.len(), 7);
    // jcc twice, call and jmp to labels, and the Runtime load.
    assert_eq!(x.relocs.len(), 5);
}

/// `finalize_jit` writes each field: a Local gets the distance from its pc base to the
/// label, the Runtime load gets the RuntimeTable slot (an offset from the isolate register),
/// and no byte outside the fields changes.
#[cfg(feature = "jit")]
#[test]
fn finalize_jit_writes_each_encoder_field() {
    for d in functions() {
        let jit = ep9_masm::finalize_jit(&d, &common::TestJit).expect("finalize_jit");
        assert_eq!(jit.text.len(), d.text.len());
        assert!(jit.exits.is_empty() && jit.embedded.is_empty());
        let mut in_field = vec![false; d.text.len()];
        for r in &d.relocs {
            let at = r.at as usize;
            let got = r.form.read(&jit.text, at);
            let want = match r.target().expect("a known kind") {
                Target::Local(l) => {
                    i64::from(d.labels[l.0 as usize].expect("bound"))
                        - i64::from(r.at + r.form.pc_base())
                }
                Target::Runtime(id) => common::TestJit.runtime_slot(id).unwrap(),
                t => panic!("{t:?}: not a form of these functions"),
            };
            assert_eq!(got, want, "{:?} {:?} at {at}", d.arch, r.form);
            assert_ne!(want, 0, "a written field is not the 0 of the emitter");
            // On AArch64 the field is the word: its opcode bits stay (Form::write checks).
            match d.arch {
                Arch::A64 => {
                    let mut t = jit.text.clone();
                    assert_eq!(r.form.write(&mut t, at, want), Ok(()));
                }
                Arch::X64 => in_field[at..at + 4].fill(true),
            }
        }
        if d.arch == Arch::X64 {
            for (i, (a, b)) in d.text.iter().zip(&jit.text).enumerate() {
                if !in_field[i] {
                    assert_eq!(a, b, "x86-64 byte {i} outside the fields");
                }
            }
        }
    }
}

/// `finalize_unit` takes the same functions: 0 text relocations (`check_text`), each Runtime
/// load through the isolate register (`check_register_loads`), and the text is the JIT text
/// (both test environments give the same RuntimeTable slot): the T1 body is also the A3 body
/// (D13).
#[cfg(feature = "aot")]
#[test]
fn finalize_unit_takes_the_encoder_forms_with_zero_text_relocations() {
    for d in functions() {
        let u = common::emit_unit(&d);
        let loads = ep9_masm::check_register_loads(d.arch, u.text(), u.fields());
        assert!(loads.is_empty(), "{:?}: {loads:?}", d.arch);
        assert!(u.rw().is_empty() && u.exits().is_empty());
        #[cfg(feature = "jit")]
        assert_eq!(
            u.text(),
            ep9_masm::finalize_jit(&d, &common::TestJit).unwrap().text,
            "{:?}: unit text = JIT text",
            d.arch
        );
    }
    // The stub call has no unit form (H34-Q4 is open): the unit finalizer refuses it.
    for d in [a64_function(true), x64_function(true)] {
        let e = ep9_masm::finalize_unit(&d, &common::TestUnit).unwrap_err();
        assert!(
            matches!(e, ep9_masm::FinalizeError::FormNotBuilt { .. }),
            "{:?}: {e}",
            d.arch
        );
    }
}

/// H38 R3 at the ep9_masm level (the H34:101 test form): the JIT text of each function is the
/// same bytes at other code addresses. The negative control adds one direct call to a stub:
/// then the texts at 2 addresses (both in reach of the stub) differ, at that field only.
#[cfg(feature = "jit")]
#[test]
fn the_jit_text_is_the_same_bytes_at_two_code_addresses() {
    let (p, q) = (At(0x1_0000_0000), At(0x1_0200_0000));
    for d in functions() {
        let tp = ep9_masm::finalize_jit(&d, &p).unwrap().text;
        for env in [&q, &At(0x7f00_1234_5000)] {
            let t = ep9_masm::finalize_jit(&d, env).unwrap().text;
            assert_eq!(tp, t, "{:?} at {:#x}", d.arch, env.0);
        }
    }
    for d in [a64_function(true), x64_function(true)] {
        let tp = ep9_masm::finalize_jit(&d, &p).unwrap().text;
        let tq = ep9_masm::finalize_jit(&d, &q).unwrap().text;
        assert_ne!(tp, tq, "{:?}: the stub call depends on the address", d.arch);
        let stub = d
            .relocs
            .iter()
            .find(|r| r.target() == Some(Target::Stub(STUB)))
            .expect("the stub call");
        let at = stub.at as usize;
        let size = stub.form.size();
        assert_eq!(tp[..at], tq[..at], "{:?}", d.arch);
        assert_eq!(tp[at + size..], tq[at + size..], "{:?}", d.arch);
    }
}
