//! Tests of the results that the VM keeps for the next pattern operation (`regexp/results.rs`,
//! the end of `abi/regexp.rs`). ep9_vm tests have no RegExp builtins, so what a script can see is
//! tested in `ep9_builtins/tests/regexp_kept.rs` with node's lines; these tests drive the caches
//! from Rust, with plain objects as %RegExp% and %RegExp.prototype% where one is asked for.
//!
//! | Test | Shows |
//! |---|---|
//! | `the_second_miss_makes_an_entry` | when the matches of a replace are kept, what the entry gives, and each key that does not take it: other flags, a string that is no atom, another program after `compile`, the fast paths off |
//! | `a_split_gives_a_new_array_each_time` | the pieces of a kept split, in an Array of the shape that `new_array` and `push_substrings` make |
//! | `the_strings_become_atoms_at_the_first_hit` | not before it, and only the short ones |
//! | `an_entry_goes_at_a_major_collection` | a new entry lives through its first collection, minor or major, and goes at the next major one |
//! | `an_entry_goes_with_its_subject_or_separator` | at the first collection, if one of the two is dead: its cell can be another string next |
//! | `the_cache_is_bounded` | many keys, big results and too big ones |
//! | `the_kept_results_hold_under_gc_stress` | a collection before every allocation |
//! | `new_regexp_answers_from_the_second_time_on` | `regexp_made_before` after `regexp_note_made`: not for a program that was compiled just now, one place per text and flags, a changed text, another realm, no object left |
//! | `a_rope_is_compared_with_no_copy` | ropes of `s += part`, `s = part + s` and both, up to the bound of the recursion |
//! | `a_literal_takes_the_slots_of_the_last_one` | `literal_again`: from the second evaluation on, not with the slots of another realm |

