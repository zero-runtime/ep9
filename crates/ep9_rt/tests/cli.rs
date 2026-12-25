//! The `ep9rt` binary (lane L5 design 12.1): T1.2 (f) timers with closures under GC stress,
//! T1.2 (g) the keep table as untrusted data, T1.7 the startup trace, the exit statuses of the
//! command line, and `util.debuglog` with NODE_DEBUG set. Each test runs the built binary; env
//! vars are set only by `Command::env`.

use std::process::Command;

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn ep9rt(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
    cmd.args(args)
        .env_remove("EP9_RT_TRACE")
        .env_remove("EP9_RT_FAULT");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run ep9rt");
    Output {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The program of T1.2 (f): `n` timers, each with a closure or arguments that only the keep
/// table holds; every third one is cleared at once; every tenth index also sets an immediate;
/// one interval runs 5 times. The last callback prints the count and the sum; a timer that runs
/// after its clear changes the `end` line (it is due before the `end` timer).
fn many_timers(n: u32) -> (String, String) {
    let src = format!(
        "const N = {n};\n\
         let runs = 0, sum = 0, bad = 0, expect = 0;\n\
         function done(v) {{\n\
           runs++; sum += v;\n\
           if (runs === expect) {{ print('done', runs, sum, bad); setTimeout(() => print('end', runs), 20); }}\n\
         }}\n\
         for (let i = 0; i < N; i++) {{\n\
           const box = {{ i, s: 'v' + i }};\n\
           let id;\n\
           if (i % 2 === 0) {{\n\
             id = setTimeout(() => {{ if (box.s !== 'v' + box.i) bad++; done(box.i); }}, 1 + (i % 7));\n\
           }} else {{\n\
             id = setTimeout((b, j) => {{ if (b.s !== 'v' + j || b.i !== j) bad++; done(j); }}, 1 + (i % 5), box, i);\n\
           }}\n\
           if (i % 3 === 2) clearTimeout(id); else expect++;\n\
           if (i % 10 === 0) {{ setImmediate((b) => done(b.i * 2), box); expect++; }}\n\
         }}\n\
         let left = 5;\n\
         const iv = setInterval(() => {{ done(1000000); if (--left === 0) clearInterval(iv); }}, 2);\n\
         expect += 5;\n"
    );
    let (mut runs, mut sum) = (0u64, 0u64);
    for i in 0..u64::from(n) {
        if i % 3 != 2 {
            runs += 1;
            sum += i;
        }
        if i.is_multiple_of(10) {
            runs += 1;
            sum += 2 * i;
        }
    }
    runs += 5;
    sum += 5 * 1_000_000;
    (src, format!("done {runs} {sum} 0\nend {runs}\n"))
}

#[test]
fn f_timers_with_closures_survive_gc_stress() {
    // G (plan R6): a collection before every allocation with the heap verifier is slow in a debug
    // build, so debug runs fewer timers and collects less often. Both profiles must pass.
    let (n, stress) = if cfg!(debug_assertions) {
        (1_000, "--gc-stress=10")
    } else {
        (10_000, "--gc-stress=25")
    };
    let (src, want) = many_timers(n);
    for args in [&["-e", src.as_str()][..], &[stress, "-e", src.as_str()]] {
        let out = ep9rt(args, &[]);
        assert_eq!(
            (out.code, out.stdout.as_str()),
            (Some(0), want.as_str()),
            "{:?}\nstderr:\n{}",
            &args[..args.len() - 1],
            out.stderr
        );
    }
}

#[test]
fn g_a_bad_keep_table_is_a_type_error_not_a_crash() {
    const K: &str = "const K = globalThis[Symbol.for('ep9.rt')];\n";
    let programs = [
        "K.ticks = 1;",
        "K.ticks = [42];",
        "K.ticks = [[42]];",
        "setTimeout(() => print('never'), 1);\nK.cb = null;",
        "const id = setTimeout(() => print('never'), 1);\nK.cb[id] = 'x';",
        "const id = setTimeout(() => print('never'), 1);\ndelete K.cb[id];",
        "K.ticks.push([print, 'never']);\nObject.freeze(K.ticks);",
        // A cheap sparse list: a copy of 2^32 - 1 entries would end in an abort or an OOM kill.
        "K.ticks.push([print, 'never']);\nK.ticks.length = 2 ** 32 - 1;",
    ];
    for p in programs {
        let src = format!("{K}{p}");
        for args in [
            &["-e", src.as_str()][..],
            &["--gc-stress", "-e", src.as_str()],
        ] {
            let out = ep9rt(args, &[]);
            // 70 is a panic (the hook), None a signal: both fail.
            assert_eq!(out.code, Some(1), "{p}\nstderr:\n{}", out.stderr);
            // The frozen list gives the TypeError of the `length` write; the rest give the
            // "ep9_rt keep table: ..." ones.
            assert!(
                out.stderr.contains("Uncaught TypeError"),
                "{p}\nstderr:\n{}",
                out.stderr
            );
            assert!(
                !out.stdout.contains("never"),
                "{p}\nstdout:\n{}",
                out.stdout
            );
        }
    }
}

#[test]
fn t1_7_the_startup_trace_has_every_phase() {
    let out = ep9rt(&["-e", "0"], &[("EP9_RT_TRACE", "startup")]);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (Some(0), ""),
        "{}",
        out.stderr
    );
    let phases: Vec<&str> = out
        .stderr
        .lines()
        .map(|l| {
            let rest = l.strip_prefix("ep9rt-trace: ").expect("a trace line");
            let (phase, ns) = rest
                .strip_suffix(" ns")
                .and_then(|r| r.rsplit_once(' '))
                .expect("<phase> <n> ns");
            ns.parse::<u128>().expect("a number of ns");
            phase
        })
        .collect();
    assert_eq!(
        phases,
        [
            "args",
            "thread start",
            "isolate",
            "bootstrap",
            "compile",
            "run",
            "loop",
            "exit"
        ]
    );
    // No trace without the env var.
    let out = ep9rt(&["-e", "0"], &[]);
    assert_eq!((out.code, out.stderr.as_str()), (Some(0), ""));
}

#[test]
fn exit_statuses_of_the_command_line() {
    let out = ep9rt(&["-e", "print('hi', 1 + 1)"], &[]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), "hi 2\n"));
    let out = ep9rt(&["-e", "throw new Error('boom')"], &[]);
    assert_eq!(out.code, Some(1), "{}", out.stderr);
    assert!(
        out.stderr.contains("Uncaught Error: boom"),
        "{}",
        out.stderr
    );
    let out = ep9rt(&["-e", "let"], &[]);
    assert_eq!(out.code, Some(1), "{}", out.stderr);
    let out = ep9rt(&["--module", "-e", "await 0; print(typeof require)"], &[]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), "undefined\n"));
    // -e is node's form (stage 2): the CommonJS names; --script is a plain classic script.
    let out = ep9rt(
        &[
            "-e",
            "print(typeof require, typeof module, __filename, __dirname)",
        ],
        &[],
    );
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (Some(0), "function object [eval] .\n"),
        "{}",
        out.stderr
    );
    let out = ep9rt(&["--script", "-e", "print(typeof require)"], &[]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), "undefined\n"));
    // Stage 3: -e code with ES module syntax runs as a module (node's detection), and
    // process.argv has the arguments after the code. `path.sep` is node's of the platform.
    let out = ep9rt(
        &[
            "-e",
            "import path from 'node:path'; print(path.sep, typeof require)",
        ],
        &[],
    );
    let sep = if cfg!(windows) { "\\" } else { "/" };
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (Some(0), format!("{sep} undefined\n").as_str()),
        "{}",
        out.stderr
    );
    let out = ep9rt(
        &[
            "-e",
            "print(process.argv.length, process.argv.slice(1).join(','))",
            "x",
            "y",
        ],
        &[],
    );
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), "3 x,y\n"));
    let out = ep9rt(&["-e", "process.exitCode = 42"], &[]);
    assert_eq!(out.code, Some(42), "{}", out.stderr);
    // Usage and I/O errors.
    for args in [
        &[][..],
        &["--nope"],
        &["-e"],
        &["--gc-stress=0", "-e", "0"],
        &["--lazy-eval"],
        &["--lazy-eval", "yes", "-e", "0"],
        &["--lazy-eval=", "-e", "0"],
        &["--lazy-files"],
        &["--lazy-files", "yes", "-e", "0"],
        &["--lazy-files=", "-e", "0"],
        &["--module", "--script", "-e", "0"],
        // ep9rt has no unit loader (`ep9 run` has one).
        &["--unit-dir", "u", "-e", "0"],
        &["--unit-dir=u", "-e", "0"],
    ] {
        let out = ep9rt(args, &[]);
        assert_eq!(out.code, Some(2), "{args:?}: {}", out.stderr);
        assert!(
            out.stderr.starts_with("ep9rt: "),
            "{args:?}: {}",
            out.stderr
        );
    }
    let out = ep9rt(&["no-such-file-for-ep9rt.js"], &[]);
    assert_eq!(out.code, Some(2), "{}", out.stderr);
    let out = ep9rt(&["--help"], &[]);
    assert_eq!(out.code, Some(0));
    assert!(out.stdout.starts_with("usage: ep9rt"), "{}", out.stdout);
    let default = format!(
        "Function() bodies); default: {}\n  --lazy-files ",
        ep9_frontend::LazyEval::DEFAULT.name()
    );
    assert!(out.stdout.contains(&default), "{}", out.stdout);
    let files = format!(
        "off with --lazy-eval off;\n                       default: {}\n",
        ep9_frontend::LazyEval::FILES.name()
    );
    assert!(out.stdout.contains(&files), "{}", out.stdout);
    // A panic on the isolate thread: the hook, status 70, in the unwind and the abort form.
    let out = ep9rt(&["-e", "print(1)"], &[("EP9_RT_FAULT", "panic")]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(70), ""));
    assert!(
        out.stderr.starts_with(
            "ep9rt: internal error: injected panic (EP9_RT_FAULT=panic) (this is an ep9 bug)\n"
        ),
        "{}",
        out.stderr
    );
}

