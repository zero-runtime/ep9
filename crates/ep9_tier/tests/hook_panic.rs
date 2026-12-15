//! A hook panic outside the `Held` window (T1 PR 3, review round 2). The hook publishes `f`,
//! then panics at the next offer before `Held::take`. The VM's sample call holds the
//! isolate's state then, and the unwind drops it while the isolate lives and the slot of `f`
//! names code in its space. `Drop for IsolateTier` leaks the space while the thread panics, so
//! no chunk goes back to the range. Test builds unwind in debug and in release, so this test
//! runs the same in both. This binary has 1 test, so no other test takes or gives back pages of
//! the process range while it counts them.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};

use common::hook::{F, HOOK_PANIC, Plan, Profiler, isolate, panic_at_next_offer, plan, run, seen};
use ep9_platform::CodeRange;
use ep9_tier::CHUNK_LEN;

#[test]
fn a_hook_panic_before_held_take_leaks_the_space() {
    let range = CodeRange::process().expect("the process code range");
    let mut iso = isolate();
    let made = range.free_bytes();
    plan(Plan {
        value: 42,
        profiler: Profiler::Good,
    });
    assert_eq!(run(&mut iso, F), Some(1), "the first call runs T0");
    assert!(seen()[0].result.is_ok(), "f is published");
    let held = range.free_bytes();
    assert_eq!(held, made - CHUNK_LEN, "the first compile took 1 chunk");
    panic_at_next_offer();
    // `g` is new, so its first call is an offer (the script's own entry can be one first).
    let r = catch_unwind(AssertUnwindSafe(|| {
        run(&mut iso, "function g() { return 2; }\ng();")
    }));
    let payload = r.expect_err("the hook panics");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&HOOK_PANIC),
        "the planned panic of the hook"
    );
    assert_eq!(
        range.free_bytes(),
        held,
        "no chunk went back: the space with the code of f leaked"
    );
    // The panic left the isolate in the middle of a call: do not use or drop it (the form of
    // the ep9_vm caught-panic tests).
    std::mem::forget(iso);
}
