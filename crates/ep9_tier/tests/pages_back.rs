//! The T1 S4 design, section 18 row 3: after the drop of 2 isolates the process code range has
//! the pages of both chunks back. This binary has 1 test, so no other test takes or gives back
//! pages of the process range while it counts them.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

mod common;

use common::hook::{F, Plan, Profiler, isolate, plan, run, seen};
use ep9_platform::CodeRange;
use ep9_tier::CHUNK_LEN;

#[test]
fn after_the_drop_of_2_isolates_the_range_has_the_pages_back() {
    let range = CodeRange::process().expect("the process code range");
    let before = range.free_bytes();
    let (mut a, mut b) = (isolate(), isolate());
    let made = range.free_bytes();
    for (iso, v) in [(&mut a, 42), (&mut b, 43)] {
        plan(Plan {
            value: v,
            profiler: Profiler::Good,
        });
        assert_eq!(run(iso, F), Some(1));
        assert!(seen()[0].result.is_ok());
    }
    assert_eq!(
        range.free_bytes(),
        made - 2 * CHUNK_LEN,
        "each isolate took 1 chunk at its first compile"
    );
    assert_eq!(run(&mut a, "f();"), Some(42));
    assert_eq!(run(&mut b, "f();"), Some(43));
    drop(a);
    drop(b);
    assert_eq!(
        range.free_bytes(),
        before,
        "the pages of both chunks are back"
    );
}