use super::{config, isolate};
use crate::abi::ObjectClass;
use crate::builtins;
use crate::regexp::{results, slot};
use crate::runtime::Runtime;
use crate::{
    BatchEnd, Cx, Dispatch, IntrinsicId, Isolate, JsArray, JsObject, JsString, Local, MatchBatch,
    shape, string,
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
        // One string per code unit, only inside the string.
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
        let units = cx.single_units(two, 2).unwrap();
        assert_eq!(pieces(cx, units), ["a", "\u{3b1}"]);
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
fn the_strings_become_atoms_at_the_first_hit() {
    with_cx(false, |cx, _| {
        let s = atom(cx, &"ab a_longer_word_than_twelve ".repeat(8));
        let r = re(cx, "\\w+", "g");
        /// Which of the first two strings are atoms.
        fn atoms<'s>(cx: &Cx<'s>, list: Local<'s, JsArray>) -> [bool; 2] {
            [0, 1].map(|i| string::is_atom(cx.regexp_kept_text(list, 0, i, 0).bits()))
        }
        let m = all(cx, r, s);
        assert!(cx.regexp_keep_matches(r, s, &m).is_none());
        let list = cx.regexp_keep_matches(r, s, &m).unwrap();
        assert_eq!(atoms(cx, list), [false, false], "made");
        let mut b = MatchBatch::new();
        for _ in 0..2 {
            let hit = cx.regexp_kept_matches(r, s, &mut b).unwrap();
            assert_eq!(hit.bits(), list.bits());
            assert_eq!(atoms(cx, hit), [true, false], "hit");
        }
        // The pieces of a split, in the Array of the script.
        let sep = atom(cx, " ");
        let spans: Vec<(u32, u32)> = (0..8)
            .flat_map(|k| [(29 * k, 29 * k + 2), (29 * k + 3, 29 * k + 28)])
            .collect();
        for _ in 0..2 {
            let a = cx.new_substrings(s, &spans).unwrap();
            cx.split_keep(s, sep, a);
        }
        let a = cx.split_kept(s, sep).unwrap();
        let got = [0, 1].map(|i| string::is_atom(cx.get_index(a, i).unwrap().bits()));
        assert_eq!(got, [true, false]);
    });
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
fn an_entry_goes_with_its_subject_or_separator() {
    /// The entries after the first collection, with a root for the texts that `hold` names.
    fn left(hold: [bool; 2]) -> usize {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        // (inverted: the scan of the stack finds no cell in it)
        let made = below_a_pad(|| {
            let s = crate::atoms::intern_str(&iso.rt, "one-two-three-and-more");
            // (a cell between the two: the scan also takes a word that points one past a cell)
            crate::atoms::intern_str(&iso.rt, "between them");
            let sep = crate::atoms::intern_str(&iso.rt, "-two-");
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
            [!s, !sep]
        });
        assert_eq!(iso.rt.regexp_programs.kept().0, 1);
        let held = [0, 1].map(|i| if hold[i] { !made[i] } else { 0 });
        scrub_stack();
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        core::hint::black_box(&held);
        iso.rt.regexp_programs.kept().0
    }
    for (hold, want) in [([true, true], 1), ([false, true], 0), ([true, false], 0)] {
        // A stack of its own: the cells of two isolates can have the same addresses.
        let left = std::thread::spawn(move || left(hold)).join().unwrap();
        assert_eq!(left, want, "{hold:?}");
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

// ---- `new RegExp` and literals --------------------------------------------------------------------

/// A realm for these tests: plain objects as %RegExp% and %RegExp.prototype%.
#[derive(Clone, Copy)]
struct Realm<'s> {
    ctor: Local<'s>,
    proto: Local<'s>,
}

impl<'s> Realm<'s> {
    fn new(cx: &mut Cx<'s>) -> Realm<'s> {
        let (ctor, proto) = (cx.new_object().value(), cx.new_object().value());
        Realm { ctor, proto }
    }

    /// Makes it the current one.
    fn enter(self, rt: &Runtime) {
        builtins::load_intrinsic(rt, IntrinsicId::RegExp, self.ctor.bits());
        builtins::load_intrinsic(rt, IntrinsicId::RegExpPrototype, self.proto.bits());
    }

    /// The steps of `new RegExp(p, f)`: the object, and whether it has the slots of one before.
    fn make(self, cx: &mut Cx<'s>, p: Local<'s>, f: Local<'s>) -> (Local<'s, JsObject>, bool) {
        if let Some(o) = cx.regexp_made_before(self.ctor, p, f) {
            return (o, true);
        }
        let flags = match f.as_string() {
            Some(f) => f,
            None => cx.new_string("").unwrap(),
        };
        let text = p.as_string().unwrap();
        let o = cx.regexp_create(self.proto, text, flags).unwrap();
        cx.regexp_note_made(p, f, o);
        (o, false)
    }
}

/// The pattern text and the flags of `r`.
fn slots_of<'s>(cx: &mut Cx<'s>, r: Local<'s, JsObject>) -> (String, String) {
    let [p, f] = [slot::SOURCE, slot::FLAGS].map(|i| {
        let v = cx.slot(r, ObjectClass::RegExp, i).unwrap();
        cx.to_rust_string(v).unwrap()
    });
    (p, f)
}

/// Holds the objects of a test, and with them their slots cells.
struct Keep<'s>(Local<'s, JsArray>);

impl<'s> Keep<'s> {
    fn new(cx: &mut Cx<'s>) -> Keep<'s> {
        Keep(cx.new_array())
    }

    fn push(&self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) {
        let n = cx.array_length(self.0).unwrap();
        cx.set_index(self.0, n, o, true).unwrap();
    }
}

#[test]
fn new_regexp_answers_from_the_second_time_on() {
    with_cx(false, |cx, rt| {
        let made = || rt.regexp_programs.kept().2;
        let realm = Realm::new(cx);
        realm.enter(rt);
        let none: Local<'_> = Local::undefined();
        let keep = Keep::new(cx);
        let p = atom(cx, "a(b)c").value();
        for (hit, places) in [(false, 0), (false, 1), (true, 1), (true, 1)] {
            let (o, h) = realm.make(cx, p, none);
            assert_eq!(slots_of(cx, o), ("a(b)c".into(), "".into()));
            keep.push(cx, o);
            // The first time the program is compiled just now: not noted.
            assert_eq!((h, made()), (hit, places));
        }
        // One text with 5 flag sets in turn: 2-way set-associative (`place >> 1`), so up to two
        // flag sets sharing a 2-way set both survive across rounds.
        let sets = ["", "g", "i", "m", "gi"].map(|flags| match flags {
            "" => (flags, none),
            _ => (flags, atom(cx, flags).value()),
        });
        let buckets = sets.map(|(_, f)| results::made_place(p.bits(), f.bits()) >> 1);
        let fits = |i: usize| buckets.iter().filter(|&&b| b == buckets[i]).count() <= 2;
        let own = (0..sets.len()).filter(|&i| fits(i)).count();
        for round in 0..4 {
            let mut hits = 0;
            for (flags, f) in sets {
                let (o, h) = realm.make(cx, p, f);
                assert_eq!(slots_of(cx, o), ("a(b)c".into(), flags.into()));
                keep.push(cx, o);
                hits += usize::from(h);
            }
            assert!(
                round < 2 || (hits >= own && (own < sets.len() || hits == sets.len())),
                "round {round}: {hits} hits (own {own})"
            );
        }
        // (the last one with no flags can have lost its place)
        while cx.regexp_made_before(realm.ctor, p, none).is_none() {
            realm.make(cx, p, none);
        }
        // Not for flags that are no atom, no other constructor, no text, not with the paths off.
        let gi = cx.new_string("gi").unwrap().value();
        assert!(cx.regexp_made_before(realm.ctor, p, gi).is_none());
        assert!(cx.regexp_made_before(realm.proto, p, none).is_none());
        assert!(cx.regexp_made_before(realm.ctor, none, none).is_none());
        cx.set_human_fast_paths(false);
        assert!(cx.regexp_made_before(realm.ctor, p, none).is_none());
        cx.set_human_fast_paths(true);
        // Another realm: the slots name the constructor of the first one.
        let other = Realm::new(cx);
        other.enter(rt);
        assert!(cx.regexp_made_before(other.ctor, p, none).is_none());
        assert!(cx.regexp_made_before(realm.ctor, p, none).is_none());
        realm.enter(rt);
        assert!(cx.regexp_made_before(realm.ctor, p, none).is_some());
        core::hint::black_box(&keep.0);
    });
    // With no object left the slots cell dies, and the place is empty after the collection.
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    below_a_pad(|| {
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let realm = Realm::new(&mut cx);
        realm.enter(&iso.rt);
        for _ in 0..3 {
            let p = atom(&mut cx, "x(y)z").value();
            realm.make(&mut cx, p, Local::undefined());
        }
    });
    assert_eq!(iso.rt.regexp_programs.kept().2, 1);
    scrub_stack();
    iso.collect_garbage();
    assert_eq!(iso.rt.regexp_programs.kept().2, 0);
}

#[test]
fn a_rope_is_compared_with_no_copy() {
    with_cx(false, |cx, rt| {
        let realm = Realm::new(cx);
        realm.enter(rt);
        let keep = Keep::new(cx);
        /// A rope of `first` and `n` parts; `on_right(k)` says on which side part k goes.
        fn rope<'s>(
            cx: &mut Cx<'s>,
            n: usize,
            first: &str,
            on_right: fn(usize) -> bool,
        ) -> Local<'s, JsString> {
            let mut s = cx.new_string(first).unwrap();
            for k in 0..n {
                let part = cx.new_string(&format!("(part{k:03}|b)")).unwrap();
                let (a, b) = if on_right(k) { (s, part) } else { (part, s) };
                s = cx.string_concat(a, b).unwrap();
            }
            s
        }
        // (the parts, where they go, whether the compare goes all the way)
        type Case = (usize, fn(usize) -> bool, bool);
        let cases: [Case; 7] = [
            (3, |_| true, true),
            // `s += part`: any depth.
            (300, |_| true, true),
            // `s = part + s`: at most 16 levels.
            (16, |_| false, true),
            (17, |_| false, false),
            (60, |_| false, false),
            (30, |k| k % 2 == 0, true),
            (60, |k| k % 2 == 0, false),
        ];
        for (n, side, whole) in cases {
            let mut last = false;
            for _ in 0..3 {
                let p = rope(cx, n, "(first|b)", side);
                let text = cx.to_rust_string(p).unwrap();
                let p = rope(cx, n, "(first|b)", side).value();
                let (o, hit) = realm.make(cx, p, Local::undefined());
                assert_eq!(slots_of(cx, o).0, text);
                keep.push(cx, o);
                last = hit;
            }
            assert_eq!(last, whole, "{n} parts");
        }
        // The same length, middle and end, so the same place, but another text.
        for first in ["(other|b)", "(first|c)", "(third|b)", "(first|b)"] {
            let p = rope(cx, 300, first, |_| true).value();
            let (o, _) = realm.make(cx, p, Local::undefined());
            assert!(slots_of(cx, o).0.starts_with(first), "{first}");
            keep.push(cx, o);
        }
        core::hint::black_box(&keep.0);
    });
}