/// A1 EVAL-LAZY, the probe of rule R2: an inner function that BytecodeGen does not support
/// throws at the eval when the text compiles eagerly, and at the first call when it compiles
/// lazily. `Function()` is lazy only with `force`. No flag = `LazyEval::DEFAULT`. Each child is
/// killed after 120 s.
#[test]
fn the_default_reaches_eval() {
    use ep9_frontend::LazyEval;

    let probe = "function probe(make) {\n\
        let g; try { g = make() } catch (e) { return 'eager' }\n\
        try { g() } catch (e) { return 'lazy' } return 'no error' }\n\
        const body = 'class C { accessor x = 1 }' + ' '.repeat(65536);\n\
        print(probe(() => { (0, eval)('function g() {' + body + '}'); return g }),\n\
              probe(() => Function(body)));";
    let mut cases = vec![(None, LazyEval::DEFAULT)];
    cases.extend(LazyEval::ALL.map(|l| (Some(format!("--lazy-eval={}", l.name())), l)));
    for (flag, l) in cases {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
            .args(&flag)
            .args(["-e", probe])
            .env_remove("EP9_RT_TRACE")
            .env_remove("EP9_RT_FAULT")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("run ep9rt");
        let start = std::time::Instant::now();
        while child.try_wait().expect("wait for ep9rt").is_none() {
            if start.elapsed().as_secs() >= 120 {
                let _ = child.kill();
                let _ = child.wait();
                panic!("ep9rt {flag:?} did not end in 120 s");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let out = child.wait_with_output().expect("the output of ep9rt");
        let word = |lazy: bool| if lazy { "lazy" } else { "eager" };
        let want = format!(
            "{} {}\n",
            word(l.eval_mode().is_some()),
            word(l.function_mode().is_some())
        );
        assert_eq!(
            (out.status.code(), String::from_utf8_lossy(&out.stdout)),
            (Some(0), want.into()),
            "{flag:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Which files compile only the functions that run: `string-compiles` of `--load-stats` counts the
/// functions that compiled alone. Each file has 3 functions that are too long to compile with the
/// code around them, and 2 of them run.
#[test]
fn lazy_files_reach_scripts_and_modules() {
    let dir = std::env::temp_dir().join(format!("ep9-rt-lazy-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a test directory");
    let long = "a".repeat(200);
    let text = |blanks: usize| {
        let f = |name: &str, body: &str| format!("function {name}() {{ {body}; /* {long} */ }}\n");
        let functions = [
            f("one", "return two()"),
            f("two", "return 2"),
            f("three", &format!("one(){}", " ".repeat(blanks))),
        ];
        format!("{}print(one(), one());", functions.concat())
    };
    let small = dir.join("small.js");
    std::fs::write(&small, text(0)).expect("small.js");
    let large = dir.join("large.js");
    std::fs::write(&large, text(ep9_frontend::MIN_FILE)).expect("large.js");
    let compiles = |flags: &[&str], file: &std::path::Path| {
        let mut args = vec!["--load-stats"];
        args.extend(flags);
        args.push(file.to_str().expect("a UTF-8 path"));
        let out = ep9rt(&args, &[]);
        assert_eq!(
            (out.code, out.stdout.as_str()),
            (Some(0), "2 2\n"),
            "{}",
            out.stderr
        );
        let line = out
            .stderr
            .lines()
            .find_map(|l| l.strip_prefix("load-stats: string-compiles "));
        line.expect("the count").to_owned()
    };
    let (off, on, force) = ("--lazy-files=off", "--lazy-files=on", "--lazy-files=force");
    let default = match ep9_frontend::LazyEval::FILES {
        ep9_frontend::LazyEval::Off => ("0", "0"),
        ep9_frontend::LazyEval::On => ("0", "2"),
        ep9_frontend::LazyEval::Force => ("2", "2"),
    };
    for script in [&[][..], &["--script"], &["--module"]] {
        for (flags, of_small, of_large) in [
            (&[][..], default.0, default.1),
            (&[off], "0", "0"),
            (&[on], "0", "2"),
            (&[force], "2", "2"),
            // Only the lazy hooks compile a stub.
            (&["--lazy-eval=off", force], "0", "0"),
        ] {
            let flags = [script, flags].concat();
            assert_eq!(compiles(&flags, &small), of_small, "{flags:?}");
            assert_eq!(compiles(&flags, &large), of_large, "{flags:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_stats_prints_one_block_for_a_run_with_one_turn() {
    let out = ep9rt(&["--load-stats", "-e", "print(eval('1 + 1'))"], &[]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), "2\n"));
    let lines: Vec<&str> = out.stderr.lines().collect();
    assert_eq!(lines.len(), 4, "{}", out.stderr);
    assert_eq!(
        lines[..2],
        ["load-stats: compiles 0", "load-stats: string-compiles 2"]
    );
    assert!(
        lines[2].starts_with("load-stats: host-compiles "),
        "{}",
        out.stderr
    );
    assert_eq!(lines[3], "load-stats: units 0");
    // A run that ends with an error has its block too.
    let out = ep9rt(&["--load-stats", "-e", "throw 1"], &[]);
    assert_eq!(out.code, Some(1));
    let block = "load-stats: compiles 0\nload-stats: string-compiles 1\n";
    assert!(out.stderr.contains(block), "{}", out.stderr);
}

#[test]
fn a_file_entry_and_its_arguments() {
    let dir = std::env::temp_dir().join(format!("ep9-rt-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a test directory");
    let script = dir.join("s.js");
    std::fs::write(&script, "print('script', typeof setTimeout);\n").expect("s.js");
    let module = dir.join("m.js");
    std::fs::write(&module, "import './s.js';\nprint('module');\n").expect("m.js");
    let s = script.to_str().expect("a UTF-8 path");
    let m = module.to_str().expect("a UTF-8 path");
    let out = ep9rt(&[s, "--module", "x"], &[]);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (Some(0), "script function\n"),
        "{}",
        out.stderr
    );
    // A .js file with no package.json is CommonJS (rule R4); --script runs it as a classic
    // script.
    let forms = dir.join("forms.js");
    std::fs::write(&forms, "print(this === globalThis, typeof module);\n").expect("forms.js");
    let f = forms.to_str().expect("a UTF-8 path");
    let out = ep9rt(&[f], &[]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(0), "false object\n"));
    let out = ep9rt(&["--script", f], &[]);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (Some(0), "true undefined\n")
    );
    let out = ep9rt(&["--module", m], &[]);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (Some(0), "script function\nmodule\n"),
        "{}",
        out.stderr
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn debuglog_with_node_debug_set() {
    // node's NODE_DEBUG match: a comma list of names, `*` for any text, case ignored. An enabled
    // logger writes `NAME PID: msg` (node's form, M: node v24.22.1) to stderr; the others write
    // nothing. The callback gets the logger at the first call. The e2e program
    // util/debuglog.js has the form with NODE_DEBUG unset.
    let src = "const util = require('util');\n\
               const a = util.debuglog('e2etest');\n\
               const b = util.debuglog('other');\n\
               const c = util.debuglog('e2e-star', (fn) => print('cb', fn.enabled));\n\
               print(a.enabled, b.enabled, process.pid);\n\
               a('hello %d %s', 42, 'x', { k: 1 });\n\
               b('never');\n\
               c('star %s', 'y');\n\
               print(c.enabled);";
    for args in [&["-e", src][..], &["--gc-stress=10", "-e", src]] {
        let out = ep9rt(args, &[("NODE_DEBUG", "e2etest,E2E-*")]);
        assert_eq!(out.code, Some(0), "{args:?}: {}", out.stderr);
        let pid = out
            .stdout
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("true false "))
            .unwrap_or_default();
        assert!(
            pid.parse::<u32>().is_ok_and(|p| p > 0),
            "{args:?}: {}",
            out.stdout
        );
        assert_eq!(out.stdout, format!("true false {pid}\ncb true\ntrue\n"));
        assert_eq!(
            out.stderr,
            format!("E2ETEST {pid}: hello 42 x {{ k: 1 }}\nE2E-STAR {pid}: star y\n")
        );
    }
}
