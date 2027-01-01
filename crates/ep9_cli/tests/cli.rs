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

/// A1 EVAL-LAZY, the probe of rule R2: an inner function that BytecodeGen does not support
/// throws at the eval when the text compiles eagerly, and at the first call when it compiles
/// lazily. `Function()` is lazy only with `force`. No flag = `LazyEval::DEFAULT`.
#[test]
fn the_default_reaches_eval() {
    use ep9_frontend::LazyEval;

    let probe = "function probe(make) {\n\
        let g; try { g = make() } catch (e) { return 'eager' }\n\
        try { g() } catch (e) { return 'lazy' } return 'no error' }\n\
        const body = 'class C { accessor x = 1 }' + ' '.repeat(65536);\n\
        print(probe(() => { (0, eval)('function g() {' + body + '}'); return g }),\n\
              probe(() => Function(body)));";
    let mut cases = vec![(vec!["-e", probe], LazyEval::DEFAULT)];
    for l in LazyEval::ALL {
        cases.push((vec!["--lazy-eval", l.name(), "-e", probe], l));
    }
    for (args, l) in cases {
        let word = |lazy: bool| if lazy { "lazy" } else { "eager" };
        let want = format!(
            "{} {}\n",
            word(l.eval_mode().is_some()),
            word(l.function_mode().is_some())
        );
        let o = ep9_guarded(&args);
        assert_eq!((o.code, o.stdout), (Some(0), want), "{l:?}: {}", o.stderr);
    }
}

