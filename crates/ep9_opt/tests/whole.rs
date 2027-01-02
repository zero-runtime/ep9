//! JS functions as machine code: the small T0 trains a function, [`ep9_opt::compile`] gives its code, and
//! the code runs on this CPU in place of the bytecode. The result, the log and every cell must be those of
//! T0, in every way in which the code can leave.
//!
//! ```text
//!  for each list of arguments, for each control form:
//!     as it is ; with poison ; with each guard made to fail ; with a leave at each instruction ;
//!     with each feedback slot exited, and with all of them
//! ```
//!
//! ```text
//!  the random programs                200 seeds, 20 in debug, and at most 30 seconds
//!  EP9_OPT_SEEDS=<n>                  that many
//!  EP9_OPT_SEED=<n>                   the first seed (1)
//!  EP9_OPT_TIME=<s>                   at most so many seconds
//! ```

#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]

mod common;
mod native;

use std::time::{Duration, Instant};

use common::check::{A, A::*, Right, Trained, trained, trained_live};
use common::functions::{GOLDEN, KERNELS};
use common::leaves::{ACCESSORS, LEAVES, LOOPS, MATH, METHODS, NEWS, SUNK, TEXTS};
use common::programs::{
    FUNCTION, MORE, MORE_METHODS, MORE_OBJECTS, TRAIN, leaves, methods, objects, source,
    train_methods, train_objects,
};
use common::props::{PROP_KERNELS, PROPS};
use common::random::Plan;
use common::ranges::RANGES;
use common::*;
use ep9_opt::ir::Graph;
use ep9_opt::request::*;
use ep9_opt::{CompileRequest, cfg, compile};
use native::mirror::{Mirror, Way, call};
use native::world::{LAYOUT, World};
use native::{Code, HOST};

/// The most time for the random programs.
const TIME: Duration = Duration::from_secs(30);

/// How often the code ended in each way.
#[derive(Default, Debug)]
struct Seen {
    codes: u32,
    no_feed: u32,
    /// The code gave the result.
    returns: u32,
    throws: u32,
    /// T0 went on: after an exit, or in another way.
    exits: u32,
    leaves: u32,
    /// The exits by the guard that had to fail.
    asked: u32,
}

/// Compiles the function of `t`, and compares each run with T0.
/// It gives the number of guards, if there is code.
fn check<'a>(
    t: &Trained<'a>,
    w: &mut World<'a>,
    rights: &[Right<'_>],
    (control, tests, exited): (Control, TestControls, &[u32]),
    seen: &mut Seen,
) -> Option<u32> {
    let host = |req: &mut CompileRequest<'_>| {
        (req.arch, req.layout, req.control) = (HOST, &LAYOUT, control);
        req.tests = TestControls {
            check_alloc: true,
            ..tests
        };
    };
    t.with(host, |req| {
        let req = &CompileRequest { exited, ..*req };
        let what = || format!("{} {:?} {:?}", t.src, req.control, req.tests);
        let p = match compile(req) {
            Ok(p) => p,
            Err(Refusal::Missing(Part::NativeFeed)) if !native_feed() => {
                seen.no_feed += 1;
                return None;
            }
            Err(e) => panic!("{}: {e:?}", what()),
        };
        seen.codes += 1;
        let code = Code::with_cells(&p.desc, &Mirror::cells_of(&w.arena, &t.t0));
        w.control = req.control;
        w.records = reader::check(req, &p).unwrap_or_else(|e| panic!("{}: {e}", what()));
        for right in rights {
            let end = t.end(right.args, |t0, args| {
                let (out, way) = call(w, &code, t0, args);
                *match way {
                    Way::Return => &mut seen.returns,
                    Way::Throw => &mut seen.throws,
                    Way::Exit(_) => &mut seen.exits,
                    Way::Leave => &mut seen.leaves,
                } += 1;
                if let Way::Exit(k) = way {
                    seen.asked += u32::from(req.tests.fail_guard == Some(k));
                }
                out
            });
            if end != right.end {
                let file = std::env::temp_dir().join("ep9_opt_whole.bin");
                let _ = std::fs::write(&file, code.bytes());
                panic!(
                    "{} {:?} exited {:?}\ncode {end:?}\nT0   {:?}\ntext in {}\n{}",
                    what(),
                    right.args,
                    req.exited,
                    right.end,
                    file.display(),
                    t.graph().0
                );
            }
        }
        Some(p.exits)
    })
}

