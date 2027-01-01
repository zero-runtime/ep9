//! The table entries of the construct seam and the throw seam (routes T1-CONSTRUCT-RECORD and
//! T1-UNWIND-AT-FP), for every function of the corpus on both targets: a `Construct` calls
//! entry 20 `construct` and never entry 1 `call_any`; a `Throw` calls entry 21 `unwind_frame`
//! at its offset; no code calls entry 7 `unwind` (its walk goes on below the frame). Form T (the
//! CALL car): a call of the call seam calls entry 26 `call_site` and no other; a `Construct` calls
//! entry 30 `construct_site`; a `Throw` calls entry 7 `unwind` (the full
//! walk); so does the shared tail that the result 0 of
//! each step entry call jumps to with its offset (class S, class F, `ReThrow`: a throw that
//! stopped at the frame walks on); no code calls `call_any`, `construct`, `record_call`, `run_t0`
//! or `unwind_frame` (form T never
//! nests).

mod common;

use common::{CORPUS, layout, request, unit};
use ep9_baseline::{Arch, Class, Control, DataReg, OFF_IN_REGISTER, Seam, class_of, translate};
use ep9_bytecode::{Instructions, Opcode};

#[test]
fn the_seams_call_entries_20_and_21() {
    let rt = layout().rt;
    assert_eq!((rt.construct, rt.unwind_frame), (20, 21));
    let (mut constructs, mut throws) = (0, 0);
    for src in CORPUS {
        let u = unit(src);
        for (i, f) in u.functions.iter().enumerate() {
            for arch in [Arch::A64, Arch::X64] {
                let what = format!("{src}: function {i} {arch:?}");
                let t = translate(&request(f, arch, DataReg::UnitRw { slot: 3 }))
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                let at =
                    |off: u32, entry: u32| t.calls.iter().any(|c| c.off == off && c.entry == entry);
                assert!(
                    t.calls.iter().all(|c| c.entry != rt.unwind),
                    "{what}: a call of entry 7: {:?}",
                    t.calls
                );
                for insn in Instructions::new(&f.bytecode) {
                    let insn = insn.unwrap_or_else(|e| panic!("{what}: {e:?}"));
                    let off = insn.offset;
                    match insn.opcode {
                        Opcode::Construct => {
                            constructs += 1;
                            assert!(at(off, rt.construct), "{what}: Construct at {off}");
                            assert!(!at(off, rt.call_any), "{what}: call_any at {off}");
                        }
                        Opcode::Throw => {
                            throws += 1;
                            assert!(at(off, rt.throw), "{what}: throw at {off}");
                            assert!(at(off, rt.unwind_frame), "{what}: Throw at {off}");
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    // The corpus has `new Array(a)`, `new A(1)` and 2 `throw` statements; each counts on
    // both targets.
    assert!(constructs >= 4, "{constructs} Construct instructions");
    assert!(throws >= 4, "{throws} Throw instructions");
}

#[test]
fn form_t_seams_call_entries_22_and_7() {
    let rt = layout().rt;
    assert_eq!((rt.unwind, rt.call_push), (7, 22));
    assert_eq!((rt.access_push, rt.construct_site), (24, 30));
    assert_eq!((rt.call_site, rt.access_site), (26, 32));
    let nested = [
        rt.call_any,
        rt.construct,
        rt.record_call,
        rt.run_t0,
        rt.unwind_frame,
    ];
    let (mut calls, mut throws, mut steps, mut accesses) = (0, 0, 0, 0);
    for src in CORPUS {
        let u = unit(src);
        for (i, f) in u.functions.iter().enumerate() {
            for arch in [Arch::A64, Arch::X64] {
                let what = format!("{src}: function {i} {arch:?}");
                let r = ep9_baseline::CompileRequest {
                    control: Control::Threaded,
                    ..request(f, arch, DataReg::Vector)
                };
                let t = translate(&r).unwrap_or_else(|e| panic!("{what}: {e:?}"));
                let at =
                    |off: u32, entry: u32| t.calls.iter().any(|c| c.off == off && c.entry == entry);
                assert!(
                    t.calls.iter().all(|c| !nested.contains(&c.entry)),
                    "{what}: a nesting entry: {:?}",
                    t.calls
                );
                for insn in Instructions::new(&f.bytecode) {
                    let insn = insn.unwrap_or_else(|e| panic!("{what}: {e:?}"));
                    let off = insn.offset;
                    match class_of(insn.opcode) {
                        Class::Seam(s @ (Seam::Call { .. } | Seam::Construct)) => {
                            calls += 1;
                            let got: Vec<u32> = t
                                .calls
                                .iter()
                                .filter(|c| c.off == off)
                                // Offset 0 has the overflow block and its throw too.
                                .filter(|c| ![rt.unwind, rt.stack_overflow].contains(&c.entry))
                                .map(|c| c.entry)
                                .collect();
                            let want: &[u32] = match s {
                                Seam::Construct => &[rt.construct_site],
                                _ => &[rt.call_site],
                            };
                            assert_eq!(got, want, "{what}: the calls at {off}");
                        }
                        Class::Seam(Seam::Throw) if insn.opcode == Opcode::Throw => {
                            throws += 1;
                            assert!(at(off, rt.throw), "{what}: throw at {off}");
                            assert!(at(off, rt.unwind), "{what}: unwind at {off}");
                        }
                        // Their text makes no call at all.
                        Class::Step
                            if matches!(
                                insn.opcode,
                                Opcode::ForInStep
                                    | Opcode::JumpIfForInDone
                                    | Opcode::SetPendingMessage
                            ) => {}
                        Class::Step | Class::Family(_) | Class::Seam(Seam::Throw) => {
                            steps += 1;
                            // A named access goes to the routine of the accessors in place of a step.
                            if at(off, rt.access_site) {
                                accesses += 1;
                                continue;
                            }
                            let to_tail = t.tail_jumps.iter().any(|j| j.1 == off);
                            let tail = at(OFF_IN_REGISTER, rt.unwind);
                            assert!(to_tail && tail, "{what}: step unwind at {off}");
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    assert!(calls >= 8, "{calls} call seams");
    assert!(throws >= 4, "{throws} Throw instructions");
    assert!(
        steps - accesses >= 8,
        "{steps} step entry calls, {accesses} accesses"
    );
    assert!(accesses >= 4, "{accesses} accesses");
}
