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

use common::check::trained;
use common::programs::{FUNCTION, MORE, TRAIN, source};
use ep9_opt::ir::Op;

/// A number of the environment.
fn number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(text.parse().expect("a number"))
}

#[test]
fn random_programs() {
    let start = Instant::now();
    let seconds = number("EP9_OPT_TIME");
    let time = Duration::from_secs(seconds.unwrap_or(30));
    let count = match seconds {
        Some(_) => u64::MAX,
        None if cfg!(debug_assertions) => 20,
        None => 200,
    };
    let first = number("EP9_OPT_SEED").unwrap_or(1);
    let (mut done, mut typed, mut generic, mut calls) = (0u64, 0, 0, 0);
    for seed in first.. {
        if start.elapsed() > time || done == count {
            break;
        }
        trained(&source(seed), FUNCTION, TRAIN, |t| {
            t.sample(TRAIN, 11);
            t.sample(MORE, 13);
            let (g, _) = t.graph();
            for n in g.order() {
                match g.node(n).op {
                    Op::Step { .. } | Op::StepBranch { .. } | Op::LeaveT0 => generic += 1,
                    Op::CallAny => calls += 1,
                    _ => typed += 1,
                }
            }
        });
        done += 1;
    }
    eprintln!(
        "{done} programs from seed {first}, {typed} typed nodes, {generic} steps, {calls} calls"
    );
    // The programs are no test of the typed forms if most of them are steps.
    assert!(typed > 4 * generic, "{done} programs");
}
