//! Tests of the results that the VM keeps for the next pattern operation (`regexp/results.rs`,
//! the end of `abi/regexp.rs`). ep9_vm tests have no RegExp builtins, so `new RegExp`, literals
//! and what a script can see are tested in `ep9_builtins/tests/regexp_kept.rs` with node's lines;
//! these tests drive the cache from Rust.
//!
//! | Test | Shows |
//! |---|---|
//! | `the_second_miss_makes_an_entry` | when the matches of a replace are kept, what the entry gives, and each key that does not take it: other flags, a string that is no atom, another program after `compile`, the fast paths off |
//! | `a_split_gives_a_new_array_each_time` | the pieces of a kept split, in an Array of the shape that `new_array` and `push_substrings` make |
//! | `an_entry_goes_at_a_major_collection` | a new entry lives through its first collection, minor or major, and goes at the next major one |
//! | `the_cache_is_bounded` | many keys, big results and too big ones |
//! | `the_kept_results_hold_under_gc_stress` | a collection before every allocation |

use super::{config, isolate};
use crate::runtime::Runtime;
use crate::{
    BatchEnd, Cx, Dispatch, Isolate, JsArray, JsObject, JsString, Local, MatchBatch, shape,
};

/// The atom with the text `t`.
fn atom<'s>(cx: &mut Cx<'s>, t: &str) -> Local<'s, JsString> {
    let s = cx.new_string(t).unwrap();
    let k: Local<'s> = Local::from_bits(cx.intern(s).bits());
    k.as_string().unwrap()
}

fn re<'s>(cx: &mut Cx<'s>, p: &str, f: &str) -> Local<'s, JsObject> {
    let proto = cx.new_object().value();
    let (p, f) = (atom(cx, p), atom(cx, f));
    cx.regexp_create(proto, p, f).unwrap()
}

/// All matches of `r` in `s` from the matcher.
fn all<'s>(cx: &mut Cx<'s>, r: Local<'s, JsObject>, s: Local<'s, JsString>) -> MatchBatch {
    let (mut all, mut b, mut at) = (MatchBatch::new(), MatchBatch::new(), 0);
    loop {
        let end = cx.regexp_exec_batch(r, s, at, &mut b).unwrap();
        all.append(&b);
        match end {
            BatchEnd::Done => return all,
            BatchEnd::More(i) => at = i,
        }
    }
}

/// One replace: the texts of the matches and whether they come from an entry that was there, or
/// `None` if the VM keeps nothing.
fn replace<'s>(
    cx: &mut Cx<'s>,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
) -> Option<(Vec<Option<String>>, bool)> {
    let mut b = MatchBatch::new();
    let kept = cx.regexp_kept_matches(r, s, &mut b);
    let m = all(cx, r, s);
    let hit = kept.is_some();
    let texts = kept.or_else(|| cx.regexp_keep_matches(r, s, &m))?;
    let groups = m.group_count();
    let mut out = Vec::new();
    for i in 0..m.len() {
        if hit {
            assert_eq!(b.whole(i), m.whole(i));
        }
        for g in 0..=groups {
            let v = cx.regexp_kept_text(texts, groups, i, g);
            out.push((!v.is_undefined()).then(|| cx.to_rust_string(v).unwrap()));
        }
    }
    Some((out, hit))
}