/// `--lazy-files` reaches the script, the module and an imported module: `string-compiles` counts the
/// functions that compiled alone. Each file has 2 functions that are too long to compile with the
/// code around them, and 1 of them runs. No flag = `LazyEval::FILES`.
#[test]
fn the_default_reaches_files() {
    use ep9_frontend::LazyEval;

    let dir = std::env::temp_dir().join(format!("ep9-cli-lazy-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a test directory");
    let pad = "a".repeat(ep9_frontend::MIN_FILE);
    let f = |name: &str| format!("function {name}() {{ return 1; /* {pad} */ }}\n");
    let text = format!("{}{}one();", f("one"), f("two"));
    let write = |name: &str, text: String| {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("a file");
        path.to_str().expect("a UTF-8 path").to_owned()
    };
    let script = write("script.js", text.clone());
    write("imported.mjs", text.clone());
    let module = write("module.mjs", format!("import './imported.mjs'; {text}"));
    let mut cases = vec![(None, LazyEval::FILES)];
    cases.extend(LazyEval::ALL.map(|l| (Some(l.name()), l)));
    for (flag, l) in cases {
        let compiles = |flags: &[&str], file: &str| {
            let mut args = vec!["--load-stats"];
            args.extend(flag.iter().flat_map(|l| ["--lazy-files", l]));
            args.extend(flags);
            args.push(file);
            let o = ep9(&args);
            assert_eq!(o.code, Some(0), "{args:?}: {}", o.stderr);
            let mut lines = o.stderr.lines();
            let line = lines.find_map(|l| l.strip_prefix("load-stats: string-compiles "));
            line.expect("the count").to_owned()
        };
        let (one, both) = if l == LazyEval::Off {
            ("0", "0")
        } else {
            ("1", "2")
        };
        assert_eq!(compiles(&[], &script), one, "{l:?}");
        assert_eq!(compiles(&["--module"], &module), both, "{l:?}");
        // These need the whole unit, or have no lazy form.
        for flags in [
            &["--strict"][..],
            &["--lazy-eval=off"],
            &["--print-bytecode"],
        ] {
            assert_eq!(compiles(flags, &script), "0", "{l:?} {flags:?}");
        }
        // The text of `-e` is 1 string compile, and has no lazy form.
        let short = "function one() { return 1; } /*".to_owned() + &"-".repeat(200) + "*/ one();";
        assert_eq!(compiles(&["-e"], &short), "1", "{l:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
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

/// Runs ep9 with `args` under a 120 s deadline: past it the test kills its own child and
/// fails.
fn ep9_deadline(args: &[&str]) -> Out {
    use std::io::Read as _;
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
    let read = |mut r: Box<dyn std::io::Read + Send>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let out = read(Box::new(child.stdout.take().expect("stdout")));
    let err = read(Box::new(child.stderr.take().expect("stderr")));
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut status = None;
    // At most 12,000 polls of 10 ms (120 s), and the deadline.
    for _ in 0..12_000 {
        status = child.try_wait().expect("wait for ep9");
        if status.is_some() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        panic!("ep9 {args:?} did not end in 120 s: killed");
    };
    Out {
        code: status.code(),
        stdout: out.join().expect("the stdout reader"),
        stderr: err.join().expect("the stderr reader"),
    }
}

/// The keys of a `kind=minor` or `kind=major` line of `--gc-stats=phases`, in order.
const PHASE_KEYS: [&str; 11] = [
    "gcs",
    "pause_ns",
    "max_pause_ns",
    "pre_ns",
    "roots_ns",
    "mark_ns",
    "weak_ns",
    "sweep_ns",
    "young_bytes",
    "marked_bytes",
    "promoted_bytes",
];

/// The values of an `ep9: gc-phase v=1 kind=<kind>` line: the fields are `key=value`, one space
/// apart, with the keys `keys` in order, and every value is a decimal u64 (rule 1 of the form).
fn phase_fields(line: &str, kind: &str, keys: &[&str]) -> Vec<u64> {
    let head = format!("ep9: gc-phase v=1 kind={kind} ");
    let rest = line
        .strip_prefix(head.as_str())
        .unwrap_or_else(|| panic!("not a {kind} line: {line:?}"));
    let fields: Vec<&str> = rest.split(' ').collect();
    assert_eq!(fields.len(), keys.len(), "{line:?}");
    fields
        .iter()
        .zip(keys)
        .map(|(f, k)| {
            let v = f
                .strip_prefix(k)
                .and_then(|r| r.strip_prefix('='))
                .unwrap_or_else(|| panic!("no field {k} in {line:?}"));
            assert!(
                !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()),
                "{line:?}"
            );
            v.parse()
                .unwrap_or_else(|_| panic!("{k} is not a u64: {line:?}"))
        })
        .collect()
}

/// The 4 stderr lines of a `--gc-stats=phases` run that exited 0: the counts line, then the 3
/// phase lines, checked against the rules of the form (ep9_heap phase.rs): 1, the form; 2, the
/// GC counts agree; 3, one clock: each kind's phase times add up to its pauses exactly, and
/// with 2 or more GCs the longest pause is below the sum; 4, a major GC promotes nothing.
/// Returns `collections` and the values of the minor and the major line.
fn phase_lines(o: &Out) -> (u64, Vec<u64>, Vec<u64>) {
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    let lines: Vec<&str> = o.stderr.lines().collect();
    assert_eq!(lines.len(), 4, "{}", o.stderr);
    let collections: u64 = lines[0]
        .strip_prefix("ep9: gc collections=")
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("the counts line first: {}", o.stderr));
    let phase_lines = lines
        .iter()
        .filter(|l| l.starts_with("ep9: gc-phase v=1 "))
        .count();
    assert_eq!(phase_lines, 3, "{}", o.stderr);
    let minor = phase_fields(lines[1], "minor", &PHASE_KEYS);
    let major = phase_fields(lines[2], "major", &PHASE_KEYS);
    phase_fields(lines[3], "lazy", &["sweep_ns", "pages"]);
    assert_eq!(minor[0] + major[0], collections, "{}", o.stderr);
    for k in [&minor, &major] {
        assert_eq!(k[3..8].iter().sum::<u64>(), k[1], "{}", o.stderr);
        assert!(k[2] <= k[1], "{}", o.stderr);
        if k[0] >= 2 {
            assert!(k[2] < k[1], "each GC takes time: {}", o.stderr);
        }
    }
    assert_eq!(major[10], 0, "{}", o.stderr);
    (collections, minor, major)
}

/// With 5 or more minor GCs, each phase of them took time (a phase whose clock step is lost
/// reads 0).
fn each_minor_phase_took_time(minor: &[u64], stderr: &str) {
    if minor[0] >= 5 {
        for (key, ns) in PHASE_KEYS[3..8].iter().zip(&minor[3..8]) {
            assert!(*ns > 0, "minor {key} is 0: {stderr}");
        }
    }
}

/// C2: `--gc-stats=phases` prints the counts line, then the 3 phase lines, and the form rules
/// hold: the counts agree, each kind's phase sum is its pauses, the longest pause is within
/// them, a major GC promotes nothing.
#[test]
fn gc_stats_phases_prints_the_phase_lines() {
    let o = ep9_deadline(&[
        "--gc-stats=phases",
        "-e",
        "var a = []; for (var i = 0; i < 300000; i++) { a.push({ i: i, s: 'x' + i }); \
         if (a.length > 2000) a = []; } gc(); print(a.length)",
    ]);
    let (collections, minor, major) = phase_lines(&o);
    assert_eq!(o.stdout, "1851\n");
    assert!(collections >= 2, "{}", o.stderr);
    assert!(major[0] >= 1, "gc() is a major GC: {}", o.stderr);
    each_minor_phase_took_time(&minor, &o.stderr);
}

/// C5: the switch on under GC stress (a GC before every allocation, the verify after each
/// GC): the form rules hold, and each phase of the many minor GCs took time.
#[test]
fn gc_stats_phases_under_gc_stress() {
    let o = ep9_deadline(&[
        "--gc-stress",
        "--gc-stats=phases",
        "-e",
        "var a = []; for (var i = 0; i < 100; i++) a.push({ i }); print(a[99].i)",
    ]);
    let (collections, minor, _) = phase_lines(&o);
    assert_eq!(o.stdout, "99\n");
    assert!(collections >= 100, "only {collections} collections");
    assert!(
        minor[0] >= 50,
        "S1 GC stress: most GCs are minor: {}",
        o.stderr
    );
    each_minor_phase_took_time(&minor, &o.stderr);
}

/// C3: `--gc-stats` alone prints the counts line only.
#[test]
fn gc_stats_has_no_phase_lines() {
    let o = ep9_deadline(&["--gc-stats", "-e", "gc(); print(1)"]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "1\n");
    let lines: Vec<&str> = o.stderr.lines().collect();
    assert_eq!(lines.len(), 1, "{}", o.stderr);
    assert!(lines[0].starts_with("ep9: gc collections="), "{}", o.stderr);
    assert!(!o.stderr.contains("gc-phase"), "{}", o.stderr);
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

/// Functions of an eval text that compile at their first call (`--lazy-eval force`) run in T1
/// code: calls from T1 code to a function that is compiled then, to one that is compiled already,
/// and from it to a function inside it. The output is that of the eager run.
/// The sampled tier leaves a function of calls in T0 in form N (`ep9_tier/src/choose.rs`), so `mix`,
/// which makes no call, gets its code there.
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn tier_runs_functions_of_a_lazy_eval_text() {
    let src = "(0, eval)(`
                 function make(k) { return function add(n) { function twice(v) { return v * 2 } return twice(n) + k } }
                 function Point(x) { this.x = x }
                 Point.prototype.sum = function (o) { return this.x + o.x };
                 function hot(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + make(i)(i)) | 0; return s }
                 function mix(n) { let s = 0; for (let i = 0; i < n; i++) s = (s ^ i) & 1023; return s }
               `);
               let r = 0;
               for (let i = 0; i < 300; i++) r = (r + hot(20) + new Point(i).sum(new Point(1))) | 0;
               for (let i = 0; i < 20; i++) mix(5000);
               print(r, make(1)(2))";
    let eager = ep9_guarded(&["--lazy-eval", "off", "-e", src]);
    assert_eq!(eager.code, Some(0), "{}", eager.stderr);
    assert_eq!(eager.stdout, "216150 5\n");
    for flag in ["--tier=baseline", "--force-tier=baseline"] {
        let o = ep9_guarded(&["--lazy-eval", "force", flag, "--tier-report", "-e", src]);
        assert_eq!(o.code, Some(0), "{flag}: {}", o.stderr);
        assert_eq!(o.stdout, eager.stdout, "{flag}");
        let n = t1_compiled(&o.stderr);
        assert!(n.is_some_and(|n| n >= 1), "{flag}: {n:?}: {}", o.stderr);
    }
}

/// A hot function gets T1 code whatever form its calls have, also with a caller that polls at its
/// loop only: the call that takes the last budget unit is a sample of the function. (The loop of the script can
/// get code too, but a small one: the largest text is that of `F`.)
#[cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]
#[test]
fn tier_samples_the_callee_of_each_call_form() {
    // So much work gives `F` its code at its second sample (`choose.rs`, EARLY).
    let rounds = "x = (x ^ (x >> 3) ^ (x << 2)) & 65535; ".repeat(60);
    for call in [
        "F(i, 1)",
        "F.call(null, i)",
        "F.apply(null, A)",
        "F(...A)",
        "new F(i, 1).v",
        "new F(...A).v",
    ] {
        let src = format!(
            "function F(x) {{ {rounds} if (new.target) this.v = x; return x; }}
             const A = [3, 4]; let r = 0;
             for (let i = 0; i < 60000; i++) r = (r + {call}) | 0;
             print(r)"
        );
        let plain = ep9_guarded(&["-e", &src]);
        assert_eq!(plain.code, Some(0), "{call}: {}", plain.stderr);
        let o = ep9_guarded(&["--tier=baseline", "--tier-report", "-e", &src]);
        assert_eq!(o.code, Some(0), "{call}: {}", o.stderr);
        assert_eq!(o.stdout, plain.stdout, "{call}");
        let largest = o.stderr.split_once("largest=").map(|(_, n)| n);
        let largest = largest.and_then(|n| n.lines().next()?.parse::<u32>().ok());
        assert!(largest.is_some_and(|n| n > 10_000), "{call}: {}", o.stderr);
    }
}

/// A JS call from T1 code to T1 code takes the direct path in `ep9 --tier=baseline`: a deep
/// recursion of a function with T1 code gives the output of the run with no flag. The stack of
/// 8 MiB holds no native frame per JS call at this depth. Release only (a debug build runs the
/// match loop, so the code has form N).
#[cfg(all(
    feature = "jit",
    not(debug_assertions),
    any(unix, windows),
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

/// `f.call` and `f.apply` in T1 code count as direct calls of `f` at both of its samples: the call that
/// takes the last unit, and the poll at a call of its own. So a small `f` gets its code, as with a plain
/// call, and then the function that it calls. Release only: as above.
#[cfg(all(
    feature = "jit",
    not(debug_assertions),
    any(unix, windows),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn tier_counts_a_forwarded_call_as_a_direct_one() {
    // The loop needs a gain of its own.
    let work = "s = (s ^ (s << 3) ^ (s >> 2)) & 1023; ".repeat(4);
    for call in ["f(s ^ i)", "f.call(null, s ^ i)", "f.apply(null, [s ^ i])"] {
        let src = format!(
            "function leaf(a) {{ return a ^ 3; }}
             function f(x) {{ return leaf(x) + 1 | 0; }}
             function loop(n) {{ let s = 0; for (let i = 0; i < n; i++) {{ {work} s = {call}; }} return s; }}
             let r = 0; for (let k = 0; k < 200; k++) r = (r + loop(5000)) | 0;
             print(r)"
        );
        let o = ep9_guarded(&["--tier=baseline", "--tier-report", "-e", &src]);
        assert_eq!(o.code, Some(0), "{call}: {}", o.stderr);
        assert_eq!(o.stdout, ep9_guarded(&["-e", &src]).stdout, "{call}");
        assert_eq!(t1_compiled(&o.stderr), Some(3), "{call}: {}", o.stderr);
    }
}

/// A builtin that T1 code runs in place through `f.call`, `f.apply` or a bound function may allocate. The GC
/// must see the frame that makes the call, although nothing in this frame allocated before: only its registers
/// hold `q`. Release only: as above.
#[cfg(all(
    feature = "jit",
    not(debug_assertions),
    any(unix, windows),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn tier_a_forwarded_builtin_shows_its_frame_to_the_gc() {
    let src = "var m = new Map([[1, 'one']]), values = m.values, bound = values.bind(m), none = [];
        function byCall(o) { var q = o.v; o.v = null; var it = values.call(m); var y = { w: 'y' }, z = { w: 'z' }; return q.w; }
        function byApply(o) { var q = o.v; o.v = null; var it = values.apply(m, none); var y = { w: 'y' }, z = { w: 'z' }; return q.w; }
        function byBound(o) { var q = o.v; o.v = null; var it = bound(); var y = { w: 'y' }, z = { w: 'z' }; return q.w; }
        var good = 0;
        for (var i = 0; i < 400; i++) { var o = { v: { w: 'w' + i } }; if (RUN(o) === 'w' + i) good++; }
        print(good)";
    for run in ["byCall", "byApply", "byBound"] {
        let src = src.replace("RUN", run);
        let o = ep9_guarded(&["--force-tier=baseline", "--gc-stress=1", "-e", &src]);
        assert_eq!(o.code, Some(0), "{run}: {}", o.stderr);
        assert_eq!(o.stdout, "400\n", "{run}");
    }
}

/// The tier flag errors are usage errors (exit 2, the usage text), in every build. With no flag
/// (default OFF) and with `--tier=interpreter` the program runs and there is no report line, also in
/// a build with no T1.
#[test]
fn tier_flag_usage_errors() {
    for args in [
        &["--force-tier=opt", "-e", "1"][..],
        &["--tier=x", "-e", "1"][..],
        &["--tier-report", "-e", "1"][..],
        &["--tier=interpreter", "--tier-report", "-e", "1"][..],
        &["--tier=interpreter", "--force-tier=baseline", "-e", "1"][..],
    ] {
        let o = ep9_guarded(args);
        assert_eq!(o.code, Some(2), "{args:?}: {}", o.stderr);
        assert!(o.stderr.contains("usage: ep9"), "{args:?}: {}", o.stderr);
        assert!(o.stderr.contains("--force-tier"), "{args:?}: {}", o.stderr);
    }
    let src = "function f(x) { return x; } f(1); f(2); print(3)";
    for args in [&["-e", src][..], &["--tier=interpreter", "-e", src][..]] {
        let o = ep9_guarded(args);
        assert_eq!(o.code, Some(0), "{args:?}: {}", o.stderr);
        assert_eq!(o.stdout, "3\n", "{args:?}");
        assert!(!o.stderr.contains("ep9: t1"), "{args:?}: {}", o.stderr);
    }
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

/// The `--stack-size` help: a RegExp needs 2 MiB or more. RX1 keeps a fixed amount of native
/// stack free above the limit for each compile (1 MiB in release and debug; H27), so at
/// `--stack-size 1` every compile is a RangeError; at 2 the compile and the match run.
#[test]
fn a_regexp_runs_at_stack_size_2() {
    let o = ep9(&[
        "--stack-size",
        "2",
        "-e",
        "var r = /a+(b|c)*/g;\n\
         print(typeof r, r.test('aab'), 'xaacb'.replace(/a+(b|c)*/, '-'));\n\
         print(new RegExp('d+').test('dd'));",
    ]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(o.stdout, "object true x-\ntrue\n");
}

/// The zone name of `Date.prototype.toString` and `toTimeString`, in winter and in summer. The texts
/// are those of node 24.
#[cfg(unix)]
#[test]
fn a_date_string_names_the_time_zone() {
    let rows = [
        (
            "UTC",
            "Mon Jan 15 2024 00:00:00 GMT+0000 (Coordinated Universal Time)",
            "12:00:00 GMT+0000 (Coordinated Universal Time)",
        ),
        (
            "Europe/Berlin",
            "Mon Jan 15 2024 01:00:00 GMT+0100 (Central European Standard Time)",
            "14:00:00 GMT+0200 (Central European Summer Time)",
        ),
        (
            "America/New_York",
            "Sun Jan 14 2024 19:00:00 GMT-0500 (Eastern Standard Time)",
            "08:00:00 GMT-0400 (Eastern Daylight Time)",
        ),
        (
            "Asia/Kolkata",
            "Mon Jan 15 2024 05:30:00 GMT+0530 (India Standard Time)",
            "17:30:00 GMT+0530 (India Standard Time)",
        ),
        (
            "Europe/London",
            "Mon Jan 15 2024 00:00:00 GMT+0000 (Greenwich Mean Time)",
            "13:00:00 GMT+0100 (British Summer Time)",
        ),
        (
            "Australia/Lord_Howe",
            "Mon Jan 15 2024 11:00:00 GMT+1100 (Lord Howe Daylight Time)",
            "22:30:00 GMT+1030 (Lord Howe Standard Time)",
        ),
    ];
    for (zone, winter, summer) in rows {
        let o = ep9_env(
            &[
                "-e",
                "print(String(new Date(1705276800000))); print(new Date(1721044800000).toTimeString());",
            ],
            &[("TZ", zone)],
        );
        assert_eq!(o.code, Some(0), "{}", o.stderr);
        assert_eq!(o.stdout, format!("{winter}\n{summer}\n"), "{zone}");
    }
}

/// A TypeError names the expression of its place in the source: a plain callee in a text of each
/// length, another one if the text of the function is short. A long text is not parsed again for
/// that: the message then shows the value, and the throw stays cheap.
#[test]
fn a_type_error_names_the_expression() {
    let o = ep9(&[
        "-e",
        "function text(f) { try { f(); } catch (e) { return e.message; } }\n\
         var o = { a: {} }, long = ' '.repeat(1 << 20);\n\
         var made = (code) => new Function('o', code).bind(null, o);\n\
         print(text(() => o.a.b()));\n\
         print(text(made('o.a.b(); ' + long)));\n\
         print(text(made('o.a[\"b\"](); ')));\n\
         print(text(made('o.a[\"b\"](); ' + long)));\n\
         print(text(made(long + 'var [x] = o.a;')));\n\
         var n = 0;\n\
         for (var i = 0; i < 20000; i++) try { o.a.b(); } catch (e) { n += e.message.length; }\n\
         for (var i = 0; i < 2000; i++) n += text(made('o.a.b' + i + '()')).length;\n\
         print(n);",
    ]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    assert_eq!(
        o.stdout,
        "o.a.b is not a function\n\
         o.a.b is not a function\n\
         o.a.b is not a function\n\
         undefined is not a function\n\
         object is not iterable (cannot read property Symbol(Symbol.iterator))\n\
         512890\n"
    );
}

/// Very long arrays with an element, or with an index key on a prototype: the separators alone are
/// past the string length limit. No test against node: it reads the 4 billion holes one by one.
#[test]
fn the_text_of_a_long_array_with_elements() {
    let o = ep9(&[
        "-e",
        "var a = []; a.length = 2 ** 32 - 1; a[7] = 'x'; a[2 ** 32 - 2] = 'y';\n\
         var text = (f) => { try { print(f()); } catch (e) { print(String(e)); } };\n\
         text(() => a.join());\n\
         text(() => a.join(''));\n\
         text(() => a.toLocaleString());\n\
         Array.prototype[400] = 'P';\n\
         text(() => a.join());\n\
         text(() => a.join(''));\n\
         text(() => a.toLocaleString());\n\
         Object.setPrototypeOf(a, new Proxy([], { get: (t, k) => t[k] }));\n\
         a.length = 300;\n\
         text(() => Array.prototype.join.call(a, ''));",
    ]);
    assert_eq!(o.code, Some(0), "{}", o.stderr);
    let limit = "RangeError: Invalid string length\n";
    assert_eq!(
        o.stdout,
        format!("{limit}xy\n{limit}{limit}xPy\n{limit}x\n")
    );
}
