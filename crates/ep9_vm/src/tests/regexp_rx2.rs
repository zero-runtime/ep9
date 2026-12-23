//! RX2 in the VM (`ep9_rx2`; `regexp_rx1.rs`, "Machine code"): which isolates make machine code for
//! RegExp, and when its memory is free again. What the code does is tested in `ep9_rx2`, and with
//! JS in `ep9_builtins` `tests/regexp.rs` (`common::run_rx2`).

use super::regexp_rx1::{create, exec_text, units};
use super::{config, isolate};
use crate::runtime::Runtime;
use crate::tier::{TierHooks, TierStart};
use crate::{Cx, Dispatch, ExecOptions, Isolate};

/// A tier manager that compiles nothing: the JS stays in T0.
static NO_TIER: TierHooks = TierHooks {
    on_hot: |_, _, _| {},
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

fn armed(start: TierStart) -> Isolate {
    let options = ExecOptions::jit().tier_hooks(&NO_TIER, start);
    Isolate::new_with(config(Dispatch::DEFAULT, false), options).expect("a jit isolate")
}

fn run<R>(iso: &mut Isolate, f: impl FnOnce(&mut Cx<'_>, &Runtime) -> R) -> R {
    let mut cx = Cx::new(&mut iso.cx);
    f(&mut cx, &iso.rt)
}

fn stats(rt: &Runtime) -> Option<ep9_rx2::Stats> {
    rt.regexp_programs.native_stats()
}

/// No tier table, no machine code: T0 stays the interpreter in a jit build too.
#[test]
fn only_an_isolate_with_a_tier_table_makes_machine_code() {
    let mut t0 = isolate(config(Dispatch::DEFAULT, false));
    let mut t1 = armed(TierStart::Sampled);
    let mut forced = armed(TierStart::FirstEntry);
    let counts = |iso: &mut Isolate, execs: usize| {
        run(iso, |cx, rt| {
            let r = create(cx, rt, "b+c", "").unwrap();
            for _ in 0..execs {
                assert_eq!(exec_text(cx, rt, r, &units("abbbc")), "1-5");
            }
            stats(rt).map(|s| (s.made, s.retries))
        })
    };
    assert_eq!(counts(&mut t0, 100), None);
    assert_eq!(counts(&mut t1, 3), Some((0, 0)), "not hot yet");
    assert_eq!(counts(&mut t1, 200), Some((1, 0)));
    assert_eq!(counts(&mut forced, 1), Some((1, 0)));
}

/// Two forms of one program, a stop at the interrupt word, and the stack cap: as in T0.
#[test]
fn an_exec_ends_as_in_the_interpreter() {
    super::on_big_stack(|| {
        let mut iso = armed(TierStart::FirstEntry);
        run(&mut iso, |cx, rt| {
            let r = create(cx, rt, "(a)*b", "").unwrap();
            assert_eq!(exec_text(cx, rt, r, &units("xaab")), "1-4");
            assert_eq!(exec_text(cx, rt, r, &units("\u{4e2d}aab")), "1-4");
            assert_eq!(stats(rt).unwrap().made, 2, "one code for each form");
            // As `stack_overflow_is_a_range_error` of the interpreter.
            let long = vec![u16::from(b'a'); 6_000_000];
            assert_eq!(
                exec_text(cx, rt, r, &long),
                "RangeError: Maximum call stack size exceeded"
            );
            assert_eq!(stats(rt).unwrap().retries, 1);
            assert_eq!(exec_text(cx, rt, r, &units("aab")), "0-3");
        });
    });
}

/// The code dies with its program: when the GC has freed the RegExp objects and the program cache
/// let the program go. So the code memory of many short-lived patterns does not grow.
#[test]
fn a_dead_program_frees_its_code() {
    let mut iso = armed(TierStart::FirstEntry);
    let round = |iso: &mut Isolate, name: &str| {
        for i in 0..1500 {
            run(iso, |cx, rt| {
                let r = create(cx, rt, &format!("{name}{i}[a-f]+x"), "").unwrap();
                let text = format!("  {name}{i}abcx");
                let end = text.len();
                assert_eq!(exec_text(cx, rt, r, &units(&text)), format!("2-{end}"));
            });
        }
        iso.collect_garbage();
        stats(&iso.rt).unwrap()
    };
    let (a, b) = (round(&mut iso, "p"), round(&mut iso, "q"));
    assert_eq!((a.made, b.made), (1500, 3000));
    // The cache holds at most 1,024 programs; the others are gone.
    assert!(b.used * 1500 <= a.used * 1600, "{a:?} {b:?}");
    let one = a.used / 1024;
    assert!(b.used < one * 1100, "{a:?} {b:?}");
    assert_eq!((b.refused, b.retries), (0, 0), "{b:?}");
}

/// Dead programs fill the code memory, and nothing else asks for a GC: a hot program with no room
/// does, once for each filled memory, so each program gets its code.
#[test]
fn a_full_code_memory_starts_a_gc() {
    let mut iso = armed(TierStart::FirstEntry);
    let gcs = |iso: &Isolate| iso.gc_stats().collections;
    // More units than the program cache takes, so only the RegExp object holds the program.
    let source = |i: usize| format!("k{i}{}", "[b-f]".repeat(1000));
    let one = |iso: &mut Isolate, i: usize| {
        run(iso, |cx, rt| {
            let r = create(cx, rt, &source(i), "").unwrap();
            assert_eq!(exec_text(cx, rt, r, &units("k0bcdef")), "null");
            stats(rt).unwrap()
        })
    };
    let (before, size) = (gcs(&iso), one(&mut iso, 0).used);
    // Three times the 8 MiB.
    let count = 3 * (8 << 20) / size;
    let mut most = 0;
    for i in 1..count {
        most = most.max(one(&mut iso, i).used);
    }
    let end = stats(&iso.rt).unwrap();
    assert_eq!(end.made as usize, count, "{end:?}");
    assert!(most <= 8 << 20 && most > 6 << 20, "{most}");
    // Each GC came after one try with no room, and freed nearly all.
    let gcs = gcs(&iso) - before;
    assert!((2..=4).contains(&gcs), "{gcs} GCs for {count} programs");
    assert_eq!((u64::from(end.refused), end.retries), (gcs, 0), "{end:?}");
}

/// When the programs that fill the memory are alive, a hot program runs in the interpreter, and the
/// GCs that find nothing are few.
#[test]
fn a_code_memory_full_of_live_programs_starts_few_gcs() {
    let mut iso = armed(TierStart::FirstEntry);
    run(&mut iso, |cx, rt| {
        // The conservative scan of the stack keeps them.
        let mut live = [None; 1000];
        let mut n = 0;
        while stats(rt).unwrap().refused == 0 {
            let source = format!("k{n}{}", "[b-f]".repeat(1000));
            let r = create(cx, rt, &source, "").unwrap();
            assert_eq!(exec_text(cx, rt, r, &units("k0bcdef")), "null");
            live[n] = Some(r);
            n += 1;
        }
        let last = live[n - 1].unwrap();
        let gcs = rt.heap.stats().collections;
        for _ in 0..1000 {
            assert_eq!(exec_text(cx, rt, last, &units("xk0bcdef")), "null");
        }
        assert_eq!(rt.heap.stats().collections, gcs, "no GC for each exec");
        assert_eq!(stats(rt).unwrap().made as usize, n - 1);
        core::hint::black_box(&live);
    });
}
