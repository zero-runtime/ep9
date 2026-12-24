//! QUIET-GC: the microtask checkpoint calls `Heap::quiet_point` when exactly one job is queued
//! (`abi/jobs.rs`). A GC then runs between two jobs, with the queued job as a root. The heap's own
//! tests: `ep9_heap` `quiet.rs` and `tests/quiet.rs`.

use core::cell::Cell;

use ep9_heap::HeapConfig;

use super::{config, isolate, on_big_stack, take_output};
use crate::{Args, Cx, Dispatch, Isolate, IsolateConfig, JsResult, Local};

/// The live bytes of each isolate here, in one string: the budget is at least this, and a quiet GC
/// is due at about half of it. So a test chooses which of the two a job reaches.
const BALLAST: usize = 2 << 20;

thread_local! {
    /// The strings of 1 KiB that each job of [`link`] makes. Many small cells: a stale word on the
    /// stack can keep one of them, and that is nothing.
    static JOB_KIB: Cell<usize> = const { Cell::new(0) };
}

/// `link(text)`: prints `text`, makes [`JOB_KIB`] strings, and queues `link` with a new
/// string that is one character shorter, until one character is left. Only the queue holds it.
fn link<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = cx.to_rust_string(args.get(0))?;
    let print = cx.global_binding("print")?.expect("print");
    cx.call(print, Local::undefined(), &[args.get(0)])?;
    let x = "x".repeat(1 << 10);
    for _ in 0..JOB_KIB.get() {
        cx.new_string(&x)?;
    }
    if text.len() > 1 {
        let next = cx.new_string(&text[1..])?;
        let link = cx.global_binding("link")?.expect("link");
        cx.enqueue_job(link, next)?;
    }
    Ok(Local::undefined())
}

fn quiet_isolate(d: Dispatch, stress: bool, generational: bool) -> Isolate {
    let base = config(d, stress);
    let mut iso = isolate(IsolateConfig {
        heap: HeapConfig {
            initial_budget: 256 << 10,
            verify_after_gc: true,
            generational,
            ..base.heap
        },
        ..base
    });
    iso.register_host_function("link", 1, link);
    take_output();
    let ballast = iso
        .with_cx(|cx| Ok(cx.new_string(&"b".repeat(BALLAST))?.bits()))
        .unwrap();
    // A strong handle for the life of the isolate.
    iso.rt.heap.new_global(crate::runtime::val(ballast));
    iso
}

/// Queues `link(text)` for each text, with jobs that allocate `kib` KiB, and runs a checkpoint.
/// The heap has no young bytes before it. Returns (collections, quiet collections) of it.
fn checkpoint(iso: &mut Isolate, kib: usize, texts: &[&str]) -> (u64, u64) {
    JOB_KIB.set(kib);
    iso.collect_garbage();
    let before = iso.gc_stats();
    iso.with_cx(|cx| {
        let link = cx.global_binding("link")?.expect("link");
        for t in texts {
            let t = cx.new_string(t)?;
            cx.enqueue_job(link, t)?;
        }
        Ok(())
    })
    .unwrap();
    iso.perform_microtask_checkpoint().unwrap();
    let after = iso.gc_stats();
    (
        after.collections - before.collections,
        after.quiet_collections - before.quiet_collections,
    )
}

/// A chain has one queued job at each step. The first step finds no young bytes; before each
/// later one the job before it allocated 1.5 MiB, so a quiet GC runs, the budget (2 MiB and more)
/// runs none, and the queued job keeps its string.
#[test]
fn a_chain_of_single_jobs_gets_a_gc_between_two_jobs() {
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let mut iso = quiet_isolate(d, false, true);
            assert_eq!(
                checkpoint(&mut iso, 1_536, &["dcba"]),
                (3, 3),
                "{}",
                d.name()
            );
            assert_eq!(take_output(), ["dcba", "cba", "ba", "a"]);
            assert_eq!(checkpoint(&mut iso, 1_536, &[]), (0, 0), "an empty queue");
            iso.verify_heap().unwrap();
        });
    }
}

/// With more jobs in the queue there is no quiet point: only the last of 3 jobs is alone. The
/// jobs run in order.
#[test]
fn a_queue_of_more_jobs_has_no_quiet_point() {
    on_big_stack(|| {
        let mut iso = quiet_isolate(Dispatch::DEFAULT, false, true);
        assert_eq!(checkpoint(&mut iso, 750, &["a", "b", "c"]), (1, 1));
        assert_eq!(take_output(), ["a", "b", "c"]);
        // Two chains of the same length: two jobs wait at every step but the last one.
        assert_eq!(checkpoint(&mut iso, 300, &["zyx", "cba"]), (1, 1));
        assert_eq!(take_output(), ["zyx", "cba", "yx", "ba", "x", "a"]);
        iso.verify_heap().unwrap();
    });
}

/// Under GC stress and without S1 the checkpoint runs no quiet GC; the output is the same.
#[test]
fn no_quiet_gc_under_stress_or_without_s1() {
    for (stress, generational) in [(true, true), (false, false)] {
        on_big_stack(move || {
            let mut iso = quiet_isolate(Dispatch::DEFAULT, stress, generational);
            // Under stress each allocation collects: a few strings are enough.
            let kib = if stress { 3 } else { 1_536 };
            assert_eq!(checkpoint(&mut iso, kib, &["cba"]).1, 0);
            assert_eq!(take_output(), ["cba", "ba", "a"]);
        });
    }
}
