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

use t1::{Plan, isolate, plan, run, seen, t0_isolate};

/// The scripts: each completion is an int32.
const SCRIPTS: &[&str] = &[
    // Constants, moves, Add, Inc, TestLessThan, JumpLoop, Return.
    "function sum(n) { let s = 0; for (let i = 0; i < n; i++) { s = s + i; } return s; }
     let r = 0; for (let k = 0; k < 3; k++) r = r + sum(100); r;",
    // The jumps on true, false, null, undefined and ToBoolean, with their step misses.
    "function f(x) { if (x) { return 1; } if (x === null) { return 2; } const y = x ?? 5; return y === 5 ? 3 : 4; }
     let r = 0; for (const v of [0, 1, null, undefined, '', 'a', 2.5, NaN]) r = r * 4 + f(v); r;",
    // Class F: property loads and stores, globals, keyed loads.
    "var gl = 1; function g(o) { gl = gl + 1; o.e = gl; return o.a + o['b'] + o.c.d + o.e; }
     let r = 0; for (let k = 0; k < 4; k++) r = r + g({a: 1, b: 2, c: {d: 3}}); r;",
    // The call seam (Call*, Construct) and the callees' own code.
    "function P(x) { this.x = x; } function add1(a) { return a + 1; }
     function c(n) { let s = 0; for (let i = 0; i < n; i++) { s = s + add1(i) + new P(i).x; } return s; }
     let r = 0; for (let k = 0; k < 3; k++) r = r + c(10); r;",
    // Closures: context slots, the current function.
    "function cl() { let n = 0; return () => ++n; }
     let r = 0; for (let k = 0; k < 3; k++) { const f = cl(); f(); f(); r = r + f(); } r;",
    // Throws: a handler in the frame, a handler in the T0 caller, finally.
    "function t(x) { try { if (x) throw x; return 1; } catch (e) { return e + 10; } finally { x = 0; } }
     function u(x) { if (x > 1) throw x; return x; }
     let r = 0; for (let k = 0; k < 4; k++) { r = r + t(k); try { r = r + u(k); } catch (e) { r = r + e * 100; } } r;",
    // Class S: switch, spread, for-in, typeof.
    "function s(x) { switch (x) { case 0: return 1; case 1: return 2; default: return 3; } }
     function sp(...a) { let n = 0; for (const v of a) n = n + v; return n; }
     function fi(o) { let n = 0; for (const p in o) n = n + p.length; return n + (typeof o === 'object' ? 1 : 0); }
     let r = 0; for (let k = 0; k < 3; k++) r = r + s(k) + sp(1, k, 2) + sp(...[k, 3]) + fi({ab: 1, c: 2}); r;",
    // The int32 misses: an Add that overflows, doubles, a compare of doubles.
    "function ov(a) { return a + 2147483647; } function dbl(a) { return (a + 0.5) * 2; }
     function lt(a, b) { return a < b ? 1 : 0; }
     let r = 0; for (let k = 0; k < 3; k++) { r = r + (ov(k) - 2147483647) + dbl(k) + lt(k + 0.5, 1.5); } r | 0;",
    // A long loop: the budget runs out at the JumpLoop (the poll seam).
    "function long(n) { let s = 0; let i = 0; while (i < n) { s = (s + i) | 0; i++; } return s; }
     let r = 0; for (let k = 0; k < 3; k++) r = (r + long(200000)) | 0; r;",
    // Recursion: T1 code calls itself.
    "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
     let r = 0; for (let k = 0; k < 3; k++) r = r + fib(15); r;",
];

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