/// Runs `f` in a new isolate, then collects and verifies the heap.
fn with_cx(stress: bool, f: impl FnOnce(&mut Cx<'_>, &Runtime)) {
    let mut iso = isolate(config(Dispatch::DEFAULT, stress));
    {
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        f(&mut cx, &iso.rt);
    }
    iso.collect_garbage();
    iso.verify_heap().unwrap();
}

#[test]
fn the_second_miss_makes_an_entry() {
    with_cx(false, |cx, rt| {
        let kept = || rt.regexp_programs.kept().0;
        let want: Vec<Option<String>> = ["a1", "a", "1", "b", "b", "", "c22", "c", "22"]
            .repeat(8)
            .iter()
            .map(|t| (!t.is_empty()).then(|| t.to_string()))
            .collect();
        let text = "a1 b c22 ".repeat(8);
        let r = re(cx, "([a-z])(\\d+)?", "g");
        let s = atom(cx, &text);
        assert_eq!(replace(cx, r, s), None);
        assert_eq!(kept(), 0, "one use keeps nothing");
        assert_eq!(replace(cx, r, s), Some((want.clone(), false)));
        assert_eq!(kept(), 1);
        assert_eq!(replace(cx, r, s), Some((want.clone(), true)));
        // Another object of the same pattern and flags has the same program.
        let r2 = re(cx, "([a-z])(\\d+)?", "g");
        assert_eq!(replace(cx, r2, s), Some((want.clone(), true)));
        let mut b = MatchBatch::new();
        // Other flags, and another text.
        for (p, f) in [("([a-z])(\\d+)?", "gi"), ("([a-z])(\\d)?", "g")] {
            let o = re(cx, p, f);
            all(cx, o, s);
            assert!(cx.regexp_kept_matches(o, s, &mut b).is_none(), "{p} {f}");
        }
        let s2 = atom(cx, "a1 b c2");
        assert!(cx.regexp_kept_matches(r, s2, &mut b).is_none());
        // The same text in a string that is no atom.
        let plain = cx.new_string(&text).unwrap();
        for _ in 0..3 {
            assert_eq!(replace(cx, r, plain), None);
        }
        // The fast paths off.
        cx.set_human_fast_paths(false);
        assert_eq!(replace(cx, r, s), None);
        cx.set_human_fast_paths(true);
        assert_eq!(replace(cx, r, s), Some((want.clone(), true)));
        // compile() gives the object another program, and the first one its entry back.
        let (p, f) = (atom(cx, "(b)"), atom(cx, "g"));
        cx.regexp_initialize(r, p, f).unwrap();
        assert!(cx.regexp_kept_matches(r, s, &mut b).is_none());
        all(cx, r, s);
        assert!(cx.regexp_kept_matches(r, s, &mut b).is_none());
        assert_eq!(replace(cx, r, s), None);
        let b_only = vec![Some("b".to_string()); 16];
        assert_eq!(replace(cx, r, s), Some((b_only.clone(), false)));
        assert_eq!(replace(cx, r, s), Some((b_only, true)));
        assert_eq!(kept(), 2);
        // No match, a pattern with names, and fewer than 16 strings: nothing is kept.
        for p in ["z", "(?<n>b)", "b"] {
            let o = re(cx, p, "g");
            for _ in 0..3 {
                assert_eq!(replace(cx, o, s), None, "{p}");
            }
        }
    });
}

fn pieces<'s>(cx: &mut Cx<'s>, a: Local<'s, JsArray>) -> Vec<String> {
    let n = cx.array_length(a).unwrap();
    (0..n)
        .map(|i| {
            let v = cx.get_index(a, i).unwrap();
            cx.to_rust_string(v).unwrap()
        })
        .collect()
}

