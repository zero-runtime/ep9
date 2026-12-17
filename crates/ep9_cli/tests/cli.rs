//! The command line of the `ep9` binary: sources, flags, exit status and error reports.

use std::process::Command;

struct Out {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn ep9(args: &[&str]) -> Out {
    ep9_env(args, &[])
}

fn ep9_env(args: &[&str], env: &[(&str, &str)]) -> Out {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(args)
        .env_remove("EP9_CLI_FAULT")
        .env_remove("RUST_BACKTRACE")
        .envs(env.iter().copied())
        .output()
        .expect("run ep9");
    Out {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[test]
fn eval_prints_and_exits_0() {
    let o = ep9(&[
        "-e",
        "print(1 + 2, 'a' + 'b', [1, 2], null); gc(); print(typeof gc)",
    ]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "3 ab 1,2 null\nfunction\n");
    assert_eq!(o.stderr, "");
}

#[test]
fn uncaught_error_reports_file_line_utf16_column() {
    // "😀" is 2 UTF-16 units, so `new` is at UTF-16 column 20 of line 2 (byte column 24).
    let o = ep9(&[
        "-e",
        "print('x');\n/* 😀😀 */ var e = new TypeError('bad');\nthrow e;",
    ]);
    assert_eq!(o.code, Some(1));
    assert_eq!(o.stdout, "x\n");
    let first = o.stderr.lines().next().unwrap_or("");
    assert_eq!(
        first, "[eval]:2:20: Uncaught TypeError: bad",
        "{}",
        o.stderr
    );
    assert!(o.stderr.contains("    at [eval]:2:20"), "{}", o.stderr);
}

#[test]
fn uncaught_non_error_values() {
    let o = ep9(&["-e", "throw 42"]);
    assert_eq!(o.code, Some(1));
    assert_eq!(o.stderr.trim_end(), "[eval]:1:1: Uncaught 42");
    let o = ep9(&["-e", "throw { toString() { return 'custom'; } }"]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.contains("Uncaught custom"), "{}", o.stderr);
}

#[test]
fn compile_errors_exit_1_with_a_position() {
    let o = ep9(&["-e", "var ok = 1;\nvar = ;"]);
    assert_eq!(o.code, Some(1));
    assert!(o.stderr.starts_with("[eval]:2:"), "{}", o.stderr);
    assert!(o.stderr.contains("SyntaxError"), "{}", o.stderr);
    // A class auto-accessor: unsupported (async generators compile since M3-P2 ASYNCGEN).
    let o = ep9(&["-e", "class A { accessor x = 1 }"]);
    assert_eq!(o.code, Some(1));
    assert!(
        o.stderr
            .contains("[eval]:1:11: SyntaxError: ep9 BytecodeGen v0 does not support"),
        "{}",
        o.stderr
    );
}

#[test]
fn a_panic_is_an_internal_error_with_exit_70() {
    // The panic hook prints one ep9 line and exits 70 on the isolate thread, before Rust's
    // default report; under `panic = "abort"` the status stays 70 (not 134).
    let o = ep9_env(&["-e", "print('never')"], &[("EP9_CLI_FAULT", "panic")]);
    assert_eq!(o.code, Some(70), "{}", o.stderr);
    assert_eq!(o.stdout, "");
    let mut lines = o.stderr.lines();
    assert_eq!(
        lines.next(),
        Some("ep9: internal error: injected panic (EP9_CLI_FAULT=panic) (this is an ep9 bug)"),
        "{}",
        o.stderr
    );
    let at = lines.next().unwrap_or("");
    // The path separator is the host's (`crates\ep9_cli\...` on Windows).
    assert!(
        at.starts_with("ep9: panicked at crates")
            && at.contains("run.rs:")
            && at.ends_with(" on thread 'ep9-isolate'"),
        "{}",
        o.stderr
    );
    assert!(
        !o.stderr.contains("thread 'ep9-isolate' panicked"),
        "{}",
        o.stderr
    );
    // Without the hook variable the same script runs.
    let o = ep9(&["-e", "print('ran')"]);
    assert_eq!(
        (o.code, o.stdout.as_str()),
        (Some(0), "ran\n"),
        "{}",
        o.stderr
    );
}

#[test]
fn deep_recursion_is_a_catchable_range_error() {
    let o = ep9(&[
        "-e",
        "function f(n) { return f(n + 1) + 1; }\n\
         try { f(0); } catch (e) { print(e instanceof RangeError, e.message); }\n\
         print('alive');",
    ]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "true Maximum call stack size exceeded\nalive\n");
}

#[test]
fn strict_and_module_flags() {
    let o = ep9(&[
        "--strict",
        "-e",
        "try { undeclared = 1 } catch (e) { print(e.name) }",
    ]);
    assert_eq!(o.stdout, "ReferenceError\n", "{}", o.stderr);
    let o = ep9(&["-e", "undeclared = 1; print(undeclared)"]);
    assert_eq!(o.stdout, "1\n", "{}", o.stderr);
    let o = ep9(&["--module", "-e", "print(typeof this)"]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "undefined\n");
}

#[test]
fn gc_stress_and_stats() {
    let o = ep9(&[
        "--gc-stress",
        "--gc-stats",
        "-e",
        "var a = []; for (var i = 0; i < 100; i++) a.push({ i }); print(a[99].i)",
    ]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "99\n");
    let n: u64 = o
        .stderr
        .lines()
        .find_map(|l| l.strip_prefix("ep9: gc collections="))
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .expect("a stats line");
    assert!(n >= 100, "only {n} collections");
}

#[test]
fn dispatch_kinds_agree() {
    for d in ["match", "sibling"] {
        let o = ep9(&[
            "--dispatch",
            d,
            "-e",
            "var s = 0; for (var i = 0; i < 1000; i++) s += i; print(s)",
        ]);
        assert_eq!(o.stdout, "499500\n", "{d}: {}", o.stderr);
    }
}

#[test]
fn print_bytecode() {
    let o = ep9(&["--print-bytecode", "-e", "print(1)"]);
    assert_eq!(o.code, Some(0));
    assert!(o.stdout.contains("; ep9 bytecode"), "{}", o.stdout);
    assert!(o.stdout.ends_with("1\n"));
}

#[test]
fn usage_and_io_errors_exit_2() {
    for args in [
        &[][..],
        &["--bogus", "x.js"][..],
        &["-e"][..],
        &["a.js", "b.js"][..],
        &["--gc-stress=0", "-e", "1"][..],
    ] {
        let o = ep9(args);
        assert_eq!(o.code, Some(2), "{args:?}: {}", o.stderr);
        assert!(o.stderr.contains("usage: ep9"), "{args:?}: {}", o.stderr);
    }
    let o = ep9(&["/nonexistent/ep9/file.js"]);
    assert_eq!(o.code, Some(2));
    assert!(o.stderr.contains("cannot read"), "{}", o.stderr);
}

#[test]
fn file_source_names_the_file() {
    let dir = std::env::temp_dir().join(format!("ep9-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("thrower.js");
    std::fs::write(
        &path,
        "print('one');\nfunction f() {\n  throw new Error('boom');\n}\nf();\n",
    )
    .expect("write");
    let o = ep9(&[path.to_str().expect("utf-8 path")]);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(o.code, Some(1));
    assert_eq!(o.stdout, "one\n");
    let want = format!("{}:3:9: Uncaught Error: boom", path.display());
    assert_eq!(o.stderr.lines().next(), Some(want.as_str()), "{}", o.stderr);
    assert!(
        o.stderr
            .contains(&format!("    at f ({}:3:9)", path.display()))
    );
}

/// M4 exit 6 (100k-deep JS recursion gives a RangeError; the process stays alive), the forms
/// that go through a builtin: `call`, `apply`, a bound function, `Reflect`, `new`, an
/// accessor, a Proxy trap, ToPrimitive, a builtin callback, `yield*` and a sort comparator.
/// The pure JS forms are `tests/e2e/recursion/depth_100k.js` (it also runs under
/// `--gc-stress` and against node). Each form recurses toward depth 100000 and must stop at a
/// catchable RangeError with the V8 text (node 26 prints the same lines).
///
/// ```text
/// form                                   per level
/// -------------------------------------  ---------------------------------------------
/// "call", "apply" (packed Array list)    forwarded: a VM frame only, no native frame
/// "call.call" (host receiver),           not forwarded: a native frame per level
/// "apply array-like" (not an Array)
/// the other forms                        a native frame or an allocation per level
/// ```
///
/// The script runs with the default native stack (64 MiB) and with `--stack-size 1` and `4`,
/// so the native stack limit, not only the VM stack limit, is the one that trips for the
/// native forms. The test puts `var MIN = <n>;` in front: each form must pass depth `MIN`
/// (100; 1 for a debug build at 4 MiB and 0 at 1 MiB, where a debug native level is large; see
/// the test). The last line, `depths ...`, gives the depth of each form; the test prints it and
/// does not compare it.
const DEPTH_100K_NATIVE: &str = r#"
    var N = 100000;
    var depth = 0;
    var left = 0;
    var depths = [];
    function report(name, start) {
      depth = 0;
      left = N;
      var r;
      try { start(); r = "no error"; } catch (e) { r = e instanceof RangeError ? e.message : "other: " + e; }
      depths.push(name + "=" + depth);
      print(name, r, depth > MIN, depth < N);
    }
    function viaCall(n) { depth++; return n === 0 ? 0 : viaCall.call(null, n - 1) + 1; }
    var argv = [0];
    function viaApply(n) { depth++; argv[0] = n - 1; return n === 0 ? 0 : viaApply.apply(null, argv) + 1; }
    function viaCallCall(n) { depth++; return n === 0 ? 0 : Function.prototype.call.call(viaCallCall, null, n - 1) + 1; }
    function viaApplyLike(n) { depth++; return n === 0 ? 0 : viaApplyLike.apply(null, { length: 1, 0: n - 1 }) + 1; }
    var bound = function (n) { depth++; return n === 0 ? 0 : bound(n - 1) + 1; }.bind(null);
    function viaReflect(n) { depth++; return n === 0 ? 0 : Reflect.apply(viaReflect, null, [n - 1]) + 1; }
    function Ctor(n) { depth++; if (n > 0) new Ctor(n - 1); }
    function viaConstruct(n) { depth++; if (n > 0) Reflect.construct(viaConstruct, [n - 1]); }
    var getter = {};
    Object.defineProperty(getter, "x", { get: function () { depth++; return left-- === 0 ? 0 : getter.x + 1; } });
    var proxyGet = new Proxy({}, { get: function (t, k) { depth++; return left-- === 0 ? 0 : proxyGet[k] + 1; } });
    var proxyApply = new Proxy(function () {}, { apply: function (t, self, a) { depth++; return a[0] === 0 ? 0 : proxyApply(a[0] - 1) + 1; } });
    var coerce = { valueOf: function () { depth++; return left-- === 0 ? 0 : +coerce + 1; } };
    var str = { toString: function () { depth++; return left-- === 0 ? "" : `${str}`; } };
    var one = [0];
    function each() { depth++; if (left-- > 0) one.forEach(each); }
    function mapper() { depth++; return left-- > 0 ? one.map(mapper) : 0; }
    function* gen(n) { depth++; if (n > 0) yield* gen(n - 1); else yield 0; }
    function sorter() { depth++; if (left-- > 0) [2, 1].sort(sorter); return 0; }
    report("call", function () { viaCall(N); });
    report("apply", function () { viaApply(N); });
    report("call.call", function () { viaCallCall(N); });
    report("apply array-like", function () { viaApplyLike(N); });
    report("bind", function () { bound(N); });
    report("Reflect.apply", function () { viaReflect(N); });
    report("new", function () { new Ctor(N); });
    report("Reflect.construct", function () { viaConstruct(N); });
    report("getter", function () { return getter.x; });
    report("Proxy get", function () { return proxyGet.p; });
    report("Proxy apply", function () { proxyApply(N); });
    report("valueOf", function () { return +coerce; });
    report("toString", function () { return `${str}`; });
    report("forEach", function () { each(); });
    report("map", function () { mapper(); });
    report("yield*", function () { gen(N).next(); });
    report("sort", function () { sorter(); });
    print("alive", viaCall(1000), [3, 1, 2].sort().join());
    print("depths", depths.join(" "));
"#;

#[test]
fn deep_recursion_100k_through_native_frames() {
    let want: String = [
        "call",
        "apply",
        "call.call",
        "apply array-like",
        "bind",
        "Reflect.apply",
        "new",
        "Reflect.construct",
        "getter",
        "Proxy get",
        "Proxy apply",
        "valueOf",
        "toString",
        "forEach",
        "map",
        "yield*",
        "sort",
    ]
    .iter()
    .map(|name| format!("{name} Maximum call stack size exceeded true true\n"))
    .chain(["alive 1000 1,2,3\n".to_owned()])
    .collect();
    let mut failures = Vec::new();
    // Every host runs 1 MiB, Windows debug too. A debug build keeps a native margin of at
    // least 512 KiB from a 1 MiB stack up (`margin_for` in ep9_vm `isolate.rs`, H23 Facts
    // "Native stack margin"), so one debug re-entry level fits below the limit and a deep form
    // gives the RangeError, not an abort (before that floor the margin was 256 KiB and Windows
    // x64 debug aborted with 0xC00000FD here).
    //
    // MIN per run:
    //
    //   build    default   --stack-size 4   --stack-size 1
    //   release  100       100              100
    //   debug    100       1                0
    //
    // Why 0 for debug at 1 MiB: the 512 KiB margin leaves at most 512 KiB for JS, and a debug
    // re-entry level (a Proxy `apply` trap, `call.call`, ...) is about 245 KiB on aarch64 and
    // more on Windows x64. So a native form may stop after only one level (Proxy apply gives
    // depth 1 on arm64 Linux debug). `depth > 0` still checks that the form ran once, and the
    // run must still exit 0 with a RangeError for every form.
    let sizes: &[Option<&str>] = &[None, Some("1"), Some("4")];
    for &stack in sizes {
        let min = match stack {
            Some("1") if cfg!(debug_assertions) => 0,
            Some(_) if cfg!(debug_assertions) => 1,
            _ => 100,
        };
        let script = format!("var MIN = {min};\n{DEPTH_100K_NATIVE}");
        let mut args = Vec::new();
        if let Some(mib) = stack {
            args.extend(["--stack-size", mib]);
        }
        args.extend(["-e", script.as_str()]);
        let o = ep9(&args);
        let (lines, depths) = o
            .stdout
            .rsplit_once("depths ")
            .unwrap_or((o.stdout.as_str(), ""));
        println!(
            "--stack-size {}: MIN {min}, depths {}",
            stack.unwrap_or("default"),
            depths.trim_end()
        );
        if o.code != Some(0) || lines != want {
            failures.push(format!(
                "--stack-size {}: exit {:?}\nstdout:\n{}stderr:\n{}",
                stack.unwrap_or("default"),
                o.code,
                o.stdout,
                o.stderr
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// M4 exit 6, uncaught: a 100k-deep recursion with no handler ends the run with exit 1 and the
/// RangeError report, not a crash.
#[test]
fn deep_recursion_100k_uncaught_exits_1() {
    let o = ep9(&[
        "-e",
        "print('before');\n\
         function down(n) { return n === 0 ? 0 : 1 + down(n - 1); }\n\
         down(100000);\n\
         print('never');",
    ]);
    assert_eq!(o.code, Some(1), "{}", o.stderr);
    assert_eq!(o.stdout, "before\n");
    assert!(
        o.stderr
            .contains("Uncaught RangeError: Maximum call stack size exceeded"),
        "{}",
        o.stderr
    );
    assert!(!o.stderr.contains("panicked"), "{}", o.stderr);
}

// ---- the T1 flags (W1-7): `--tier=baseline`, `--force-tier=baseline`, `--tier-report` ------

/// `ep9 <args>` under a 60 s time guard (G-P): `try_wait` every 20 ms; at the deadline the
/// test kills the child it started and fails. Two threads read stdout and stderr, so a full
/// pipe cannot stop the child.
fn ep9_guarded(args: &[&str]) -> Out {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(args)
        .env_remove("EP9_CLI_FAULT")
        .env_remove("RUST_BACKTRACE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ep9");
    let mut so = child.stdout.take().expect("stdout");
    let mut se = child.stderr.take().expect("stderr");
    let out = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        b
    });
    let err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        b
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(s) = child.try_wait().expect("wait for ep9") {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("time guard: ep9 {args:?} ran past 60 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Out {
        code: status.code(),
        stdout: String::from_utf8_lossy(&out.join().expect("stdout reader")).into_owned(),
        stderr: String::from_utf8_lossy(&err.join().expect("stderr reader")).into_owned(),
    }
}

/// The count `compiled=N` of the report line, if the last stderr line is one.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
fn t1_compiled(stderr: &str) -> Option<u64> {
    let last = stderr.lines().last()?;
    let rest = last.strip_prefix("ep9: t1 compiled=")?;
    rest.split(' ').next()?.parse().ok()
}

/// Done line 1 of W1-7: a JS function runs in T1 code from `ep9` by the flag, and the report
/// line is the last stderr line.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn tier_force_runs_t1_and_reports() {
    let o = ep9_guarded(&[
        "--force-tier=baseline",
        "--tier-report",
        "-e",
        "function f(x) { return x + 1; } let s = 0; for (let i = 0; i < 5; i++) s = f(s); print(s)",
    ]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "5\n");
    let n = t1_compiled(&o.stderr);
    assert!(n.is_some_and(|n| n >= 1), "{n:?}: {}", o.stderr);
}

/// `--tier=baseline`: a hot loop gets T1 code, and the output is that of the run with no flag.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn tier_plain_runs_t1_and_reports() {
    let src = "function f(n) { let s = 0; for (let i = 0; i < n; i++) s += i; return s; }
               let r = 0; for (let k = 0; k < 20; k++) r = (r + f(5000)) | 0; print(r)";
    let plain = ep9_guarded(&["-e", src]);
    assert_eq!(plain.code, Some(0), "{}", plain.stderr);
    let o = ep9_guarded(&["--tier=baseline", "--tier-report", "-e", src]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, plain.stdout);
    let n = t1_compiled(&o.stderr);
    assert!(n.is_some_and(|n| n >= 1), "{n:?}: {}", o.stderr);
}

/// A JS call from T1 code to T1 code takes the direct path in `ep9 --tier=baseline`: a deep
/// recursion of a function with T1 code gives the output of the run with no flag. The stack of
/// 8 MiB holds no native frame per JS call at this depth. Release only (a debug build runs the
/// match loop, so the code has form N); not Windows (form N there).
#[cfg(all(
    feature = "jit",
    not(debug_assertions),
    unix,
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn tier_baseline_depth_is_the_t0_depth() {
    let src = "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); }
               let r = 0;
               for (let k = 0; k < 400; k++) r = (r + d(100)) | 0;
               for (let k = 0; k < 3; k++) {
                 try { r = r + d(50000); } catch (e) { r = e.name + ' ' + k; break; }
               }
               print(r)";
    let plain = ep9_guarded(&["--stack-size", "8", "-e", src]);
    assert_eq!(plain.code, Some(0), "{}", plain.stderr);
    assert_eq!(plain.stdout, "190000\n");
    for flag in ["--tier=baseline", "--force-tier=baseline"] {
        let o = ep9_guarded(&["--stack-size", "8", flag, "--tier-report", "-e", src]);
        assert_eq!(o.code, Some(0), "{flag}: {}", o.stderr);
        assert_eq!(o.stdout, plain.stdout, "{flag}");
        let n = t1_compiled(&o.stderr);
        assert!(n.is_some_and(|n| n >= 1), "{flag}: {n:?}: {}", o.stderr);
    }
}

/// The T1 flag errors are usage errors (exit 2, the usage text), in every build; with no T1
/// flag there is no report line (default OFF).
#[test]
fn tier_flag_usage_errors() {
    for args in [
        &["--force-tier=opt", "-e", "1"][..],
        &["--tier=x", "-e", "1"][..],
        &["--tier-report", "-e", "1"][..],
    ] {
        let o = ep9_guarded(args);
        assert_eq!(o.code, Some(2), "{args:?}: {}", o.stderr);
        assert!(o.stderr.contains("usage: ep9"), "{args:?}: {}", o.stderr);
        assert!(o.stderr.contains("--force-tier"), "{args:?}: {}", o.stderr);
    }
    let o = ep9_guarded(&["-e", "function f(x) { return x; } f(1); f(2); print(3)"]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "3\n");
    assert!(!o.stderr.contains("ep9: t1"), "{}", o.stderr);
}

/// A build with no T1 (the jitless ep9, or a target with no T1) refuses the flag: exit 2, and
/// the message names the jit feature (M-R6: never a silent T0 run).
#[cfg(not(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
)))]
#[test]
fn tier_in_a_build_with_no_t1() {
    for flag in ["--force-tier=baseline", "--tier=baseline"] {
        let o = ep9_guarded(&[flag, "-e", "print(1)"]);
        assert_eq!(o.code, Some(2), "{flag}: {}", o.stderr);
        assert_eq!(o.stdout, "", "{flag}");
        assert!(o.stderr.contains("jit feature"), "{flag}: {}", o.stderr);
    }
}
