//! Many functions in one unit text (`ep9_baseline::piece`).
//!
//! | Test | It shows |
//! |---|---|
//! | `the_text_of_a_function_is_the_text_of_the_jit` | for the corpus, 2 architectures and 2 forms: the functions of a piece are the ones of `translate_shared`, byte for byte but for the distances of their calls; each call goes to the routine that it names; the text has no relocation |
//! | `a_piece_has_only_the_routines_that_its_functions_call` | the routines of 1 function are fewer than the ones of all, and a second function that calls the same ones adds none |
//! | `a_piece_with_no_call_has_no_routine` | the first function starts at 0 |

mod common;

use common::{CORPUS, Unit, layout, request, unit};
use ep9_baseline::piece::{PLACE, PieceFacts, Wanted, piece, routines_len};
use ep9_baseline::{
    Arch, CompileRequest, Control, DataReg, SiteTexts, Translation, shared_routines,
    translate_shared,
};
use ep9_masm::{FormClass, Target, finalize_unit};

fn facts(arch: Arch, control: Control) -> PieceFacts {
    PieceFacts {
        arch,
        control,
        layout: layout(),
        texts: SiteTexts::default(),
    }
}

/// Each function of `src`, translated.
fn translations(src: &str, facts: &PieceFacts) -> Vec<Translation> {
    let all = unit(src);
    let one = |f| {
        let r = CompileRequest {
            control: facts.control,
            ..request(f, facts.arch, DataReg::Vector)
        };
        translate_shared(&r).expect("translates")
    };
    all.functions.iter().map(one).collect()
}

/// The calls of routines in `t`: where the field is, and the routine.
fn calls(t: &Translation) -> Vec<(usize, u32)> {
    let stub = |r: &ep9_masm::Reloc| match r.target() {
        Some(Target::Stub(id)) if r.form.class() == FormClass::PcRelative => {
            Some((r.at as usize, id))
        }
        _ => None,
    };
    t.desc.relocs.iter().filter_map(stub).collect()
}

/// Where the call with the field at `at` goes.
fn target(arch: Arch, text: &[u8], at: usize) -> usize {
    let word = i32::from_le_bytes(text[at..at + 4].try_into().unwrap());
    let (from, by) = match arch {
        Arch::A64 => (at, (word << 6 >> 6) * 4),
        Arch::X64 => (at + 4, word),
    };
    (from as i64 + i64::from(by)) as usize
}

#[test]
fn the_text_of_a_function_is_the_text_of_the_jit() {
    let mut seen = 0;
    for arch in [Arch::A64, Arch::X64] {
        for control in [Control::Threaded, Control::Nested] {
            let facts = facts(arch, control);
            let slab = shared_routines(arch, control, facts.layout, &facts.texts).unwrap();
            for src in CORPUS {
                let all = translations(src, &facts);
                let p = piece(&facts, &all.iter().collect::<Vec<_>>()).expect("a piece");
                let code = finalize_unit(&p.desc, &Unit).expect("no relocation");
                let text = code.text();
                assert_eq!(p.functions.len(), all.len());
                let mut end = p.shared as usize;
                for (t, &start) in all.iter().zip(&p.functions) {
                    let start = start as usize;
                    assert!(start.is_multiple_of(PLACE) && start >= end && start - end < PLACE);
                    end = start + t.desc.text.len();
                    // The table, the IC words and the branches inside have the values of a text alone.
                    let calls = calls(t);
                    let mut alone = t.desc.clone();
                    alone
                        .relocs
                        .retain(|r| !calls.iter().any(|c| c.0 == r.at as usize));
                    let mut got = text[start..end].to_vec();
                    let mut want = alone.text.clone();
                    for r in &t.desc.relocs {
                        let at = r.at as usize;
                        got[at..at + 4].fill(0);
                        want[at..at + 4].fill(0);
                    }
                    assert!(got == want, "{arch:?} {control:?} {src}");
                    for (at, id) in calls {
                        let to = target(arch, text, start + at);
                        assert!(to < p.shared as usize, "{src}: a call out of the routines");
                        // The first bytes of the routine in the slab: up to its first field, or to the
                        // next routine.
                        let from = slab.entries[id as usize] as usize;
                        let fields = slab.desc.relocs.iter().map(|r| r.at as usize);
                        let next = slab
                            .entries
                            .iter()
                            .map(|&e| e as usize)
                            .filter(|&e| e > from);
                        let stops = fields.filter(|&f| f >= from).chain(next);
                        let stop = stops.min().unwrap_or(from + 16);
                        let n = (stop - from).min(16).min(p.shared as usize - to);
                        assert_eq!(
                            text[to..to + n],
                            slab.desc.text[from..from + n],
                            "{src}: {id}"
                        );
                        seen += usize::from(n > 0);
                    }
                }
                assert_eq!(end, text.len());
            }
        }
    }
    assert!(seen > 1000, "{seen} calls");
}

#[test]
fn a_piece_has_only_the_routines_that_its_functions_call() {
    for arch in [Arch::A64, Arch::X64] {
        let facts = facts(arch, Control::Threaded);
        let one = "function f(o) { return o.a - o.b; }";
        let two = "function f(o) { return o.a - o.b; } function g(o) { return o.c - o.d; }";
        let more =
            "function f(o) { return o.a - o.b; } function g(o, p) { return new o(p).x < p[o]; }";
        let shared = |src: &str| {
            let all = translations(src, &facts);
            let mut wanted = Wanted::default();
            let new: Vec<bool> = all[1..].iter().map(|t| wanted.add(t)).collect();
            let p = piece(&facts, &all[1..].iter().collect::<Vec<_>>()).unwrap();
            let len = routines_len(&facts, &wanted).unwrap();
            assert_eq!(p.shared as usize, len);
            (len, new)
        };
        let (a, _) = shared(one);
        let (b, new) = shared(two);
        let (c, _) = shared(more);
        assert_eq!((b, new), (a, vec![true, false]), "{arch:?}");
        let slab = shared_routines(arch, facts.control, facts.layout, &facts.texts).unwrap();
        assert!(
            0 < a && a < c && c < slab.desc.text.len(),
            "{arch:?} {a} {c}"
        );
    }
}

#[test]
fn a_piece_with_no_call_has_no_routine() {
    for arch in [Arch::A64, Arch::X64] {
        let facts = facts(arch, Control::Threaded);
        let all = translations("function f(a) { return a; }", &facts);
        let p = piece(&facts, &[&all[1]]).unwrap();
        let n = calls(&all[1]).len();
        assert_eq!(
            (p.shared == 0, p.functions[0] == 0),
            (n == 0, n == 0),
            "{arch:?} {n}"
        );
        assert_eq!(n, 0);
    }
}
