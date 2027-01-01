//! The mutator of wrong facts: its records keep the format, and one seed gives one change.

mod common;

use ep9_aot::chaos::{Amount, mutate};
use ep9_facts::{FactSnapshot, Stale};

const PROGRAM: &str =
    "class P { constructor(x, y) { this.x = x; this.y = y; } len() { return this.x * this.y; } }
     const list = []; for (let i = 0; i < 9; i++) list.push(new P(i, i / 2));
     let t = 0; for (const p of list) t += p.len() + Math.sqrt(p.x);
     const o = { a: 1, b: 'x' }; print(t, o.a, [1, 2.5][0] < 2);";

#[test]
fn wrong_facts_keep_the_format() -> Result<(), Stale> {
    let l = common::module(PROGRAM);
    let facts = &l.facts.snapshots[0];
    let mut kinds = std::collections::BTreeSet::new();
    let mut dropped = 0;
    for seed in 0..2000 {
        let amount = if seed % 2 == 0 {
            Amount::One
        } else {
            Amount::Share(3)
        };
        let (wrong, done) = mutate(facts, seed, amount);
        assert!(amount != Amount::One || done.len() <= 1);
        kinds.extend(done.iter().map(|c| c.what));
        // An encoder and a decoder take it as it is.
        let bytes = wrong.encode();
        assert_eq!(
            FactSnapshot::decode(&bytes).as_ref(),
            Ok(&wrong),
            "seed {seed}"
        );
        // A reader drops what has no place in the unit, and only that.
        dropped += wrong.validate(&l.units[0])?.1.len();
    }
    assert!(dropped > 50, "{dropped}");
    for what in [
        "removed",
        "another field",
        "another capacity",
        "two fields swapped",
        "another shape",
        "another operator hint",
        "another call target",
        "at another place",
    ] {
        assert!(kinds.contains(what), "{what}: {kinds:?}");
    }
    Ok(())
}

#[test]
fn one_seed_gives_one_change() {
    let l = common::module(PROGRAM);
    let facts = &l.facts.snapshots[0];
    for seed in 0..50 {
        let once = mutate(facts, seed, Amount::Share(2));
        assert_eq!(once, mutate(facts, seed, Amount::Share(2)));
        assert_ne!(&once.0, facts);
    }
}
