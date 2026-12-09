//! T1 PR 3 with a real isolate: the tier state in the isolate's slot owns its chunk, and the
//! publish goes through the `ep9_vm` seat (`TierCx::register`, the profiler step,
//! `Registered::commit`). The hook is `common::hook`.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_vm_sink_publishes_in_the_d6_order` | the D6 steps through the real `TierCx`: the profiler closure runs 1 time, after the registry step (the word says Installed) and before the slot write; a JS call then enters the code. Also with a profiler whose writes fail (advisory) |
//! | `a_registry_refusal_leaves_the_function_in_t0` | a generator: the registry step refuses, the closure does not run, the word is as before, the call runs T0; the object stays in the space |
//! | `an_isolate_with_installed_code_drops_clean` | an isolate drops with code in a slot, and the next isolate works |
//! | `two_isolates_share_no_chunk` | 2 live isolates: 2 disjoint chunks, each runs its own code |
//!
//! "After the drop of 2 isolates the range has the pages back" is `tests/pages_back.rs` (a
//! binary with 1 test, so no other test takes pages of the process range meanwhile).
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

mod common;

use common::hook::{F, Plan, Profiler, isolate, plan, run, seen};
use ep9_tier::{CHUNK_LEN, Counts};
use ep9_vm::tier::{HotReason, TierState};

#[test]
fn the_vm_sink_publishes_in_the_d6_order() {
    for profiler in [Profiler::Good, Profiler::FullDisk] {
        let mut iso = isolate();
        plan(Plan {
            value: 42,
            profiler,
        });
        assert_eq!(
            run(&mut iso, F),
            Some(1),
            "{profiler:?}: the first call runs T0"
        );
        let s = seen();
        assert_eq!(s.len(), 1, "{profiler:?}: 1 publish");
        let s = &s[0];
        assert_eq!(s.reason, HotReason::VectorMade, "{profiler:?}");
        let range = s.result.clone().expect("published");
        assert_eq!(
            s.profiler_calls,
            [(
                range.clone(),
                "ep9 t1 test".to_owned(),
                TierState::Installed
            )],
            "{profiler:?}: 1 profiler step, after the registry step"
        );
        assert_eq!(s.word_before.state(), TierState::Idle);
        assert_eq!(s.word_after.state(), TierState::Installed);
        assert!(s.chunk.contains(&range.start) && s.chunk.contains(&(range.end - 1)));
        assert_eq!(s.chunk.len(), CHUNK_LEN);
        assert_eq!(
            s.counts,
            Counts {
                published: 1,
                refused: 0
            }
        );
        match profiler {
            Profiler::Good => assert_eq!((s.not_written, s.error), (0, None)),
            Profiler::FullDisk => assert_eq!(
                (s.not_written, s.error),
                (1, Some(std::io::ErrorKind::StorageFull)),
                "the failed write is counted and does not stop the publish"
            ),
        }
        // The slot was written last: calls enter the stub now.
        assert_eq!(run(&mut iso, "f();"), Some(42), "{profiler:?}");
        assert_eq!(run(&mut iso, "f() + f();"), Some(84), "{profiler:?}");
    }
}

#[test]
fn a_registry_refusal_leaves_the_function_in_t0() {
    let mut iso = isolate();
    plan(Plan {
        value: 42,
        profiler: Profiler::Good,
    });
    let src = "function* g() { yield 1; }\ng().next().value;";
    assert_eq!(run(&mut iso, src), Some(1));
    let s = seen();
    assert_eq!(s.len(), 1, "the sample offers the generator");
    let s = &s[0];
    assert!(
        s.result.as_ref().is_err_and(|e| e.contains("Generator")),
        "{:?}",
        s.result
    );
    assert!(
        s.profiler_calls.is_empty(),
        "the refusal stops the publish first"
    );
    assert_eq!(s.word_after, s.word_before, "the word goes back");
    assert_eq!(
        s.counts,
        Counts {
            published: 0,
            refused: 1
        }
    );
    assert_eq!(s.registrations, 1, "the object stays in the space (H38-Q4)");
    assert_eq!(
        run(&mut iso, "g().next().value;"),
        Some(1),
        "T0 still runs g"
    );
}

#[test]
fn an_isolate_with_installed_code_drops_clean() {
    for round in 0..2 {
        let mut iso = isolate();
        plan(Plan {
            value: 40 + round,
            profiler: Profiler::Good,
        });
        assert_eq!(run(&mut iso, F), Some(1));
        assert!(seen()[0].result.is_ok());
        assert_eq!(run(&mut iso, "f();"), Some(40 + round));
        drop(iso);
    }
}

#[test]
fn two_isolates_share_no_chunk() {
    let (mut a, mut b) = (isolate(), isolate());
    let mut chunks = Vec::new();
    for (iso, v) in [(&mut a, 42), (&mut b, 43)] {
        plan(Plan {
            value: v,
            profiler: Profiler::Good,
        });
        assert_eq!(run(iso, F), Some(1));
        let s = seen();
        let range = s[0].result.clone().expect("published");
        assert!(s[0].chunk.contains(&range.start));
        chunks.push(s[0].chunk.clone());
    }
    let (x, y) = (&chunks[0], &chunks[1]);
    assert!(x.end <= y.start || y.end <= x.start, "{x:x?} {y:x?}");
    assert_eq!(run(&mut a, "f();"), Some(42));
    assert_eq!(run(&mut b, "f();"), Some(43));
}
