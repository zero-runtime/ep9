//! The shared routines (`templates/shared.rs`) in the text.
//!
//! | Test | It shows |
//! |---|---|
//! | `a_routine_is_a_leaf` | aarch64, for each function of the corpus: a routine has no call (it would lose the return address), no access through the data register, none through the frame pointer but the read of the function word, and ends in `ret` |
//! | `a_routine_of_the_generator_steps_is_a_leaf` | the same for the routines of `templates/generator.rs`, but these copy registers and parameters of the frame |
//! | `each_routine_is_there_one_time` | 100 sites of 1 kind in 1 function have the routine text of 20 sites |
//! | `the_sizes_of_the_site_forms` | the text bytes of a site with a block of its own, of one that calls the routine, and of a named access past the site cap |
//! | `a_function_of_more_than_1_mib_finalizes` | text of more than 1 MiB, with a routine call in the body, in the cold blocks, and in both: each call reaches its routine (aarch64: `adr` reaches 1 MiB) |
//! | `the_text_depends_on_the_bytecode_only` | 2 translations are the same |
//! | `a_context_leave_can_stop_the_process` | `TestControls::context_trap`: the leave of a context test has the stop, the one of a hole has none |

mod common;

use common::{CORPUS, Jit, OWN_SITES, request, unit};
use ep9_baseline::{Arch, CompileRequest, Control, DataReg, Translation, translate};
use ep9_masm::finalize_jit;

/// The translation of function 1 of `src` with `own_sites` and `sites_max`.
fn text(src: &str, arch: Arch, own_sites: u32, sites_max: u32) -> Translation {
    text_in(Control::Nested, src, arch, own_sites, sites_max)
}

/// [`text`] in the form `control`.
fn text_in(control: Control, src: &str, arch: Arch, own_sites: u32, sites_max: u32) -> Translation {
    let u = unit(src);
    let mut r = request(&u.functions[1], arch, DataReg::Vector);
    r.control = control;
    r.layout.shared.own_sites = own_sites;
    r.layout.ic.sites_max = sites_max;
    translate(&r).expect("translates")
}

/// The text offsets of the shared routines of `t`.
fn routines(t: &Translation) -> std::ops::Range<usize> {
    let [start, end] = t.share.routines.map(|at| at as usize);
    start..end
}

/// `blr`, `bl`.
fn is_call(w: u32) -> bool {
    w & 0xffff_fc1f == 0xd63f_0000 || w >> 26 == 0b10_0101
}

/// A load or a store (bits 25 to 27 = x100 or x110) whose base (bits 5 to 9) is one of `bases`.
fn is_access(w: u32, bases: &[u32]) -> bool {
    w >> 25 & 0b101 == 0b100 && bases.contains(&(w >> 5 & 31))
}

/// `function f(o, v) { ...; }` with `n` copies of the statement `site`.
fn sites(site: &str, n: usize) -> String {
    format!("function f(o, v) {{ {} }}", site.repeat(n))
}

#[test]
fn a_routine_is_a_leaf() {
    let (mut words, mut reads) = (0, 0);
    // `ldur x?, [x26, #fp_function_info]`: the same word at each site, which no text writes.
    let at = common::layout().fp_function_info as u32 & 0x1ff;
    let function = 0xf840_0000 | at << 12 | 26 << 5;
    for src in CORPUS {
        for f in &unit(src).functions {
            for control in [Control::Nested, Control::Threaded] {
                let r = CompileRequest {
                    control,
                    ..request(f, Arch::A64, DataReg::Vector)
                };
                let t = translate(&r).expect("translates");
                let near = routines(&t);
                words += near.len() / 4;
                let word = |at: usize| {
                    let b = &t.desc.text[at..at + 4];
                    u32::from_le_bytes(b.try_into().expect("a word"))
                };
                for at in near.clone().step_by(4) {
                    let w = word(at);
                    assert!(!is_call(w), "a call at {at}: {w:#x}");
                    let read = w & !31 == function;
                    reads += u32::from(read);
                    assert!(read || !is_access(w, &[26, 27, 31]), "{at}: {w:#x}");
                }
                if !near.is_empty() {
                    // `ret`, or the jump of `Near::Call` to entry 26: `br x16`.
                    let last = word(near.end - 4);
                    assert!([0xd65f_03c0, 0xd61f_0200].contains(&last), "{last:#x}");
                }
            }
        }
    }
    assert!(words > 10_000, "{words} words of routines");
    assert!(reads > 0, "no routine reads the name of a megamorphic site");
}

#[test]
fn a_routine_of_the_generator_steps_is_a_leaf() {
    for src in [
        "function* f(a, b) { let c = a; for (;;) { c += yield c; yield* b; } }",
        "async function f(a, b) { for (const x of a) b += await x; return b; }",
        "async function* f(a) { for await (const x of a) yield x; }",
    ] {
        for control in [Control::Nested, Control::Threaded] {
            let t = text_in(control, src, Arch::A64, OWN_SITES, 256);
            let [start, end] = t.share.generator_routines.map(|at| at as usize);
            assert_eq!(start, routines(&t).end, "{src}");
            let words: Vec<u32> = t.desc.text[start..end]
                .chunks(4)
                .map(|w| u32::from_le_bytes(w.try_into().expect("a word")))
                .collect();
            for w in &words {
                assert!(!is_call(*w) && !is_access(*w, &[27, 31]), "{src}: {w:#x}");
            }
            assert!(words.iter().any(|w| is_access(*w, &[26])), "{src}");
            assert_eq!(words.last(), Some(&0xd65f_03c0), "the last word is `ret`");
        }
    }
}

