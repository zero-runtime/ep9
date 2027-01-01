//! Unit text is the text of the JIT for a request with no run-local id, byte for byte: `whole.rs` runs that text,
//! so what it proves holds for a unit too. And it names no cell of a heap.

mod common;

use common::check::trained;
use common::functions::{GOLDEN, KERNELS};
use ep9_masm::{Arch, RelocKind};
use ep9_opt::request::*;
use ep9_opt::{CompileRequest, compile};

#[test]
fn unit_text_is_the_text_of_the_jit_with_no_live_ids() {
    let (mut same, mut refused) = (0, 0);
    for &(src, function, train) in GOLDEN.iter().chain(KERNELS.iter().map(|k| &k.1)) {
        trained(src, function, train, |t| {
            for arch in [Arch::A64, Arch::X64] {
                for control in [Control::Nested, Control::Threaded] {
                    t.with(
                        |r| (r.arch, r.control, r.live, r.inlinees) = (arch, control, None, &[]),
                        |jit| {
                            for lowering in [Lowering::Jitless, Lowering::Hybrid] {
                                let unit = CompileRequest {
                                    target: Target::Unit { slot: 0 },
                                    lowering,
                                    guards: GuardTable::AOT,
                                    ..*jit
                                };
                                match (compile(jit), compile(&unit)) {
                                    (Ok(a), Ok(b)) => {
                                        assert_eq!(a.desc.text, b.desc.text, "{}", src);
                                        assert_eq!(a.desc.relocs, b.desc.relocs, "{}", src);
                                        assert_eq!(a.deopt, b.deopt, "{}", src);
                                        let cell = RelocKind::HeapConst.code();
                                        assert!(b.desc.relocs.iter().all(|r| r.code != cell));
                                        same += 1;
                                    }
                                    (a, b) => {
                                        assert_eq!(a.err(), b.err(), "{}", src);
                                        refused += 1;
                                    }
                                }
                            }
                        },
                    );
                }
            }
        });
    }
    assert!(same > 100, "{same} texts, {refused} refusals");
}