#[test]
fn a_split_gives_a_new_array_each_time() {
    with_cx(false, |cx, rt| {
        let (s, sep) = (atom(cx, &"ab,c,,def,".repeat(5)), atom(cx, ","));
        let spans: Vec<(u32, u32)> = (0..5)
            .flat_map(|k| [(0, 2), (3, 4), (5, 5), (6, 9)].map(|(a, b)| (10 * k + a, 10 * k + b)))
            .collect();
        let want = ["ab", "c", "", "def"].repeat(5);
        // What the steps make, in one step and in two.
        let a = cx.new_substrings(s, &spans).unwrap();
        let old = cx.new_array();
        cx.push_substrings(old, s, &spans).unwrap();
        assert_eq!(pieces(cx, a), want);
        assert_eq!(pieces(cx, old), want);
        assert_eq!(shape::shape_of(a.bits()), shape::shape_of(old.bits()));
        assert!(cx.split_kept(s, sep).is_none());
        cx.split_keep(s, sep, a);
        assert!(cx.split_kept(s, sep).is_none(), "one use keeps nothing");
        cx.split_keep(s, sep, a);
        assert_eq!(rt.regexp_programs.kept(), (1, 20, 0));
        // The Array that was offered is the script's: the entry has its own.
        cx.set_index(a, 0, sep, true).unwrap();
        let b = cx.split_kept(s, sep).unwrap();
        assert_eq!(pieces(cx, b), want);
        assert_eq!(shape::shape_of(b.bits()), shape::shape_of(old.bits()));
        cx.set_index(b, 1, sep, true).unwrap();
        let c = cx.split_kept(s, sep).unwrap();
        assert_eq!(pieces(cx, c), want);
        assert_ne!(b.bits(), c.bits());
        // Not the other way round, not for a value that is no string, not with the paths off.
        assert!(cx.split_kept(sep, s).is_none());
        assert!(cx.split_kept(s, Local::undefined()).is_none());
        assert!(cx.split_kept(Local::int32(3), sep).is_none());
        cx.set_human_fast_paths(false);
        assert!(cx.split_kept(s, sep).is_none());
        assert!(cx.single_units(s, 2).is_none());
        let slow = cx.new_substrings(s, &spans).unwrap();
        assert_eq!(pieces(cx, slow), want);
        cx.set_human_fast_paths(true);
        // One string per code unit: only for Latin-1, and only inside the string.
        let units = cx.single_units(s, 4).unwrap();
        assert_eq!(pieces(cx, units), ["a", "b", ",", "c"]);
        assert!(cx.single_units(s, 51).is_none());
        // Fewer than 16 pieces, or a text of fewer than 16 code units: never kept.
        for (few, n) in [("ab,c and some more", 15), ("ab,c", 16)] {
            let few = atom(cx, few);
            for _ in 0..3 {
                let a = cx.new_substrings(few, &vec![(0, 2); n]).unwrap();
                cx.split_keep(few, sep, a);
            }
            assert!(cx.split_kept(few, sep).is_none());
        }
        let two = cx.new_string("a\u{3b1}").unwrap();
        assert!(cx.single_units(two, 2).is_none());
        let none = cx.single_units(s, 0).unwrap();
        assert_eq!(cx.array_length(none), Some(0));
    });
}

/// Overwrites 256 KiB of stack below the caller.
#[inline(never)]
fn scrub_stack() {
    let mut words = [0usize; 1 << 15];
    core::hint::black_box(&mut words);
}

/// Runs `f` with 64 KiB of zeros between its frames and the caller's.
#[inline(never)]
fn below_a_pad<R>(f: impl FnOnce() -> R) -> R {
    let mut pad = [0u8; 64 << 10];
    core::hint::black_box(&mut pad);
    let r = f();
    core::hint::black_box(&mut pad);
    r
}

#[test]
fn an_entry_goes_at_a_major_collection() {
    // The collections (true = minor), and the entries after each.
    let runs: [&[(bool, usize)]; 3] = [
        &[(true, 1), (true, 1), (false, 0)],
        &[(false, 1), (false, 0)],
        &[(false, 1), (true, 1), (false, 0)],
    ];
    for run in runs {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        // The subject and the separator stay: only the entry's own rule frees it.
        let (s, sep) = (
            crate::atoms::intern_str(&iso.rt, "one-two-three-and-more"),
            crate::atoms::intern_str(&iso.rt, "-"),
        );
        below_a_pad(|| {
            iso.with_cx(|cx| {
                let (s, sep): (Local<'_>, Local<'_>) = (Local::from_bits(s), Local::from_bits(sep));
                let (s, sep) = (s.as_string().unwrap(), sep.as_string().unwrap());
                for _ in 0..2 {
                    let a = cx.new_substrings(s, &[(0, 3), (4, 7), (8, 13)].repeat(6))?;
                    cx.split_keep(s, sep, a);
                }
                Ok(())
            })
            .unwrap();
        });
        assert_eq!(iso.rt.regexp_programs.kept(), (1, 18, 0));
        for (i, &(minor, want)) in run.iter().enumerate() {
            scrub_stack();
            if minor {
                iso.rt.heap.collect_minor();
            } else {
                iso.collect_garbage();
            }
            assert_eq!(iso.rt.regexp_programs.kept().0, want, "{run:?} at {i}");
            iso.verify_heap().unwrap();
        }
        core::hint::black_box((s, sep));
    }
}

