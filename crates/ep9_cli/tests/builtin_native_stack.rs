//! H23 G6 end to end through the `ep9` binary: a builtin that recurses in Rust checks the
//! native stack at each step, so a small isolate stack gives the catchable RangeError
//! "Maximum call stack size exceeded" and the process never aborts.
//!
//! ```text
//! ep9 --stack-size 1|2|4 -e <script>  -> exit 0, stdout "RangeError Maximum call stack ..."
//!                                        then "after" (the script goes on after the catch)
//! ```
//!
//! FlattenIntoArray (`flat`, and `flat` called from a `flatMap` mapper) recurses once per
//! nesting level. A cyclic array nests without end, so only the native stack check (or the
//! 10,000-level cap, far past a 1-4 MiB stack in a debug build) ends it. `flatMap` itself
//! flattens one level (depth 1), so its deep case is a mapper that recurses through
//! `flatMap` (each step a host call, checked by the VM) or calls `flat`. A subprocess, so an
//! abort cannot kill the test binary.
//!
//! The second test does the same for JS recursion through host re-entry (`apply` of an
//! array-like, `call.call`, a Proxy `apply` trap, a getter) at `--stack-size 1`, where a debug
//! build holds only a few levels.

use std::process::Command;

const CASES: &[(&str, &str)] = &[
    (
        "flat on a cyclic array",
        "var a = []; a[0] = a; try { a.flat(Infinity); print('no throw'); } \
         catch (e) { print(e.name, e.message); } print('after');",
    ),
    (
        "flat of a cyclic array in a flatMap mapper",
        "var a = []; a[0] = a; try { [0].flatMap(function () { return a.flat(Infinity); }); \
         print('no throw'); } catch (e) { print(e.name, e.message); } print('after');",
    ),
    (
        "flatMap through a recursive mapper",
        "function f(x) { return [x].flatMap(f); } try { f(0); print('no throw'); } \
         catch (e) { print(e.name, e.message); } print('after');",
    ),
];

#[test]
fn recursive_builtins_throw_a_range_error_on_a_small_stack() {
    let mut failures = Vec::new();
    for mib in [1, 2, 4] {
        for (name, script) in CASES {
            let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
                .args(["--stack-size", &mib.to_string(), "-e", script])
                .output()
                .expect("run ep9");
            let stdout = String::from_utf8_lossy(&out.stdout);
            let expected = "RangeError Maximum call stack size exceeded\nafter\n";
            if out.status.code() != Some(0) || stdout != expected {
                failures.push(format!(
                    "{name}, --stack-size {mib}: status {:?}, stdout {stdout:?}, stderr {:?}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The host re-entry forms: each level is a host function that calls JS again, so each level
/// is a nested interpreter run, and in a debug build each nested run starts with one large
/// match-loop frame (about 245 KiB on aarch64) before the next native check. `left` counts
/// down for the forms that take no argument.
const REENTRY_FORMS: &[(&str, &str, &str)] = &[
    (
        "apply array-like",
        "function viaApplyLike(n) { depth++; \
         return n === 0 ? 0 : viaApplyLike.apply(null, { length: 1, 0: n - 1 }) + 1; }",
        "viaApplyLike(N)",
    ),
    (
        "call.call",
        "function viaCallCall(n) { depth++; \
         return n === 0 ? 0 : Function.prototype.call.call(viaCallCall, null, n - 1) + 1; }",
        "viaCallCall(N)",
    ),
    (
        "Proxy apply",
        "var proxyApply = new Proxy(function () {}, { apply: function (t, self, a) { depth++; \
         return a[0] === 0 ? 0 : proxyApply(a[0] - 1) + 1; } });",
        "proxyApply(N)",
    ),
    (
        "getter",
        "var getter = {}; Object.defineProperty(getter, 'x', { get: function () { depth++; \
         return left-- === 0 ? 0 : getter.x + 1; } });",
        "getter.x",
    ),
];

/// Where the recursion starts: from the script, from a host callback, or from a getter. The
/// two nested starts move the native stack pointer of the first level, so the last native
/// check that passes lands at another place above the limit.
const REENTRY_STARTS: &[(&str, &str)] = &[
    ("script", "start()"),
    ("forEach callback", "[0].forEach(function () { start(); })"),
    (
        "getter",
        "var o = {}; Object.defineProperty(o, 'g', { get: start }); o.g",
    ),
];

/// H23 G6 for host re-entry at `--stack-size 1` (DL M4-P1-OPEN (5)): a recursion of 100,000
/// levels through each form of `REENTRY_FORMS`, from each start of `REENTRY_STARTS`, ends in
/// the catchable RangeError, and the script goes on. In a debug build the 1 MiB stack holds
/// only a few levels, and before the debug margin floor (`native_margin`, 512 KiB from 1 MiB
/// up) a level could land past the stack end: Windows x64 debug aborted with 0xC00000FD on
/// "apply array-like". A subprocess per run, so an abort fails one case and not the test
/// binary. Release runs it too (about 1 KiB a level, so several hundred levels).
#[test]
fn host_reentry_throws_a_range_error_on_a_1_mib_stack() {
    let mut failures = Vec::new();
    let mut depths = Vec::new();
    for (form, define, call) in REENTRY_FORMS {
        for (start_name, start) in REENTRY_STARTS {
            let script = format!(
                "var N = 100000; var depth = 0; var left = N;\n{define}\n\
                 function start() {{ return {call}; }}\n\
                 try {{ {start}; print('no throw'); }} \
                 catch (e) {{ print(e.name, e.message); }}\n\
                 print('after'); print('depth', depth);"
            );
            let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
                .args(["--stack-size", "1", "-e", &script])
                .output()
                .expect("run ep9");
            let stdout = String::from_utf8_lossy(&out.stdout);
            let (head, depth) = stdout
                .rsplit_once("depth ")
                .unwrap_or((stdout.as_ref(), "?"));
            depths.push(format!("{form} from {start_name}={}", depth.trim_end()));
            let expected = "RangeError Maximum call stack size exceeded\nafter\n";
            if out.status.code() != Some(0) || head != expected {
                failures.push(format!(
                    "{form} from {start_name}: status {:?}, stdout {stdout:?}, stderr {:?}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
        }
    }
    println!("--stack-size 1: depths {}", depths.join(", "));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