#[test]
fn a_literal_takes_the_slots_of_the_last_one() {
    with_cx(false, |cx, rt| {
        let (a, b) = (Realm::new(cx), Realm::new(cx));
        let g = atom(cx, "g");
        let bits = 2u16; // g
        let (p, q) = (atom(cx, "p(.)"), atom(cx, "q(.)"));
        // (Any word that names the realm.)
        let mut realm = a.proto.bits();
        let again =
            |realm: u64, p: Local<'_, JsString>| results::literal_again(rt, realm, p.bits(), bits);
        let slots =
            |o: u64| crate::object::rd(crate::object::cell(o), crate::object::slot_obj::SLOTS);
        a.enter(rt);
        let first = cx.regexp_create(a.proto, p, g).unwrap();
        assert!(again(realm, p).is_none(), "the realm is not known yet");
        results::note_literal(rt, realm);
        let o = again(realm, p).expect("the second evaluation");
        assert_ne!(o, first.bits());
        assert_eq!(slots(o), slots(first.bits()));
        assert_eq!(shape::shape_of(o), shape::shape_of(first.bits()));
        // Other flags, another text, the fast paths off.
        assert!(results::literal_again(rt, realm, p.bits(), 0).is_none());
        assert!(again(realm, q).is_none());
        cx.set_human_fast_paths(false);
        assert!(again(realm, p).is_none());
        cx.set_human_fast_paths(true);
        // In another realm the last object and the pair of the realm are the new ones, but the
        // slots of `p` still name the first %RegExp%.
        b.enter(rt);
        realm = b.proto.bits();
        assert!(again(realm, p).is_none());
        results::note_literal(rt, realm);
        assert!(
            again(realm, p).is_none(),
            "the last object is of the first realm"
        );
        let other = cx.regexp_create(b.proto, q, g).unwrap();
        results::note_literal(rt, realm);
        assert_eq!(slots(again(realm, q).unwrap()), slots(other.bits()));
        assert!(again(realm, p).is_none(), "the slots of the first realm");
        let own = cx.regexp_create(b.proto, p, g).unwrap();
        assert_ne!(slots(own.bits()), slots(first.bits()));
        assert_eq!(slots(again(realm, p).unwrap()), slots(own.bits()));
        core::hint::black_box((&first, &other, &own));
    });
}