/// Every way to leave, each `stride`th of its kind.
fn every_way(t: &Trained<'_>, runs: &[&[A]], stride: usize, seen: &mut Seen) {
    let rights: Vec<Right<'_>> = runs.iter().map(|args| t.right(args)).collect();
    let off = TestControls::OFF;
    let (mut w, offsets, slots) = t.with(
        |_| (),
        |req| {
            let plan = Plan {
                g: Graph::new(1, req.parameter_count, req.register_count, V),
                stores: Default::default(),
            };
            let w = World::new(&plan, req.control);
            let cfg = cfg::build(req).expect("blocks");
            let offsets: Vec<u32> = cfg.insns.iter().map(|x| x.offset).collect();
            (
                w,
                offsets,
                (0..req.slot_kinds.len() as u32).collect::<Vec<_>>(),
            )
        },
    );
    for control in [Control::Nested, Control::Threaded] {
        let mut with = |tests: TestControls, exited: &[u32]| {
            check(t, &mut w, &rights, (control, tests, exited), seen)
        };
        let guards = with(off, &[]).unwrap_or(0);
        let poison = true;
        with(TestControls { poison, ..off }, &[]);
        if t.live {
            let lose_add = true;
            with(TestControls { lose_add, ..off }, &[]);
            let tests = TestControls {
                lose_add,
                poison,
                ..off
            };
            with(tests, &[]);
        }
        for k in (0..guards).step_by(stride) {
            let fail_guard = Some(k);
            with(TestControls { fail_guard, ..off }, &[]);
            if k % 3 == 0 {
                let tests = TestControls {
                    fail_guard,
                    poison,
                    ..off
                };
                with(tests, &[]);
            }
        }
        for &bc in offsets.iter().step_by(stride) {
            let leave_at = Some(bc);
            with(TestControls { leave_at, ..off }, &[]);
        }
        for exited in slots.chunks(1).step_by(stride).chain([&slots[..]]) {
            with(off, exited);
        }
    }
}

fn enough(seen: &Seen, codes: u32) {
    eprintln!("{seen:?}");
    let codes = if native_feed() { codes } else { codes / 20 };
    assert!(seen.codes >= codes && seen.returns > codes / 4, "{seen:?}");
    assert!(seen.exits > codes / 5 && seen.asked > 0, "{seen:?}");
    assert_eq!(seen.no_feed == 0, native_feed());
    // A leave needs the native word too. Without it only a step that throws to a handler goes on in T0.
    assert!(seen.leaves > 0 || !native_feed(), "{seen:?}");
}

#[test]
fn the_golden_functions() {
    let mut seen = Seen::default();
    for (src, function, train) in GOLDEN {
        trained(src, *function, train, |t| {
            every_way(t, train, 1, &mut seen);
        });
    }
    enough(&seen, 800);
}

/// The kernels with the arguments of the training, and with others: a string in an array, too few
/// elements, a number of another form.
#[test]
fn the_kernels() {
    const TEXT: A = K(
        ep9_facts::ElementsKind::PackedElements,
        &[N(1.0), S("s"), N(0.5)],
    );
    const SHORT: A = L(&[1.0, 2.5]);
    let mut seen = Seen::default();
    for (_, (src, function, train)) in KERNELS {
        trained(src, *function, train, |t| {
            every_way(t, train, 1, &mut seen);
            let args = train[0];
            let mut others: Vec<Vec<A>> = Vec::new();
            for i in 0..args.len() {
                for other in [TEXT, SHORT, N(2.5), S("3"), U] {
                    let mut list = args.to_vec();
                    list[i] = other;
                    others.push(list);
                }
            }
            let others: Vec<&[A]> = others.iter().map(|l| &l[..]).collect();
            every_way(t, &others, 9, &mut seen);
        });
    }
    enough(&seen, 1000);
}

