//! The table entries of the construct seam and the throw seam (routes T1-CONSTRUCT-RECORD and
//! T1-UNWIND-AT-FP), for every function of the corpus on both targets: a `Construct` calls
//! entry 20 `construct` and never entry 1 `call_any`; a `Throw` calls entry 21 `unwind_frame`
//! at its offset; no code calls entry 7 `unwind` (its walk goes on below the frame).

mod common;

use common::{CORPUS, layout, request, unit};
use ep9_baseline::{Arch, DataReg, translate};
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