#[test]
fn each_routine_is_there_one_time() {
    for site in [
        "o.a;",
        "o.a = v;",
        "o - v;",
        "o / v;",
        "o / 3;",
        "o < v;",
        "o === v;",
        "o instanceof v;",
        "o[1] = v;",
        "o | v;",
        "o ? 1 : v;",
    ] {
        for arch in [Arch::A64, Arch::X64] {
            let len = |n| routines(&text(&sites(site, n), arch, OWN_SITES, 256)).len();
            assert!(len(20) > 0, "{site} {arch:?}");
            assert_eq!(len(20), len(100), "{site} {arch:?}");
        }
    }
}

#[test]
fn the_sizes_of_the_site_forms() {
    // The site; for aarch64 and x86-64: its bytes with a block of its own, with the routine, and
    // past the site cap. The statement ends in the site, so nothing else is in the bytes.
    let rows: [(&str, [u32; 3], [u32; 3]); 9] = [
        ("o.a;", [180, 124, 60], [250, 168, 72]),
        ("o.a();", [368, 240, 176], [494, 298, 202]),
        ("o.a = v;", [212, 156, 64], [286, 197, 76]),
        ("o - v;", [216, 88, 88], [334, 114, 114]),
        ("o / 3;", [224, 64, 64], [369, 75, 75]),
        ("o < v;", [164, 92, 92], [219, 111, 111]),
        ("o === v;", [316, 92, 92], [421, 111, 111]),
        ("ga;", [196, 196, 56], [246, 246, 68]),
        ("o[v];", [292, 292, 80], [381, 381, 93]),
    ];
    let got = rows.map(|(site, ..)| {
        let size = |arch, own, max| {
            let len = |n| text(&sites(site, n), arch, own, max).desc.text.len() as u32;
            (len(40) - len(20)) / 20
        };
        let forms = |arch| {
            [
                size(arch, 1000, 1000),
                size(arch, 0, 1000),
                size(arch, 0, 1),
            ]
        };
        (site, forms(Arch::A64), forms(Arch::X64))
    });
    assert_eq!(got, rows, "(site, aarch64, x86-64)");
    // Form T: the block of a named access has a table call for a miss, and 2 jumps to the shared ways of the
    // accessors.
    let rows: [(&str, [u32; 3], [u32; 3]); 2] = [
        ("o.a;", [176, 120, 48], [238, 156, 48]),
        ("o.a = v;", [212, 156, 56], [278, 189, 56]),
    ];
    let got = rows.map(|(site, ..)| {
        let forms = |arch| {
            [(1000, 1000), (0, 1000), (0, 1)].map(|(own, max)| {
                let len = |n| {
                    let t = text_in(Control::Threaded, &sites(site, n), arch, own, max);
                    t.desc.text.len() as u32
                };
                (len(40) - len(20)) / 20
            })
        };
        (site, forms(Arch::A64), forms(Arch::X64))
    });
    assert_eq!(got, rows, "form T: (site, aarch64, x86-64)");
}

#[test]
fn a_function_of_more_than_1_mib_finalizes() {
    // A named access past the site cap and `instanceof` call the routine in the body, an operator
    // on 2 numbers in a cold block. The sum makes both parts of the text long, each below 1 MiB on
    // aarch64.
    for site in [
        "o.a; v = v + o * v;",
        "o.a = v; v = v + o * v;",
        "o instanceof v; v = v + o * v;",
        "v = (v | 0) + o * v;",
    ] {
        let u = unit(&sites(site, 6000));
        for arch in [Arch::A64, Arch::X64] {
            for control in [Control::Nested, Control::Threaded] {
                let r = CompileRequest {
                    control,
                    ..request(&u.functions[1], arch, DataReg::Vector)
                };
                let t = translate(&r).expect("translates");
                let len = t.desc.text.len();
                let at = format!("{site} {arch:?} {control:?}: {len} bytes");
                assert!(!routines(&t).is_empty() && len > 1 << 20, "{at}");
                let code = finalize_jit(&t.desc, &Jit { at: 0x4000 });
                assert!(code.is_ok(), "{at}: {:?}", code.err());
            }
        }
    }
}

#[test]
fn the_text_depends_on_the_bytecode_only() {
    for arch in [Arch::A64, Arch::X64] {
        let src = sites("o.a = v.b - 1; v[o.c] = o === v;", 30);
        let [a, b] = [0; 2].map(|_| text(&src, arch, OWN_SITES, 256));
        assert!(a.desc.text == b.desc.text && a.sites == b.sites, "{arch:?}");
    }
}

