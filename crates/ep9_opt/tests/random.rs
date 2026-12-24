//! Functions made by a seed, against the small T0 (`common/check.rs`). Each program runs with its
//! training arguments and with others, and leaves by some of its guards, instructions and exited slots.
//!
//! ```text
//!  no variable         the same seeds on each machine: 200, or 20 in debug (at most 30 seconds)
//!  EP9_OPT_TIME=<s>    as many seeds as there is time for
//!  EP9_OPT_SEED=<n>    the first seed (1)
//!
//!  a long run:  EP9_OPT_SEED=100000 EP9_OPT_TIME=60 cargo test --release .. --test random
//! ```

mod common;

use std::time::{Duration, Instant};

use common::Seed;
use common::check::{Trained, trained, trained_live};
use common::programs::{
    FUNCTION, MORE, MORE_METHODS, MORE_OBJECTS, TRAIN, leaves, methods, objects, source,
    train_methods, train_objects,
};
use ep9_opt::ir::Op;

/// A number of the environment.
fn number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(text.parse().expect("a number"))
}

/// Runs `one` for each seed that there is time for: it gives the numbers of typed nodes and of steps.
fn all(what: &str, mut one: impl FnMut(u64) -> [u32; 2]) -> u64 {
    let start = Instant::now();
    let seconds = number("EP9_OPT_TIME");
    let time = Duration::from_secs(seconds.unwrap_or(30));
    let count = match seconds {
        Some(_) => u64::MAX,
        None if cfg!(debug_assertions) => 20,
        None => 200,
    };
    let first = number("EP9_OPT_SEED").unwrap_or(1);
    let (mut done, mut typed, mut generic) = (0u64, 0u64, 0u64);
    for seed in first.. {
        if start.elapsed() > time || done == count {
            break;
        }
        let _named = Seed(seed);
        let [t, s] = one(seed);
        typed += u64::from(t);
        generic += u64::from(s);
        done += 1;
    }
    eprintln!("{done} {what} from seed {first}, {typed} typed nodes, {generic} steps");
    // The programs are no test of the typed forms if most of them are steps.
    assert!(typed > 4 * generic, "{done} {what}");
    done
}

/// The typed nodes and the steps of the graph.
fn nodes(t: &Trained<'_>) -> [u32; 2] {
    let (g, _) = t.graph();
    let mut out = [0; 2];
    for n in g.order() {
        match g.node(n).op {
            Op::Step { .. } | Op::StepBranch { .. } | Op::LeaveT0 => out[1] += 1,
            Op::CallAny => {}
            _ => out[0] += 1,
        }
    }
    out
}

#[test]
fn random_programs() {
    all("programs", |seed| {
        trained(&source(seed), FUNCTION, TRAIN, |t| {
            t.sample(TRAIN, 11);
            t.sample(MORE, 13);
            nodes(t)
        })
    });
}

/// Programs that call `Math`, small functions, getters and setters.
#[test]
fn random_leaves() {
    let (mut calls, mut taken) = (0, 0);
    all("programs with calls", |seed| {
        let train = train_objects(seed);
        trained_live(&leaves(seed), FUNCTION, train, |t| {
            t.sample(train, 11);
            t.sample(MORE_OBJECTS, 13);
            let (g, _) = t.graph();
            taken += g.asked.calls;
            calls += g.order().filter(|&n| g.node(n).op == Op::CallAny).count();
            nodes(t)
        })
    });
    eprintln!("{taken} calls are in the graph, {calls} are left");
    assert!(taken as usize > calls / 4);
}

/// Programs that call methods, which read `this`, write it and call each other.
#[test]
fn random_methods() {
    let (mut calls, mut taken) = (0, 0);
    let programs = all("programs with methods", |seed| {
        let train = train_methods(seed);
        trained_live(&methods(seed), FUNCTION, train, |t| {
            t.sample(train, 11);
            t.sample(MORE_METHODS, 13);
            let (g, _) = t.graph();
            taken += g.asked.calls;
            calls += g.order().filter(|&n| g.node(n).op == Op::CallAny).count();
            nodes(t)
        })
    });
    eprintln!("{taken} calls are in the graph, {calls} are left");
    // No share of the calls: most of them are at sites that never ran, or call the functions of the host.
    assert!(u64::from(taken) * 3 > programs);
}

/// Programs with named properties and globals, by the live ids.
#[test]
fn random_objects() {
    all("programs with objects", |seed| {
        let train = train_objects(seed);
        trained_live(&objects(seed), FUNCTION, train, |t| {
            t.sample(train, 11);
            t.sample(MORE_OBJECTS, 13);
            nodes(t)
        })
    });
}