/// The functions with named properties and globals, with the live ids.
#[test]
fn the_property_functions() {
    let mut seen = Seen::default();
    for (src, train, more) in PROPS {
        trained_live(src, 1, train, |t| {
            every_way(t, train, 1, &mut seen);
            every_way(t, more, 5, &mut seen);
        });
    }
    enough(&seen, 1000);
}

/// The functions that call `Math`, small functions, methods, getters and setters.
#[test]
fn the_functions_with_calls() {
    let mut seen = Seen::default();
    for rows in [MATH, LEAVES, METHODS, ACCESSORS, NEWS, SUNK, TEXTS] {
        for (src, train, more, _) in rows {
            trained_live(src, 1, train, |t| {
                every_way(t, train, 1, &mut seen);
                every_way(t, more, 5, &mut seen);
                every_way(&t.exited_inside(), more, 50, &mut seen);
            });
        }
    }
    for (_, src, train) in LOOPS {
        trained_live(src, 1, train, |t| every_way(t, train, 3, &mut seen));
    }
    enough(&seen, 1500);
}

/// The functions with int32 operations and indexes that need no check.
#[test]
fn the_functions_with_ranges() {
    let mut seen = Seen::default();
    for (src, train, more, _) in RANGES {
        trained_live(src, 1, train, |t| {
            every_way(t, train, 1, &mut seen);
            every_way(t, more, 5, &mut seen);
        });
    }
    enough(&seen, 1500);
}

#[test]
fn the_property_kernels() {
    let mut seen = Seen::default();
    for (_, src, train) in PROP_KERNELS {
        trained_live(src, 1, train, |t| {
            every_way(t, train, 1, &mut seen);
            let args = train[0];
            let mut others: Vec<Vec<A>> = Vec::new();
            for i in 0..args.len() {
                for other in [O(&[("x", N(1.0))]), P(&[]), N(2.5), U] {
                    let mut list = args.to_vec();
                    list[i] = other;
                    others.push(list);
                }
            }
            let others: Vec<&[A]> = others.iter().map(|l| &l[..]).collect();
            every_way(t, &others, 9, &mut seen);
        });
    }
    enough(&seen, 500);
}

/// `cells` (the solver loop of navier-stokes), `saxpy` and a sum of int32 values, `r` times over. The training
/// has 1 round, and the timed run many.
const TIMED: &[(&str, &str, &[A], usize)] = &[
    (
        "cells",
        "function f(x, y, n, a, c, r) { for (var k = 0; k < r; k++) for (var j = 1; j < n - 1; j++) { var row = j * n; var last = x[row]; for (var i = 1; i < n - 1; i++) { var at = row + i; last = x[at] = (y[at] + a * (last + x[at + 1] + x[at - n] + x[at + n])) / c; } } return x[n + 1]; }",
        &[GRID20, GRID20, N(20.0), N(0.25), N(2.5), N(1.0)],
        5,
    ),
    (
        "saxpy",
        "function f(x, y, n, a, r) { for (var k = 0; k < r; k++) for (var i = 0; i < n; i++) y[i] = a * x[i] + y[i] * 0.5; return y[1]; }",
        &[GRID20, GRID20, N(400.0), N(0.25), N(1.0)],
        4,
    ),
    (
        "sum",
        "function f(a, n, r) { var s = 0; for (var k = 0; k < r; k++) { s = 0; for (var i = 0; i < n; i++) s = (s + (i ^ a)) | 0; } return s; }",
        &[N(3.0), N(400.0), N(1.0)],
        2,
    ),
];

const GRID20: A = K(ep9_facts::ElementsKind::PackedDouble, &[N(1.5); 400]);