/// The only sign of a wrong guess of the context slots (`templates/block.rs`, `needs`) is this stop, so a
/// text without it would hide one: each program gives the right results in T0 too.
#[test]
fn a_context_leave_can_stop_the_process() {
    let size = |src: &str, arch, context_trap| {
        let u = unit(src);
        let mut r = request(&u.functions[1], arch, DataReg::Vector);
        r.tests.context_trap = context_trap;
        translate(&r).expect("translates").desc.text.len()
    };
    let context = "function f() { let c = 1; const g = () => c; return c; }";
    let hole = "function f(a) { if (a) return l; let l = 1; return l; }";
    // The address 0, and the load from it.
    for (arch, stop) in [(Arch::A64, 4 + 4), (Arch::X64, 7 + 3)] {
        assert_eq!(
            size(context, arch, true) - size(context, arch, false),
            stop,
            "{arch:?}"
        );
        assert_eq!(size(hole, arch, true), size(hole, arch, false), "{arch:?}");
    }
}

#[test]
fn shared_routines_slab_and_translate_shared_work_while_aot_keeps_local() {
    use common::Unit;
    use ep9_baseline::{SHARED_ROUTINE_COUNT, shared_routines, translate_shared};
    use ep9_masm::{JitEnv, RelocKind, finalize_unit};

    struct StubEnv {
        at: u64,
        split: (u32, i64),
        stubs: [u64; SHARED_ROUTINE_COUNT],
    }
    impl JitEnv for StubEnv {
        fn code_address(&self) -> u64 {
            self.at
        }
        fn split(&self) -> (u32, i64) {
            self.split
        }
        fn stub(&self, id: u32) -> Option<u64> {
            self.stubs.get(id as usize).copied()
        }
        fn runtime(&self, _: u32) -> Option<u64> {
            None
        }
        fn runtime_slot(&self, id: u32) -> Option<i64> {
            Some(8 * i64::from(id))
        }
        fn link(&self, _: u32) -> Option<u64> {
            None
        }
        fn ic_cell(&self, _: u32) -> Option<u64> {
            None
        }
        fn ic_offset(&self, index: u32) -> Option<i64> {
            Some(16 + 8 * i64::from(index))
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

    let src = "function f(o, v, k) {
        let s = o.a + o.b + o.m(v) + o[k];
        o.c = s;
        if (o instanceof v) return s / v;
        return (s | 0) + (o === v ? 1 : 2);
    }";
    let u = unit(src);
    for arch in [Arch::A64, Arch::X64] {
        for control in [Control::Nested, Control::Threaded] {
            let mut req = request(&u.functions[1], arch, DataReg::Vector);
            req.control = control;
            let slab = shared_routines(arch, control, req.layout, &Default::default())
                .expect("shared routines");
            assert!(
                slab.desc
                    .relocs
                    .iter()
                    .all(|r| r.kind() == Some(RelocKind::Local)),
                "{arch:?} {control:?}: shared slab must have Local relocs only"
            );
            for (id, &off) in slab.entries.iter().enumerate() {
                assert!(
                    (off as usize) < slab.desc.text.len(),
                    "{arch:?} {control:?}: stub {id} offset {off} out of bounds"
                );
            }
            let slab_base = 0x10_0000u64;
            let _slab_code =
                finalize_jit(&slab.desc, &Jit { at: slab_base }).expect("finalize slab");
            let stubs = slab.entries.map(|off| slab_base + u64::from(off));

            let local = translate(&req).expect("local translate");
            let shared = translate_shared(&req).expect("shared translate");
            assert_eq!(shared.share.routines[0], shared.share.routines[1]);
            assert!(
                shared.desc.text.len() < local.desc.text.len(),
                "{arch:?} {control:?}: shared ({}) must be smaller than local ({})",
                shared.desc.text.len(),
                local.desc.text.len()
            );
            assert!(
                shared
                    .desc
                    .relocs
                    .iter()
                    .any(|r| r.kind() == Some(RelocKind::Stub)),
                "{arch:?} {control:?}: shared translation must emit RelocKind::Stub"
            );
            // Finalizes both contiguous and split hot/cold.
            let cut = shared.share.generator_routines[1];
            assert!(cut > 0 && (cut as usize) < shared.desc.text.len());
            for split in [(u32::MAX, 0), (cut, 0x3_0000)] {
                let code = finalize_jit(
                    &shared.desc,
                    &StubEnv {
                        at: 0x20_0000,
                        split,
                        stubs,
                    },
                )
                .expect("finalize shared");
                assert_eq!(code.text.len(), shared.desc.text.len());
            }

            // AOT unit requests must fall back to local copies and pass zero_text_relocations.
            let aot_req = CompileRequest {
                data: DataReg::UnitRw { slot: 0 },
                ..req
            };
            let aot = translate_shared(&aot_req).expect("aot translate");
            assert!(
                aot.desc
                    .relocs
                    .iter()
                    .all(|r| r.kind() != Some(RelocKind::Stub)),
                "{arch:?} {control:?}: AOT must not emit RelocKind::Stub"
            );
            finalize_unit(&aot.desc, &Unit).expect("AOT finalize_unit passes no-bl check");
        }
    }
}