#[test]
fn the_cache_is_bounded() {
    with_cx(false, |cx, rt| {
        let kept = || rt.regexp_programs.kept();
        let sep = atom(cx, ",");
        for i in 0..300 {
            let s = atom(cx, &format!("a longer text, {i}"));
            for _ in 0..2 {
                let a = cx.new_substrings(s, &[(0, 1); 16]).unwrap();
                cx.split_keep(s, sep, a);
            }
            let (n, strings, _) = kept();
            assert!(
                n <= 64 && strings == 16 * n,
                "{n} entries, {strings} strings"
            );
        }
        // Results of 50,000 strings: at most 2 at once (2^17 strings in all).
        let spans = vec![(0, 1); 50_000];
        for i in 0..5 {
            let s = atom(cx, &format!("one of the big results, {i}"));
            for _ in 0..2 {
                let a = cx.new_substrings(s, &spans).unwrap();
                cx.split_keep(s, sep, a);
            }
            assert!(cx.split_kept(s, sep).is_some());
            assert!(kept().1 <= 1 << 17, "{:?}", kept());
        }
        // More than 2^16 strings: never.
        let (s, before) = (atom(cx, "a result, too big"), kept().0);
        let spans = vec![(0, 1); (1 << 16) + 1];
        for _ in 0..3 {
            let a = cx.new_substrings(s, &spans).unwrap();
            cx.split_keep(s, sep, a);
        }
        assert!(cx.split_kept(s, sep).is_none());
        assert_eq!(kept().0, before);
    });
}

#[test]
fn the_kept_results_hold_under_gc_stress() {
    with_cx(true, |cx, _| {
        let r = re(cx, "(\\w)(x)?", "g");
        let s = atom(cx, &"a bx c a_longer_word_than_twelve ".repeat(4));
        let first = {
            let m = all(cx, r, s);
            m.len()
        };
        for _ in 0..6 {
            if let Some((texts, _)) = replace(cx, r, s) {
                assert_eq!(texts.len(), 3 * first);
                assert_eq!(texts[..6].concat_texts(), "a/a/-/bx/b/x");
            }
            let sep = atom(cx, " ");
            let a = match cx.split_kept(s, sep) {
                Some(a) => a,
                None => {
                    let spans: Vec<(u32, u32)> = (0..4)
                        .flat_map(|k| {
                            [(0, 1), (2, 4), (5, 6), (7, 32)].map(|(a, b)| (33 * k + a, 33 * k + b))
                        })
                        .collect();
                    let a = cx.new_substrings(s, &spans).unwrap();
                    cx.split_keep(s, sep, a);
                    a
                }
            };
            let want = ["a", "bx", "c", "a_longer_word_than_twelve"].repeat(4);
            assert_eq!(pieces(cx, a), want);
            let units = cx.single_units(s, 3).unwrap();
            assert_eq!(pieces(cx, units), ["a", " ", "b"]);
        }
    });
}

/// The texts with "/" between them, "-" for undefined.
trait Texts {
    fn concat_texts(&self) -> String;
}

impl Texts for [Option<String>] {
    fn concat_texts(&self) -> String {
        let t: Vec<&str> = self.iter().map(|t| t.as_deref().unwrap_or("-")).collect();
        t.join("/")
    }
}
