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

/// Deep values clone on a small stack, as the one of a Worker: the lists of the fields and the elements
/// are not on the stack of each level. (A build with no optimization needs far more for each.)
#[cfg(not(debug_assertions))]
#[test]
fn deep_values_clone_on_a_stack_of_1_mib() {
    let src = "for (const step of [(o) => ({ a: o, b: 1 }), (o) => [o, 1], (o) => new Map([[1, o]])]) {\n\
                 let v = 1, depth = 0;\n\
                 for (let i = 0; i < 2000; i++) v = step(v);\n\
                 v = structuredClone(v);\n\
                 while (v !== 1) { v = v.a ?? v[0] ?? v.get(1); depth++; }\n\
                 print(depth);\n\
               }";
    let out = ep9rt(&["--stack-size", "1", "-e", src], &[]);
    assert_eq!(out.stdout, "2000\n2000\n2000\n", "{}", out.stderr);
}

#[test]
fn g_a_bad_keep_table_is_a_type_error_not_a_crash() {
    const K: &str = "const K = globalThis[Symbol.for('ep9.rt')];\n";
    let programs = [
        "K.ticks = 1;",
        "K.ticks = [42];",
        "K.ticks = [[42]];",
        "require('node:fs').readFile('x', () => print('never'));\nK.cb = null;",
        // The record of the timers: gone, no table, a table with no object for the timer.
        "setTimeout(() => print('never'), 1);\nK.timers = null;",
        "setTimeout(() => print('never'), 1);\ndelete K.timers;",
        "setTimeout(() => print('never'), 1);\nK.timers[3] = 1;",
        "setTimeout(() => print('never'), 1);\nK.timers[3][0] = 'x';",
        "setTimeout(() => print('never'), 1);\nK.timers[3].length = 0;",
        "setImmediate(() => print('never'));\nK.timers[3].length = 0;",
        "setImmediate(() => print('never'));\nK.timers.length = 3;",
        "setTimeout(() => print('never'), 1);\nK.timers[1] = {};\nsetTimeout(() => print('never'), 1);",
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

/// A program that puts its own object in the place of the first Timeout can write what the loop takes for
/// a place. One that was not given out is none: no list grows to it (2^31 places are 64 GB), and the next
/// timer runs.
#[test]
fn a_forged_place_of_a_timer_is_none() {
    let src = "const K = globalThis[Symbol.for('ep9.rt')];
        const { refresh } = setTimeout(() => {}, 1);
        const f = 0;
        K.timers[1] = { f, f1: f, f2: f, f3: f, f4: f, f5: f, f6: f, f7: f, f8: f, f9: f, f10: f, f11: f, f12: f, f13: f };
        for (const place of [2 ** 31 - 1, 2 ** 31 - 2, 2 ** 26, -5, 1.5, 'x', null]) {
            const t = setTimeout(() => print('own', place), 5);
            t.f13 = place;
            refresh.call(t);
            t.f13 = place;
            clearTimeout(t);
        }
        setTimeout(() => print('last'), 10);";
    let out = ep9rt(&["-e", src], &[]);
    let got = (out.code, out.stdout.as_str());
    assert_eq!(got, (Some(0), "last\n"), "{}", out.stderr);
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
    // The unit that stays in the cache for the next loads has no stubs, so only the first load of the
    // file compiles its 2 functions alone.
    let again = dir.join("again.js");
    let text = format!(
        "const p = require.resolve('./large.js'); globalThis.print = (...a) => n.push(...a); const n = [];
         for (let i = 0; i < 5; i++) {{ require(p); delete require.cache[p]; }}
         console.log(n.length / 10 * 2, n[9]); // {long}"
    );
    std::fs::write(&again, text).expect("again.js");
    assert_eq!(compiles(&[off], &again), "0");
    assert_eq!(compiles(&[on], &again), "2");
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

/// Runs `src` with the standard streams of the call.
#[cfg(unix)]
fn with_streams(
    src: &str,
    stdin: impl Into<std::process::Stdio>,
    stdout: impl Into<std::process::Stdio>,
) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", src])
        .stdin(stdin)
        .stdout(stdout)
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run ep9rt");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

/// A pipe with no reader. (A child that another test starts at this moment can have a copy of the reader for a
/// while: then the pipe takes a byte, and the next one is tried.)
#[cfg(unix)]
fn closed_pipe() -> std::io::PipeWriter {
    loop {
        let (reader, mut writer) = std::io::pipe().expect("a pipe");
        drop(reader);
        if std::io::Write::write(&mut writer, b"x").is_err() {
            return writer;
        }
    }
}

/// A write to the standard output that the system refuses is an error of the call, also if the text
/// before it came from `console.log`; what `console.log` itself writes is not.
#[cfg(unix)]
#[test]
fn a_write_to_a_closed_pipe_is_epipe() {
    let calls = [
        "fs.writeSync(1, 'x')",
        "fs.writeSync(1, new Uint8Array(3))",
        "fs.writeFileSync(1, 'x')",
        "fs.appendFileSync(1, 'x')",
    ];
    for before in ["", "console.log('text');"] {
        for call in calls {
            let src = format!(
                "const fs = require('fs'); {before} \
                 try {{ {call}; console.error('no error'); }} \
                 catch (e) {{ console.error(e.code, e.syscall, e.message); }} \
                 console.log('more'); process.exitCode = 5;"
            );
            let (code, _, err) = with_streams(&src, std::process::Stdio::null(), closed_pipe());
            assert_eq!(
                (code, err.as_str()),
                (Some(5), "EPIPE write EPIPE: broken pipe, write\n"),
                "{before} {call}"
            );
        }
    }
}

/// `fs.readSync(0, ..)` with a place reads there; a pipe has no places. `closeSync` of a standard
/// stream makes its number EBADF.
#[cfg(unix)]
#[test]
fn the_standard_streams_are_files() {
    use std::io::Write as _;
    let read = "const fs = require('fs'); const b = Buffer.alloc(3); const out = [];\
                const t = (f) => { try { out.push(f()); } catch (e) { out.push(e.code + ' ' + e.syscall); } };\
                t(() => fs.readSync(0, b, 0, 3, 2) + b.toString()); t(() => fs.readSync(0, b, 0, 3) + b.toString());\
                t(() => fs.readFileSync(0, 'utf8')); t(() => fs.closeSync(0)); t(() => fs.readSync(0, b, 0, 1)); t(() => fs.closeSync(0));\
                fs.writeSync(1, out.join('|'));";
    let path = std::env::temp_dir().join(format!("ep9_rt_stdin_{}", std::process::id()));
    std::fs::write(&path, "0123456789").expect("write the input");
    let file = std::fs::File::open(&path).expect("open the input");
    let got = with_streams(read, file, std::process::Stdio::piped());
    std::fs::remove_file(&path).expect("remove the input");
    let want = "3234|3012|3456789||EBADF read|EBADF close";
    assert_eq!((got.0, got.1.as_str()), (Some(0), want), "{}", got.2);

    let (reader, mut writer) = std::io::pipe().expect("a pipe");
    writer.write_all(b"0123456789").expect("fill the pipe");
    drop(writer);
    let got = with_streams(read, reader, std::process::Stdio::piped());
    let want = "ESPIPE read|3012|3456789||EBADF read|EBADF close";
    assert_eq!((got.0, got.1.as_str()), (Some(0), want), "{}", got.2);
}

/// The bytes of a path that are no UTF-8 name another file than their text (`a\u{fffd}b`): each call
/// takes the bytes. (macOS has no such names.)
#[cfg(target_os = "linux")]
#[test]
fn a_path_that_is_not_utf8_is_its_bytes() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = std::env::temp_dir().join(format!("ep9_rt_bytes_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).expect("make the folder");
    let bad = dir.join(std::ffi::OsStr::from_bytes(b"a\xffb"));
    let other = dir.join("a\u{fffd}b");
    std::fs::write(&other, "the other file").expect("write the other file");
    // Runs `src` with `bad`, the path in bytes, and `t`, which keeps a result or the code of an error.
    let run = |src: &str| {
        let src = format!(
            "const fs = require('fs'), dir = {dir:?}; const out = [];\
             const at = (...a) => Buffer.concat([Buffer.from(dir + '/'), ...a.map((v) => Buffer.from(v, 'latin1'))]); const bad = at('a\\xffb');\
             const t = (f) => {{ try {{ out.push(f()); }} catch (e) {{ out.push(e.code); }} }};\
             (async () => {{ {src}; console.log(out.join('|')); }})();"
        );
        let out = ep9rt(&["-e", &src], &[]);
        assert_eq!(out.code, Some(0), "{}", out.stderr);
        out.stdout.trim_end().to_string()
    };
    // There is no such file: no call may take the other one.
    let calls = "t(() => fs.existsSync(bad)); t(() => fs.readFileSync(bad)); t(() => fs.unlinkSync(bad)); t(() => fs.rmSync(bad)); t(() => fs.rmSync(bad, { force: true }));\
                 t(() => fs.statSync(bad)); t(() => fs.openSync(bad, 'r')); t(() => fs.realpathSync(bad)); t(() => fs.readdirSync(bad)); await fs.promises.readFile(bad).catch((e) => out.push(e.code))";
    assert_eq!(
        run(calls),
        "false|ENOENT|ENOENT|ENOENT||ENOENT|ENOENT|ENOENT|ENOENT|ENOENT"
    );
    // The write makes a second file, and each way to write takes it.
    let calls = "fs.writeFileSync(bad, 'mine'); fs.appendFileSync(bad, new Uint8Array([43])); await fs.promises.writeFile(at('p\\xff'), 'p');\
                 t(() => fs.readFileSync(bad, 'utf8')); t(() => fs.statSync(bad).size); t(() => fs.realpathSync(bad, 'buffer').equals(fs.realpathSync.native(bad, 'buffer')));\
                 t(() => fs.realpathSync(bad, 'latin1').endsWith('/a\\xffb')); out.push(await fs.promises.readFile(at('p\\xff'), 'latin1'))";
    assert_eq!(run(calls), "mine+|5|true|true|p");
    assert_eq!(std::fs::read(&bad).expect("the new file"), b"mine+");
    assert_eq!(
        std::fs::read(&other).expect("the other file"),
        b"the other file"
    );
    // Names in a folder: a walk goes into the folder of the bytes, also below the other name.
    let calls = "fs.mkdirSync(at('d\\xff/e\\xff'), { recursive: true }); fs.writeFileSync(at('d\\xff/e\\xff/f\\xff'), '1'); fs.mkdirSync(dir + '/d\\ufffd');\
                 const hex = (l) => l.map((v) => v.toString('latin1')).sort().join(); const o = { encoding: 'buffer', recursive: true };\
                 t(() => hex(fs.readdirSync(dir, 'buffer'))); t(() => hex(fs.readdirSync(at('d\\xff'), o))); out.push(hex(await fs.promises.readdir(at('d\\xff'), o)));\
                 t(() => fs.readdirSync(at('d\\xff'), { recursive: true }).join()); t(() => fs.readdirSync(at('d\\xff'), { withFileTypes: true })[0].parentPath.equals(at('d\\xff')));\
                 t(() => fs.rmSync(at('d\\xff'), { recursive: true })); t(() => fs.existsSync(at('d\\xff'))); t(() => fs.existsSync(dir + '/d\\ufffd'));\
                 t(() => fs.unlinkSync(at('p\\xff'))); t(() => fs.rmSync(bad)); t(() => fs.readdirSync(dir).join())";
    let text = |s: &str| s.replace('~', "\u{fffd}");
    let latin1 = |s: &str| s.replace('^', "\u{ff}").replace('*', "\u{ef}\u{bf}\u{bd}");
    let want = [
        latin1("a*b,a^b,d*,d^,p^"),
        latin1("e^,e^/f^"),
        latin1("e^,e^/f^"),
        text("e~,e~/f~"),
        text("true||false|true|||a~b,d~"),
    ];
    assert_eq!(run(calls), want.join("|"));
    std::fs::remove_dir_all(&dir).expect("remove the folder");
}

/// On Windows no file has such a name.
#[cfg(windows)]
#[test]
fn a_path_that_is_not_utf8_is_an_error() {
    let src = "const fs = require('fs'); const p = Buffer.from([0x66, 0xff]);\
               for (const k of ['statSync', 'readFileSync', 'mkdirSync', 'unlinkSync', 'rmSync', 'openSync'])\
                 try { console.log(k, fs[k](p)); } catch (e) { console.log(k, e.message); }\
               console.log(fs.existsSync(p));";
    let out = ep9rt(&["-e", src], &[]);
    let text = "ep9_rt: the bytes of a path on Windows must be UTF-8";
    let calls = [
        "statSync",
        "readFileSync",
        "mkdirSync",
        "unlinkSync",
        "rmSync",
        "openSync",
    ];
    let want: String = calls.iter().map(|k| format!("{k} {text}\n")).collect();
    assert_eq!(
        (out.code, out.stdout),
        (Some(0), want + "false\n"),
        "{}",
        out.stderr
    );
}

/// The usual calls of `node:fs` run no JS file, and what they make has node's form.
#[test]
fn the_shape_of_node_fs() {
    let src = "const fs = require('fs');\
               console.log(Object.keys(fs).join(), fs.promises === require('fs/promises'));\
               console.log(Object.values(fs).map((f) => typeof f === 'function' ? `${f.name} ${f.length}` : typeof f).join());\
               console.log(Object.values(fs.promises).map((f) => `${f.name} ${f.length}`).join(), fs.realpathSync.native.length);\
               console.log(fs.Stats === fs.Stats, fs.statSync('.') instanceof fs.Stats, fs.Dirent.name);\
               fs.Stats = 5; console.log(fs.Stats, delete fs.Dirent, fs.Dirent, typeof fs.statSync('.').isFile);";
    let out = ep9rt(&["-e", src], &[]);
    let want = "appendFileSync,closeSync,existsSync,fstatSync,lstat,lstatSync,mkdirSync,openSync,readdir,readdirSync,readFile,readFileSync,readSync,realpathSync,rmSync,stat,statSync,unlinkSync,writeFileSync,writeSync,Dirent,Stats,promises true\n\
                appendFileSync 3,closeSync 1,existsSync 1,fstatSync 1,lstat 1,lstatSync 1,mkdirSync 2,openSync 3,readdir 3,readdirSync 2,readFile 3,readFileSync 2,readSync 5,realpathSync 2,rmSync 2,stat 1,statSync 1,unlinkSync 1,writeFileSync 3,writeSync 5,Dirent 3,Stats 14,object\n\
                lstat 1,mkdir 2,readdir 2,readFile 2,stat 1,writeFile 3 2\n\
                true true Dirent\n\
                5 true undefined function\n";
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (Some(0), want),
        "{}",
        out.stderr
    );
}

/// The size of a file counts at the open: what another program appends while the pieces of a long file
/// come is not read (node reads a text of the sync form to the end, and nothing else). The file grows
/// after 5 turns of the loop, when 3 of its 5 pieces are there.
#[test]
fn a_file_that_grows_is_read_to_its_size() {
    let path = std::env::temp_dir().join(format!("ep9_rt_grows_{}", std::process::id()));
    let src = format!(
        "const fs = require('fs'), path = {path:?}, size = 5 * 512 * 1024;\n\
         const later = (n, f) => n === 0 ? f() : setImmediate(later, n - 1, f);\n\
         const reads = [(o, end) => fs.readFile(path, o, end), (o, end) => fs.promises.readFile(path, o).then((v) => end(null, v), end)];\n\
         (async () => {{\n\
           for (const o of ['utf8', 'latin1', null]) for (const read of reads) {{\n\
             fs.writeFileSync(path, 'a'.repeat(size));\n\
             let grown = false; later(5, () => {{ fs.appendFileSync(path, 'b'.repeat(size)); grown = true; }});\n\
             const v = await new Promise((done) => read(o, (e, v) => done(e ?? v)));\n\
             print(o, grown, v.length === size, fs.statSync(path).size === 2 * size);\n\
           }}\n\
           fs.unlinkSync(path);\n\
         }})();\n"
    );
    let out = ep9rt(&["-e", &src], &[]);
    let want = ["utf8", "latin1", "null"].map(|o| format!("{o} true true true\n").repeat(2));
    assert_eq!(
        (out.code, out.stdout),
        (Some(0), want.concat()),
        "{}",
        out.stderr
    );
}

/// `/dev/stdin` leads to a pipe, which has no path of its own: node stops its walk there.
#[cfg(target_os = "linux")]
#[test]
fn the_real_path_of_a_pipe() {
    let src = "const fs = require('fs'); const real = fs.realpathSync('/dev/stdin'); \
               print(/^\\/proc\\/\\d+\\/fd\\/pipe:\\[\\d+\\]$/.test(real) || real)";
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", src])
        .stdin(std::process::Stdio::piped())
        .output()
        .expect("run ep9rt");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "true\n", "{out:?}");
}