#[test]
fn made_cache_retains_thirty_two_similar_patterns() {
    with_cx(false, |cx, rt| {
        let realm = Realm::new(cx);
        realm.enter(rt);
        let flags = atom(cx, "i");
        let pats: [Local<'_, JsString>; 32] =
            core::array::from_fn(|k| cx.new_string(&format!("^user_{k}_(\\d+)$")).unwrap());
        let keep = Keep::new(cx);
        for _round in 0..2 {
            for &p in &pats {
                let (o, _) = realm.make(cx, p.value(), flags.value());
                keep.push(cx, o);
            }
        }
        let mut hits = 0usize;
        for &p in &pats {
            let (o, hit) = realm.make(cx, p.value(), flags.value());
            if hit {
                hits += 1;
            }
            keep.push(cx, o);
        }
        assert!(
            hits >= 28,
            "expected >=28/32 hits for 32 similar patterns, got {hits}"
        );
        core::hint::black_box(&keep.0);
    });
}

#[test]
fn made_cache_hits_for_freshly_rebuilt_left_deep_rope() {
    with_cx(false, |cx, rt| {
        let realm = Realm::new(cx);
        realm.enter(rt);
        let none: Local<'_> = Local::undefined();
        let base = cx.new_string("abcdefghijklmnop").unwrap().value();
        let x = cx.new_string("x").unwrap().value();
        let make_rope = || {
            let mut s = base;
            for _ in 0..20 {
                let b = crate::string::concat(rt, s.bits(), x.bits()).expect("short concat");
                s = Local::from_bits(b);
            }
            s
        };
        let keep = Keep::new(cx);
        let r0 = make_rope();
        let flat = cx
            .new_string(&format!("abcdefghijklmnop{}", "x".repeat(20)))
            .unwrap()
            .value();
        assert_eq!(
            results::made_place(r0.bits(), none.bits()),
            results::made_place(flat.bits(), none.bits()),
            "left-deep rope and flattened string must map to the exact same slot"
        );
        // Also verify a long (>64 code units) left-deep rope maps to the same slot as its flat
        // form via the single-pass rope sampler.
        let mut long_rope = base;
        for _ in 0..80 {
            let b = crate::string::concat(rt, long_rope.bits(), x.bits()).expect("long concat");
            long_rope = Local::from_bits(b);
        }
        let long_flat = cx
            .new_string(&format!("abcdefghijklmnop{}", "x".repeat(80)))
            .unwrap()
            .value();
        assert_eq!(
            results::made_place(long_rope.bits(), none.bits()),
            results::made_place(long_flat.bits(), none.bits()),
            "long left-deep rope and flattened string must map to the exact same slot"
        );
        // Round 0 compiles, round 1 notes the flattened form, rounds 2..4 hit on fresh ropes.
        for (round, want_hit) in [(0, false), (1, false), (2, true), (3, true)] {
            let rope = make_rope();
            let (o, hit) = realm.make(cx, rope, none);
            assert_eq!(hit, want_hit, "round {round}");
            assert_eq!(
                slots_of(cx, o),
                (format!("abcdefghijklmnop{}", "x".repeat(20)), "".into())
            );
            keep.push(cx, o);
        }
        core::hint::black_box(&keep.0);
    });
}

#[test]
fn has_indices_exec_direct_warms_and_matches_spec() {
    use crate::abi::{RegExpIds, RegExpUse};
    use crate::{BuiltinId, IntrinsicId, builtins};

    static NO_IDS: RegExpIds = {
        let none = BuiltinId::new(63, 511);
        RegExpIds {
            exec: none,
            flags: [none; 9],
            species: none,
            match_: none,
            match_all: none,
            replace: none,
            search: none,
            split: none,
        }
    };

    for stress in [false, true] {
        with_cx(stress, |cx, rt| {
            let (ctor, proto) = (cx.new_object().value(), cx.new_object().value());
            builtins::load_intrinsic(rt, IntrinsicId::RegExp, ctor.bits());
            builtins::load_intrinsic(rt, IntrinsicId::RegExpPrototype, proto.bits());

            let pat = cx.new_string(r"(\w+)=(\d+)").unwrap();
            let d_flag = cx.new_string("d").unwrap();
            let re = cx.regexp_create(proto, pat, d_flag).unwrap();
            let s = cx.new_string("foo=123").unwrap();

            // `regexp_last_array` must preserve its H20 contract: return `None` for `/d`.
            assert!(cx.regexp_fast(re, &NO_IDS, RegExpUse::Exec).is_some());
            assert!(cx.regexp_exec_last(re, s, 0).unwrap().is_some());
            assert!(cx.regexp_last_array(s).unwrap().is_none());

            // Warm `/d` shapes via `regexp_exec_direct`: call 1 runs `ready::learn`, call 2 warms
            // the `/d` shapes and declines, and call 3 succeeds directly in one step with exact
            // `indices` pairs and `groups: undefined`.
            for _ in 0..2 {
                let _ = cx.regexp_exec_direct(re, s, &NO_IDS, RegExpUse::Exec);
            }
            let a = cx
                .regexp_exec_direct(re, s, &NO_IDS, RegExpUse::Exec)
                .expect("warm /d direct exec")
                .as_object()
                .expect("match array");
            for (i, want) in ["foo=123", "foo", "123"].into_iter().enumerate() {
                let v = cx.get_index(a, i as u64).unwrap();
                assert_eq!(cx.to_rust_string(v).unwrap(), want);
            }
            let indices = cx
                .get(a, "indices")
                .unwrap()
                .as_object()
                .expect("indices array");
            assert!(cx.get(indices, "groups").unwrap().is_undefined());
            for (i, (want_start, want_end)) in [(0, 7), (0, 3), (4, 7)].into_iter().enumerate() {
                let pair = cx
                    .get_index(indices, i as u64)
                    .unwrap()
                    .as_object()
                    .expect("pair array");
                assert_eq!(cx.get_index(pair, 0).unwrap().as_int32(), Some(want_start));
                assert_eq!(cx.get_index(pair, 1).unwrap().as_int32(), Some(want_end));
            }

            // With human fast paths off, `regexp_exec_direct` declines `/d`. Serialize under
            // `RUN_HOST` with a panic-safe guard so `ANY_OFF` is always restored before unlock.
            struct RestoreFast<'a>(&'a Runtime);
            impl Drop for RestoreFast<'_> {
                fn drop(&mut self) {
                    crate::call::set_human_fast_paths(self.0, true);
                }
            }
            let off_declined = {
                let _one = super::calls::RUN_HOST
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                cx.set_human_fast_paths(false);
                let _restore = RestoreFast(rt);
                cx.regexp_exec_direct(re, s, &NO_IDS, RegExpUse::Exec)
                    .is_none()
            };
            assert!(off_declined);

            // Named `/d` patterns decline `regexp_exec_direct` so `indices.groups` runs spec steps.
            let named_pat = cx.new_string(r"(?<k>\w+)=(?<v>\d+)").unwrap();
            let named_re = cx.regexp_create(proto, named_pat, d_flag).unwrap();
            assert!(
                cx.regexp_exec_direct(named_re, s, &NO_IDS, RegExpUse::Exec)
                    .is_none()
            );
            assert!(
                cx.regexp_exec_direct(named_re, s, &NO_IDS, RegExpUse::Exec)
                    .is_none()
            );
        });
    }
}
