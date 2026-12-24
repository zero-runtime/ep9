//! T1 S4b code runs (the T1 S4 design section 18 row 4, rules R1 and R2): the hook of
//! `common/t1.rs` translates each function at its offer under `TierStart::FirstEntry`, and the
//! next calls of the function enter the code. Each script gives the same result as T0 alone.
//!
//! | Test | It shows |
//! |---|---|
//! | `t1_code_gives_the_t0_results` | the scripts (every class, the seams, misses, polls, throws) give the T0 result, and every function but the script's own code got code |
//! | `the_code_that_runs_is_t1` | the negative control: code made with another int32 tag gives another result from the second call on, so the calls ran the T1 code |
//! | `r1_a_leave_at_each_offset_gives_the_t0_result` | rule R1: a leave for T0 at each bytecode offset of each function gives the T0 result (all scripts but the long loop) |
//! | `an_uncaught_throw_from_t1_code` | a throw with no handler leaves T1 code and the script with the T0 message |
//! | `a_deep_recursion_of_t1_code_throws_a_range_error` | the stack check of the enter seam: a RangeError that the script catches |
//!
//! The scripts call each function 2 times or more: the first call of a function is its offer,
//! and it runs T0.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

#[path = "common/t1.rs"]
mod t1;

use t1::{Plan, SCRIPTS, isolate, plan, run, seen, t0_isolate};

/// The T0 result of `src`.
fn t0(src: &str) -> Result<Option<i32>, String> {
    plan(None);
    run(&mut t0_isolate(), src)
}

/// The result of `src` with the T1 hook under `p`.
fn t1(src: &str, p: Plan) -> Result<Option<i32>, String> {
    plan(Some(p));
    let r = run(&mut isolate(), src);
    plan(None);
    r
}

#[test]
fn t1_code_gives_the_t0_results() {
    for src in SCRIPTS {
        let want = t0(src);
        assert!(matches!(want, Ok(Some(_))), "{src}: T0 gives {want:?}");
        plan(Some(Plan::default()));
        let got = run(&mut isolate(), src);
        let seen = seen();
        plan(None);
        assert_eq!(got, want, "{src}: T1 against T0 (offers {seen:?})");
        let functions: Vec<_> = seen.iter().filter(|s| s.function_id != 0).collect();
        assert!(!functions.is_empty(), "{src}: no function got an offer");
        for s in functions {
            assert!(
                s.result.is_ok(),
                "{src}: function {} got no code: {s:?}",
                s.function_id
            );
        }
    }
}

#[test]
fn the_code_that_runs_is_t1() {
    let src = "function five() { return 5; }
               let r = 0; for (let k = 0; k < 3; k++) r = r * 10 + five(); r;";
    assert_eq!(t0(src), Ok(Some(555)));
    assert_eq!(t1(src, Plan::default()), Ok(Some(555)));
    // The int32 tag with bit 1 set: `LdaSmi 5` of the T1 code gives 7. The first call is the
    // offer (T0), the next 2 run the code.
    let control = Plan {
        tag_bits: 2,
        ..Plan::default()
    };
    assert_eq!(t1(src, control), Ok(Some(577)));
}

#[test]
fn r1_a_leave_at_each_offset_gives_the_t0_result() {
    // The stack of a test thread is 2 MiB, too little for the T0 runs of a build with no optimization
    // (`t1::sibling_is_a_tail_call`).
    let runs = || {
        // All scripts but the long loop (its T0 runs take too long in a debug build at each
        // offset). A leave nests one T0 run (`run_t0`, a Rust call) on the native stack until the
        // frame returns (form N), so a recursion that leaves at each level uses one T0 run per
        // level: `fib` runs at depth 6 here (at depth 15 a debug build meets the native stack
        // limit and throws a RangeError, where T0 alone does not).
        for src in SCRIPTS.iter().filter(|s| !s.contains("200000")) {
            let src = &src.replace("fib(15)", "fib(6)");
            let want = t0(src);
            plan(Some(Plan::default()));
            let _ = run(&mut isolate(), src);
            let functions: Vec<_> = seen().into_iter().filter(|s| s.function_id != 0).collect();
            plan(None);
            for s in functions {
                for off in 0..s.len {
                    let p = Plan {
                        only: Some(s.function_id),
                        leave_at: Some(off),
                        ..Plan::default()
                    };
                    assert_eq!(
                        t1(src, p),
                        want,
                        "{src}: function {} with a leave at offset {off}",
                        s.function_id
                    );
                }
            }
        }
    };
    let thread = std::thread::Builder::new().stack_size(256 << 20);
    let done = thread.spawn(runs).expect("a thread").join();
    done.unwrap_or_else(|p| std::panic::resume_unwind(p));
}

#[test]
fn an_uncaught_throw_from_t1_code() {
    let src = "function thr(x) { if (x > 1) throw new TypeError('bad ' + x); return x; }
               let r = 0; for (let k = 0; k < 4; k++) r = r + thr(k); r;";
    let want = t0(src);
    assert_eq!(want, Err("TypeError: bad 2".to_string()));
    assert_eq!(t1(src, Plan::default()), want);
}

#[test]
fn a_deep_recursion_of_t1_code_throws_a_range_error() {
    let src = "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); }
               let r = 0;
               for (let k = 0; k < 3; k++) {
                 r = r + d(50);
                 try { d(1e7); } catch (e) { r = r + (e instanceof RangeError ? 1000 : 2000); }
               }
               r;";
    let want = t0(src);
    assert_eq!(want, Ok(Some(3150)));
    assert_eq!(t1(src, Plan::default()), want);
}