/// What the poll of each pass costs, and what the checks cost that `pass/hoist.rs` moves out of a loop. Code
/// with no poll is the bound for each cheaper form of the poll. The numbers are for a release build:
/// `cargo test --release -p ep9_opt --test whole -- --ignored --nocapture the_time_of`
#[test]
#[ignore = "a measurement"]
fn the_time_of_polls_and_of_checks_in_loops() {
    let off = TestControls::OFF;
    let ways = [
        ("as built", off),
        (
            "no poll",
            TestControls {
                no_poll: true,
                ..off
            },
        ),
        (
            "checks in the loop",
            TestControls {
                no_hoist: true,
                ..off
            },
        ),
    ];
    for &(name, src, args, rounds) in TIMED {
        trained(src, 1, &[args], |t| {
            let mut many = args.to_vec();
            many[rounds] = N(20_000.0);
            let mut w = t.with(
                |_| (),
                |req| {
                    let g = Graph::new(1, req.parameter_count, req.register_count, V);
                    let stores = Default::default();
                    World::new(&Plan { g, stores }, req.control)
                },
            );
            w.start = 1 << 40;
            let mut best = [Duration::MAX; 3];
            let mut ends = Vec::new();
            for _ in 0..15 {
                for (i, (_, tests)) in ways.iter().enumerate() {
                    let host = |req: &mut CompileRequest<'_>| {
                        (req.arch, req.layout, req.tests) = (HOST, &LAYOUT, *tests);
                    };
                    let (code, control, records) = t.with(host, |req| {
                        let p = compile(req).expect("the kernel compiles");
                        let cells = Mirror::cells_of(&w.arena, &t.t0);
                        let records = reader::check(req, &p).expect("good records");
                        (Code::with_cells(&p.desc, &cells), req.control, records)
                    });
                    (w.control, w.records) = (control, records);
                    let (mut time, mut way) = (Duration::ZERO, None);
                    ends.push(t.end(&many, |t0, args| {
                        let start = Instant::now();
                        let (out, how) = call(&mut w, &code, t0, args);
                        (time, way) = (start.elapsed(), Some(how));
                        out
                    }));
                    assert_eq!(way, Some(Way::Return), "{name}");
                    best[i] = best[i].min(time);
                }
            }
            assert!(ends.iter().all(|e| *e == ends[0]), "{name}: other results");
            for (i, (way, _)) in ways.iter().enumerate() {
                let ratio = best[i].as_secs_f64() / best[0].as_secs_f64();
                eprintln!("{name:6} {way:20} {:>9.1?} {ratio:.3}", best[i]);
            }
        });
    }
}

fn number(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(text.parse().expect("a number"))
}

/// Runs `one` for each seed that there is time for.
fn all(one: impl Fn(u64, &mut Seen)) {
    let count = if cfg!(debug_assertions) { 20 } else { 200 };
    let count = number("EP9_OPT_SEEDS").unwrap_or(count);
    let first = number("EP9_OPT_SEED").unwrap_or(1);
    let time = number("EP9_OPT_TIME").map_or(TIME, Duration::from_secs);
    let (start, mut done) = (Instant::now(), 0);
    let mut seen = Seen::default();
    for seed in first..first + count {
        if start.elapsed() > time {
            break;
        }
        done += 1;
        let _named = Seed(seed);
        one(seed, &mut seen);
    }
    eprintln!("{done} programs from seed {first} in {:?}", start.elapsed());
    enough(&seen, 40 * done);
}

#[test]
fn random_programs() {
    all(|seed, seen| {
        trained(&source(seed), FUNCTION, TRAIN, |t| {
            every_way(t, TRAIN, 11, seen);
            every_way(t, MORE, 13, seen);
        });
    });
}

/// Programs that call `Math`, small functions, getters and setters.
#[test]
fn random_leaves() {
    all(|seed, seen| {
        let train = train_objects(seed);
        trained_live(&leaves(seed), FUNCTION, train, |t| {
            every_way(t, train, 11, seen);
            every_way(t, MORE_OBJECTS, 13, seen);
        });
    });
}

/// Programs that call methods, which read `this`, write it and call each other.
#[test]
fn random_methods() {
    all(|seed, seen| {
        let train = train_methods(seed);
        trained_live(&methods(seed), FUNCTION, train, |t| {
            every_way(t, train, 11, seen);
            every_way(t, MORE_METHODS, 13, seen);
        });
    });
}

/// Programs with named properties and globals, by the live ids.
#[test]
fn random_objects() {
    all(|seed, seen| {
        let train = train_objects(seed);
        trained_live(&objects(seed), FUNCTION, train, |t| {
            every_way(t, train, 11, seen);
            every_way(t, MORE_OBJECTS, 13, seen);
        });
    });
}
