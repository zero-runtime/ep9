//! The short paths of `join` ([`natives::join_one`], [`natives::join_texts`]): which elements they
//! take, and up to which length of the result.

use super::{config, isolate};
use crate::Dispatch;
use crate::atoms::Atom;
use crate::conv::num;
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED};
use crate::kinds::{CONS, cell_kind};
use crate::natives::{self, JOIN_PIECE};
use crate::object;
use crate::runtime::Runtime;
use crate::string;

fn text(rt: &Runtime, s: &str) -> u64 {
    string::new_string(rt, s)
}

/// An Array of `items`. (No test here fills the first GC budget, so a list on the Rust heap may
/// hold strings.)
fn array(rt: &Runtime, items: &[u64]) -> u64 {
    let a = object::new_array(rt, items.len());
    for (i, &v) in items.iter().enumerate() {
        assert!(object::array_set(rt, a, i as u32, v));
    }
    a
}

/// A rope of `units` code units, at least 13.
fn rope(rt: &Runtime, units: usize) -> u64 {
    let (a, b) = (text(rt, "r"), text(rt, &"q".repeat(units - 1)));
    let r = string::concat(rt, a, b).expect("a short text");
    assert_eq!(cell_kind(r), CONS.get());
    assert!(!string::is_flat(r));
    r
}

#[test]
fn a_join_of_one_element_is_the_string_of_that_element() {
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    let wide = string::new_string_utf16(rt, &[0x1234, 0x61]);
    for s in [text(rt, ""), text(rt, "abc"), rope(rt, 40), wide] {
        assert_eq!(natives::join_one(rt, array(rt, &[s])), Some((1, s)));
    }
    for v in [UNDEFINED, NULL] {
        let empty = rt.atom(Atom::Empty);
        assert_eq!(natives::join_one(rt, array(rt, &[v])), Some((1, empty)));
    }
    // A number: its digits, and the same cell the next time.
    for n in [0, 7, -7, 1_234_567, i32::MAX, i32::MIN] {
        let a = array(rt, &[num(f64::from(n))]);
        let (_, s) = natives::join_one(rt, a).expect("an int32");
        assert!(string::equals(s, text(rt, &n.to_string())), "{n}");
        assert_eq!(natives::join_one(rt, a), Some((1, s)), "{n}");
    }
    // The steps take the rest: other elements, a hole, an object that is no Array.
    let inner = array(rt, &[num(1.0)]);
    for v in [num(1.5), num(f64::NAN), TRUE, FALSE, inner] {
        assert_eq!(natives::join_one(rt, array(rt, &[v])), None);
    }
    let hole = array(rt, &[]);
    assert!(object::array_set_length(rt, hole, 1));
    assert_eq!(natives::join_one(rt, hole), None);
    crate::call::set_human_fast_paths(rt, false);
    let one = array(rt, &[text(rt, "abc")]);
    assert_eq!(natives::join_one(rt, one), None);
    crate::call::set_human_fast_paths(rt, true);
    assert!(natives::join_one(rt, one).is_some());
}

/// True if `join_texts` writes out `n` texts with `units` code units in all, the last one the
/// longest.
fn written(rt: &Runtime, n: usize, units: usize) -> bool {
    let each = units / (2 * n);
    let last = "b".repeat(units - each * (n - 1));
    let mut items = vec![text(rt, &"a".repeat(each)); n - 1];
    items.push(text(rt, &last));
    let (a, sep) = (array(rt, &items), rt.atom(Atom::Empty));
    let Some((done, s)) = natives::join_texts(rt, a, sep, n as u32) else {
        return false;
    };
    assert_eq!(done as usize, n);
    assert!(string::is_flat(s));
    assert!(string::equals(
        s,
        text(rt, &("a".repeat(each * (n - 1)) + &last))
    ));
    true
}

#[test]
fn a_join_of_long_texts_takes_the_steps() {
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    // (1,000 elements: a large object of the heap)
    for n in [2, 3, 10, 100, 1000] {
        assert!(written(rt, n, JOIN_PIECE * n), "{n}");
        assert!(!written(rt, n, JOIN_PIECE * n + 1), "{n}");
    }
}

#[test]
fn a_rope_element_is_written_from_its_leaves_and_stays_a_rope() {
    let iso = isolate(config(Dispatch::DEFAULT, false));
    let rt = &*iso.rt;
    let (r, sep) = (rope(rt, 30), text(rt, "; "));
    let deep = string::concat(rt, r, rope(rt, 20)).expect("a short text");
    let a = array(rt, &[text(rt, "x"), r, num(-5.0), deep, UNDEFINED]);
    let (done, s) = natives::join_texts(rt, a, sep, 5).expect("short texts");
    let (q30, q20) = ("q".repeat(29), "q".repeat(19));
    let want = format!("x; r{q30}; -5; r{q30}r{q20}; ");
    assert_eq!(done, 5);
    assert!(string::equals(s, text(rt, &want)));
    assert!(!string::is_flat(r) && !string::is_flat(deep));
}
