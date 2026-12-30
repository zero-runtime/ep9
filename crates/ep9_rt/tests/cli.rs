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

/// A view can lose its bytes in the last conversion before a random fill, and a program can give it a length
/// that it does not have. node ends the process there (a CHECK), so no `.out` of node shows it: here it is a
/// RangeError, no byte is written and no callback runs.
#[test]
fn a_random_fill_stays_in_its_view() {
    let src = "const c = require('crypto');
        const over = (...lengths) => {
            const b = new Uint8Array(new ArrayBuffer(64), 16, 32);
            Object.defineProperty(b, 'byteLength', { get: () => lengths.length > 1 ? lengths.shift() : lengths[0] });
            return [b, () => {}];
        };
        const lose = (f, ...place) => {
            const buffer = new ArrayBuffer(64, { maxByteLength: 128 });
            return [new Uint8Array(buffer, ...place), () => f(buffer)];
        };
        const cases = {
            detached: () => lose((b) => structuredClone(b, { transfer: [b] })),
            'a short buffer': () => lose((b) => b.resize(10)),
            'a view out of bounds': () => lose((b) => b.resize(60), 0, 64),
            'a length above the view': () => over(1000),
            'a length below the offset': () => over(32, 1),
            'a length with a fraction': () => over(32, 4.5),
            'a length that is no number': () => over(32, NaN),
        };
        for (const [name, make] of Object.entries(cases)) {
            for (const form of [c.randomFillSync, c.randomFill]) {
                const [b, change] = make();
                let count = 0;
                const last = name.startsWith('a length') ? 1 : 2;
                const element = { valueOf() { if (++count === last) change(); return 1; } };
                Object.defineProperty(b, 'BYTES_PER_ELEMENT', { value: element });
                try {
                    form(b, 2, last === 1 ? undefined : 20, () => print(name, 'called'));
                    print(name, 'no error');
                } catch (e) {
                    const { buffer } = b;
                    print(name, e.name, count, buffer.detached || new Uint8Array(buffer).every((x) => x === 0));
                }
            }
        }";
    let want: String = [
        ("detached", 2),
        ("a short buffer", 2),
        ("a view out of bounds", 2),
        ("a length above the view", 1),
        ("a length below the offset", 1),
        ("a length with a fraction", 1),
        ("a length that is no number", 1),
    ]
    .iter()
    .map(|(name, count)| format!("{name} RangeError {count} true\n").repeat(2))
    .collect();
    for args in [&["-e", src][..], &["--gc-stress", "-e", src]] {
        let out = ep9rt(args, &[]);
        assert_eq!(out.stdout, want, "{}", out.stderr);
        assert_eq!(out.code, Some(0), "{}", out.stderr);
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

/// The usual calls of `node:fs` run no JS file, and what they make has node's form. (The names and lengths
/// of all functions: `tests/e2e/fs/args.js`, `import_all.mjs`.)
#[test]
fn the_shape_of_node_fs() {
    let src = "const fs = require('fs');\
               console.log(fs.promises === require('fs/promises'), fs.realpathSync.native.length, fs.realpath.native.length);\
               console.log(fs.Stats === fs.Stats, fs.statSync('.') instanceof fs.Stats, fs.Dirent.name);\
               fs.Stats = 5; console.log(fs.Stats, delete fs.Dirent, fs.Dirent, typeof fs.statSync('.').isFile);";
    let out = ep9rt(&["-e", src], &[]);
    let want = "true 2 3\n\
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

/// Runs `src` with pipes for its standard streams. When it wrote a first line to stderr, stdin gets
/// `input` and its end, and somebody reads stdout. The status, and what came from stdout and stderr. A
/// program that waits for ever is killed after 30 s.
fn with_late_input(src: &str, input: &[u8]) -> (Option<i32>, String, String) {
    late_input(src, input, ep9rt_with_pipes)
}

/// `ep9rt -e src` with pipes for its standard streams, and the other end of its stdin.
fn ep9rt_with_pipes(src: &str) -> (std::process::Child, std::process::ChildStdin) {
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", src])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ep9rt");
    let stdin = child.stdin.take().expect("stdin");
    (child, stdin)
}

/// The same with a stdin and a stdout that were opened for overlapped calls (node: `stdio: 'overlapped'`): the ends
/// of pipes that std has for itself. Two programs that copy stand between them and the test.
#[cfg(windows)]
#[expect(
    clippy::zombie_processes,
    reason = "a copy ends with its input, and Windows has no zombies"
)]
fn ep9rt_with_overlapped_pipes(src: &str) -> (std::process::Child, std::process::ChildStdin) {
    use std::os::windows::io::OwnedHandle;
    use std::process::Stdio;
    let copy = || {
        let mut copy = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
            .args(["-e", "process.stdin.pipe(process.stdout)"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("run ep9rt");
        let ends = (copy.stdin.take(), copy.stdout.take());
        (ends.0.expect("stdin"), ends.1.expect("stdout"))
    };
    let ((stdin, to), (from, stdout)) = (copy(), copy());
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", src])
        .stdin(OwnedHandle::from(to))
        .stdout(OwnedHandle::from(from))
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ep9rt");
    child.stdout = Some(stdout);
    (child, stdin)
}

type Start = fn(&str) -> (std::process::Child, std::process::ChildStdin);

/// See [`with_late_input`]; `start` starts the program.
fn late_input(src: &str, input: &[u8], start: Start) -> (Option<i32>, String, String) {
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::time::Duration;
    let (mut child, mut stdin) = start(src);
    let mut err = BufReader::new(child.stderr.take().expect("stderr"));
    let (send, lines) = std::sync::mpsc::channel();
    let mut stdout = child.stdout.take().expect("stdout");
    let more = std::thread::spawn(move || {
        let mut line = String::new();
        let _ = err.read_line(&mut line);
        let _ = send.send(line.clone());
        let _ = err.read_to_string(&mut line);
        line
    });
    let there = lines.recv_timeout(Duration::from_secs(30)).is_ok();
    if there {
        // (EPIPE: the program ended)
        let _ = stdin.write_all(input);
    }
    drop(stdin);
    let out = std::thread::spawn(move || {
        let mut text: Vec<u8> = Vec::new();
        let _ = stdout.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let began = std::time::Instant::now();
    let status = loop {
        match child.try_wait().expect("the end of ep9rt") {
            Some(status) => break Some(status),
            None if there && began.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(2));
            }
            None => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    assert!(there, "no line in 30 s: {src}");
    assert!(status.is_some(), "no end in 30 s: {src}");
    let out = out.join().expect("stdout");
    (
        status.and_then(|s| s.code()),
        out,
        more.join().expect("stderr"),
    )
}

/// An async read of a pipe with no bytes waits, and the rest of the program goes on: the input comes
/// only after a timer ran. More reads of one file keep their order.
#[test]
fn a_read_that_waits_does_not_stop_the_program() {
    let timer = "const fs = require('fs'), b = Buffer.alloc(9); let n = 0; \
                 const t = setInterval(() => { if (++n === 3) { clearInterval(t); console.error('timer'); } }, 1);";
    for (call, want) in [
        (
            "fs.read(0, b, (e, n) => console.log(e, n, b.toString('latin1', 0, n)))",
            "null 5 hello\n",
        ),
        (
            "fs.readv(0, [b.subarray(0, 2), b.subarray(2)], (e, n) => console.log(e, n, b.toString('latin1', 0, n)))",
            "null 5 hello\n",
        ),
        (
            "fs.readFile(0, 'utf8', (e, s) => console.log(e, s))",
            "null hello\n",
        ),
        (
            "fs.createReadStream(null, { fd: 0, encoding: 'utf8' }).on('data', (s) => console.log(s)).on('end', () => console.log('end'))",
            "hello\nend\n",
        ),
        (
            "for (const c of 'abc') fs.read(0, Buffer.alloc(2), (e, n, b) => console.log(c, n, b.toString('latin1', 0, n)))",
            "a 2 he\nb 2 ll\nc 1 o\n",
        ),
        (
            "fs.read(0, b, (e, n) => console.log(e, n)); fs.close(0, (e) => console.log('closed', e))",
            "closed null\nnull 5\n",
        ),
        (
            "fs.read(0, b, () => console.log('read')); setTimeout(() => process.exit(7), 20)",
            "",
        ),
    ] {
        // (the last one ends with no input)
        let input: &[u8] = if want.is_empty() { b"" } else { b"hello" };
        let src = if want.is_empty() {
            format!("console.error('timer'); const fs = require('fs'), b = Buffer.alloc(9); {call}")
        } else {
            format!("{timer} {call}")
        };
        let (code, out, err) = with_late_input(&src, input);
        if want.is_empty() {
            // (the pipe can end before the program does)
            assert!(
                code == Some(7) && matches!(out.as_str(), "" | "read\n"),
                "{call}: {out} {err}"
            );
        } else {
            assert_eq!(
                (code, out.as_str(), err.as_str()),
                (Some(0), want, "timer\n"),
                "{call}"
            );
        }
    }
}

/// The ways to start a program with pipes.
fn starts() -> Vec<Start> {
    vec![
        ep9rt_with_pipes,
        #[cfg(windows)]
        ep9rt_with_overlapped_pipes,
    ]
}

/// One call on a pipe waits for the other end. 400 ms later the program makes a second one, and a timer still has
/// to run: the input comes only then. Windows makes the calls on one open file one after the other, also a question
/// about the file, and the pipe of a program can be in use by its workers and children. With a pipe for overlapped
/// calls, a second call on another thread ended the process there.
#[test]
fn a_second_call_on_a_pipe_does_not_stop_the_program() {
    const HEAD: &str = "const fs = require('fs'), { spawn } = require('child_process'), { Worker } = require('worker_threads'); \
         const log = (...a) => fs.writeSync(1, a.join(' ') + '\\n'); \
         const read = () => fs.read(0, Buffer.alloc(2), (e, n, b) => log('read', n, b.toString('latin1', 0, n))); \
         const stdin = () => process.stdin.on('data', (s) => log('data', s)); const done = (name) => () => log(name); \
         const worker = () => new Worker(`require('fs').read(0, Buffer.alloc(2), () => {})`, { eval: true }); \
         const child = () => spawn(process.execPath, ['-e', 'process.stdin.resume()'], { stdio: 'inherit' }); \
         const long = () => fs.write(1, 'w'.repeat(2000000) + '\\n', () => {});";
    let long = "w".repeat(2_000_000);
    let long = long.as_str();
    // (the first call, the second one, and the lines of stdout in the order of the alphabet. No lines: two readers
    // wait, `fs` and another one, and who gets which bytes is chance)
    let programs: &[(&str, &str, &[&str])] = &[
        ("read()", "read()", &["read 2 he", "read 2 ll"]),
        (
            "read()",
            "fs.readv(0, [Buffer.alloc(1), Buffer.alloc(1)], (e, n) => log('readv', n))",
            &["read 2 he", "readv 2"],
        ),
        (
            "read()",
            "fs.readv(0, [Buffer.alloc(0)], (e, n) => log('empty', n))",
            &["empty 0", "read 2 he"],
        ),
        (
            "read()",
            "fs.readFile(0, 'utf8', (e, s) => log('file', s))",
            &["file llo", "read 2 he"],
        ),
        (
            "read()",
            "fs.createReadStream(null, { fd: 0 }).on('data', (s) => log('part', s)).on('end', done('end'))",
            &["end", "part llo", "read 2 he"],
        ),
        (
            "read()",
            "fs.fstat(0, (e, s) => log('fstat', s.mode & 0o170000))",
            &["fstat 4096", "read 2 he"],
        ),
        (
            "read()",
            "log('fstat', fs.fstatSync(0).mode & 0o170000)",
            &["fstat 4096", "read 2 he"],
        ),
        (
            "read()",
            "fs.close(0, done('close'))",
            &["close", "read 2 he"],
        ),
        ("read()", "log(typeof process.stdin.isTTY); stdin()", &[]),
        (
            "read(); setTimeout(stdin, 50)",
            "process.stdin.pause()",
            &["read 2 he"],
        ),
        (
            "read(); setTimeout(stdin, 50)",
            "process.stdin.destroy()",
            &["read 2 he"],
        ),
        ("stdin()", "read()", &[]),
        (
            "stdin()",
            "fs.fstat(0, (e, s) => log('fstat', s.mode & 0o170000))",
            &["data hello", "fstat 4096"],
        ),
        ("stdin()", "process.stdin.pause()", &[]),
        (
            "stdin()",
            "fs.createReadStream(null, { fd: 0 }).resume()",
            &[],
        ),
        ("worker()", "read()", &[]),
        (
            "globalThis.w = worker()",
            "w.terminate().then(done('terminated'))",
            &["terminated"],
        ),
        ("child()", "read()", &[]),
        (
            "child()",
            "fs.fstat(0, (e, s) => log('fstat', s.mode & 0o170000))",
            &["fstat 4096"],
        ),
        (
            "long()",
            "fs.fstat(1, (e, s) => fs.write(1, String(s.mode & 0o170000), () => {}))",
            &["4096", long],
        ),
        // (some of these are errors on a pipe; on Windows they wait first)
        ("long()", "fs.fsync(1, () => {})", &[long]),
        ("long()", "fs.fdatasync(1, () => {})", &[long]),
        ("long()", "fs.ftruncate(1, 0, () => {})", &[long]),
        ("long()", "fs.futimes(1, 1, 1, () => {})", &[long]),
        ("long()", "fs.fchmod(1, 0o600, () => {})", &[long]),
        (
            "long()",
            "fs.write(1, '', (e, n) => log('empty', n))",
            &["empty 0", long],
        ),
        ("long()", "fs.close(1, () => {})", &[long]),
    ];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let bad = std::sync::Mutex::new(Vec::new());
    let all: Vec<_> = starts()
        .into_iter()
        .enumerate()
        .flat_map(|start| programs.iter().map(move |p| (start, p)))
        .collect();
    let some = || {
        while let Some(((kind, start), (first, second, want))) =
            all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        {
            let src = format!(
                "{HEAD} {first}; setTimeout(() => {{ {second}; setTimeout(() => console.error('timer'), 20); }}, 400)"
            );
            // (`late_input` panics if the timer does not run; the list below names all such programs)
            let ran = std::panic::catch_unwind(|| late_input(&src, b"hello", *start));
            let good = ran.is_ok_and(|(code, out, err)| {
                let mut lines: Vec<&str> = out.lines().collect();
                lines.sort_unstable();
                let good =
                    code == Some(0) && err == "timer\n" && (want.is_empty() || lines == *want);
                if !good {
                    eprintln!("{code:?} {err:.300} {:.300}", lines.join("|"));
                }
                good
            });
            if !good {
                let mut bad = bad.lock().unwrap();
                bad.push(format!("stdin {kind}: {first}; {second}"));
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(some);
        }
    });
    let mut bad = bad.into_inner().unwrap();
    bad.sort_unstable();
    assert!(bad.is_empty(), "{} of {}: {bad:#?}", bad.len(), all.len());
}

/// A program ends while its reads wait, and somebody holds the other end of its stdin open.
#[test]
fn the_end_of_a_program_with_a_stdin_that_waits() {
    use std::time::{Duration, Instant};
    const HEAD: &str = "const fs = require('fs'), read = () => fs.read(0, Buffer.alloc(2), () => {}), stdin = () => process.stdin.resume();";
    for start in starts() {
        for reads in [
            "read()",
            "read(); read(); read()",
            "stdin()",
            "read(); setTimeout(stdin, 100)",
            "stdin(); setTimeout(read, 100)",
        ] {
            let src = format!("{HEAD} {reads}; setTimeout(() => process.exit(7), 200)");
            let (mut child, stdin) = start(&src);
            let began = Instant::now();
            let status = loop {
                match child.try_wait().expect("the end of ep9rt") {
                    Some(status) => break Some(status),
                    None if began.elapsed() < Duration::from_secs(30) => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    None => break None,
                }
            };
            let _ = child.kill();
            drop(stdin);
            assert_eq!(status.and_then(|s| s.code()), Some(7), "{reads}");
        }
    }
}

/// What libuv says about a pipe of Windows, also when bytes wait in it. It asks the system nothing.
#[cfg(windows)]
#[test]
fn the_numbers_of_a_pipe() {
    let src = "const s = require('fs').fstatSync(0); delete s.ino; console.error('on'); console.log(JSON.stringify(s))";
    let (code, out, _) = with_late_input(src, b"hello");
    let want = "{\"dev\":0,\"mode\":4096,\"nlink\":1,\"uid\":0,\"gid\":0,\"rdev\":1114112,\"blksize\":0,\"size\":0,\
                \"blocks\":0,\"atimeMs\":0,\"mtimeMs\":0,\"ctimeMs\":0,\"birthtimeMs\":0}\n";
    assert_eq!((code, out.as_str()), (Some(0), want));
}

/// A pipe of unix has no places: a read or a write at one is an error, also when it need not wait.
#[cfg(unix)]
#[test]
fn a_place_in_a_pipe_is_an_error() {
    let src = "const fs = require('fs'), b = Buffer.alloc(1), out = []; console.error('on'); \
               const end = (e) => { if (out.push(e && e.code) === 4) console.log(out.join()); }; \
               fs.write(1, b, 0, 1, 5, end); fs.writev(1, [b], 5, end); \
               setTimeout(() => { fs.read(0, b, 0, 1, 5, end); fs.readv(0, [b], 5, end); }, 100);";
    let (code, out, _) = with_late_input(src, b"hello");
    let want = "ESPIPE,ESPIPE,ESPIPE,ESPIPE\n";
    assert_eq!((code, out.as_str()), (Some(0), want));
}

/// Many calls that wait need one open file, not one for each: the system gives a program only so many.
#[cfg(unix)]
#[test]
fn many_calls_that_wait_on_a_pipe() {
    let few_files: Start = |src| {
        use std::process::Stdio;
        let mut child = Command::new("sh")
            .args(["-c", "ulimit -n 100; exec \"$0\" -e \"$1\""])
            .args([env!("CARGO_BIN_EXE_ep9rt"), src])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run ep9rt");
        let stdin = child.stdin.take().expect("stdin");
        (child, stdin)
    };
    let src = "const fs = require('fs'), b = Buffer.alloc(1); let n = 0, bad = ''; \
               const end = (e) => { bad += e ? e.code : ''; if (++n === 1001) fs.writeSync(2, `${n} ${bad}`); }; \
               fs.write(1, 'w'.repeat(300000), end); \
               for (let i = 0; i < 500; i++) { fs.read(0, b, 0, 1, null, end); fs.write(1, 'x', end); } \
               setTimeout(() => console.error('on'), 50);";
    let (code, out, err) = late_input(src, &[b'h'; 500], few_files);
    assert_eq!((code, err.as_str()), (Some(0), "on\n1001 "));
    assert_eq!(out.len(), 300_500);
}

/// An async write to a pipe that nobody reads waits, and the rest of the program goes on; the bytes come
/// in the order of the calls.
#[test]
fn a_write_that_waits_does_not_stop_the_program() {
    let src = "const fs = require('fs'); console.log('first'); let n = 0, done = ''; \
               fs.write(1, 'a'.repeat(300000), (e, n) => done += `${e} ${n},`); \
               fs.write(1, 'b'.repeat(3), (e, n) => done += `${e} ${n},`); \
               fs.writev(1, [Buffer.from('c'), Buffer.from('d')], (e, n) => { done += `${e} ${n}`; fs.writeSync(2, done); }); \
               const t = setInterval(() => { if (++n === 3) { clearInterval(t); console.error('timer'); } }, 1);";
    let (code, out, err) = with_late_input(src, b"");
    assert_eq!(
        (code, err.as_str()),
        (Some(0), "timer\nnull 300000,null 3,null 2")
    );
    assert!(
        out == format!("first\n{}bbbcd", "a".repeat(300_000)),
        "{}",
        out.len()
    );
}

/// A FIFO opens when both ends are there: an async open of one end waits, and the program opens the other.
#[cfg(unix)]
#[test]
fn both_ends_of_a_fifo_in_one_program() {
    let at = std::env::temp_dir().join(format!("ep9_rt_fifo_{}", std::process::id()));
    let _ = std::fs::remove_file(&at);
    let made = Command::new("mkfifo").arg(&at).status().expect("mkfifo");
    assert!(made.success());
    let head = format!(
        "const fs = require('fs'), at = {:?}, o = 'utf8';",
        at.display().to_string()
    );
    for (body, want) in [
        (
            "fs.createReadStream(at, o).on('data', (s) => console.log(s)).on('end', () => console.log('end')); \
             fs.createWriteStream(at).end('hello')",
            "hello\nend\n",
        ),
        (
            "fs.promises.readFile(at, o).then((s) => console.log(s)); fs.promises.writeFile(at, 'x'.repeat(200000)).then(() => console.log('written')); \
             setTimeout(() => {}, 1)",
            "",
        ),
        (
            // (no readSync: it would wait for the callback of the other end, if this one comes first)
            "fs.open(at, 'r', (e, r) => { fs.read(r, Buffer.alloc(9), (e, n) => console.log(e, n)); }); \
             fs.open(at, 'w', (e, w) => { fs.writeSync(w, 'abc'); fs.closeSync(w); })",
            "null 3\n",
        ),
        (
            "const c = fs.constants; fs.open(at, c.O_RDONLY | c.O_NONBLOCK, (e, r) => { console.log(e, r > 2); })",
            "null true\n",
        ),
        (
            "fs.copyFile(at, at + '.copy', () => { console.log('copied'); fs.unlink(at + '.copy', () => {}); }); \
             fs.open(at, 'w', (e, w) => fs.closeSync(w))",
            "copied\n",
        ),
    ] {
        let src = format!("{head} console.error('on'); {body}");
        let (code, out, err) = with_late_input(&src, b"");
        assert_eq!((code, err.as_str()), (Some(0), "on\n"), "{body}");
        if want.is_empty() {
            // (which of the two ends comes first is the system's)
            let long = "x".repeat(200_000);
            assert!(
                out.contains("written\n") && out.contains(&long),
                "{}",
                out.len()
            );
        } else {
            assert_eq!(out, want, "{body}");
        }
    }
    std::fs::remove_file(&at).expect("the fifo");
}

/// An error that comes after a call has waited: the reader of a FIFO goes away while a thread writes, and a FIFO that is
/// no folder. Each form hears of it, those of whole files too.
#[cfg(unix)]
#[test]
fn an_error_of_a_call_that_waited() {
    let at = std::env::temp_dir().join(format!("ep9_rt_fifo_error_{}", std::process::id()));
    let _ = std::fs::remove_file(&at);
    let made = Command::new("mkfifo").arg(&at).status().expect("mkfifo");
    assert!(made.success());
    let src = format!(
        "const fs = require('fs'), P = fs.promises, at = {:?}, big = Buffer.alloc(3e6), {{ O_DIRECTORY }} = fs.constants; \
         const cb = (k, ...a) => new Promise((yes, no) => fs[k](at, ...a, (e) => e ? no(e) : yes())); \
         const handle = async (f) => {{ const h = await P.open(at, 'w'); try {{ await f(h); }} finally {{ await h.close(); }} }}; \
         const writes = {{ \
           writeFile: () => cb('writeFile', big), appendFile: () => cb('appendFile', big), 'P.writeFile': () => P.writeFile(at, big), \
           'P.writeFile parts': () => P.writeFile(at, [big, big]), 'P.appendFile': () => P.appendFile(at, big), 'h.writeFile': () => handle((h) => h.writeFile(big)), \
         }}; \
         const opens = {{ open: () => cb('open', O_DIRECTORY), readFile: () => cb('readFile', {{ flag: O_DIRECTORY }}), 'P.open': () => P.open(at, O_DIRECTORY), 'P.readFile': () => P.readFile(at, {{ flag: O_DIRECTORY }}) }}; \
         (async () => {{ \
           for (const k in writes) {{ \
             const gone = new Promise((r) => fs.open(at, 'r', (e, fd) => setTimeout(() => {{ fs.closeSync(fd); r(); }}, 20))); \
             await writes[k]().then(() => console.log(k, 'ok'), (e) => console.log(k, e.code, e.syscall)); await gone; \
           }} \
           for (const k in opens) await opens[k]().then(() => console.log(k, 'ok'), (e) => console.log(k, e.code, e.syscall)); \
         }})();",
        at.display().to_string()
    );
    let out = ep9rt(&["-e", &src], &[]);
    std::fs::remove_file(&at).expect("the fifo");
    let mut want = String::new();
    for k in [
        "writeFile",
        "appendFile",
        "P.writeFile",
        "P.writeFile parts",
        "P.appendFile",
        "h.writeFile",
    ] {
        want += &format!("{k} EPIPE write\n");
    }
    for k in ["open", "readFile", "P.open", "P.readFile"] {
        want += &format!("{k} ENOTDIR open\n");
    }
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), want.as_str(), "")
    );
}

/// The main thread closes a file while calls with its number wait for their turn, and a worker opens another
/// file, which gets the same number. (Windows: one table of numbers for all threads. unix: the system.) The
/// calls are `EBADF`, and the file of the worker keeps its bytes.
#[test]
fn a_late_write_does_not_reach_the_file_of_a_worker() {
    let src = "const fs = require('fs'), path = require('path'), { Worker } = require('worker_threads'); \
         const top = fs.mkdtempSync(path.join(require('os').tmpdir(), 'ep9_rt_late_')), at = path.join(top, 'w'); \
         const flag = new Int32Array(new SharedArrayBuffer(12)), out = []; \
         const w = new Worker(`const fs = require('fs'), { flag, at } = require('worker_threads').workerData; \
           Atomics.wait(flag, 0, 0); const fd = fs.openSync(at, 'w'); fs.writeSync(fd, 'own'); flag[1] = fd; \
           Atomics.store(flag, 2, 1); Atomics.notify(flag, 2); setTimeout(() => fs.closeSync(fd), 100);`, \
           { eval: true, workerData: { flag, at } }); \
         w.on('online', () => { \
           const fd = fs.openSync(path.join(top, 'm'), 'w'), end = (e) => out.push(e && e.code); \
           fs.write(fd, 'late', 0, end); fs.writev(fd, [Buffer.from('late')], 0, end); fs.writeFile(fd, 'late', end); \
           fs.appendFile(fd, 'late', end); fs.ftruncate(fd, 0, end); fs.closeSync(fd); \
           Atomics.store(flag, 0, 1); Atomics.notify(flag, 0); Atomics.wait(flag, 2, 0); out.push(flag[1] === fd); \
         }); \
         w.on('exit', () => { console.log(out.join(), fs.readFileSync(at, 'utf8')); fs.rmSync(top, { recursive: true }); });";
    let out = ep9rt(&["-e", src], &[]);
    let want = "true,EBADF,EBADF,EBADF,EBADF,EBADF own\n";
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), want, "")
    );
}

/// Many removals at once with few open files (`ulimit -n`): a removal has folders open from one turn to the
/// next, so some wait for others.
#[cfg(unix)]
#[test]
fn many_removals_with_few_open_files() {
    let src = "const fs = require('fs'), path = require('path'); \
         const top = fs.mkdtempSync(path.join(require('os').tmpdir(), 'ep9_rt_many_')); \
         const all = Array.from({ length: 100 }, (_, i) => path.join(top, String(i))); \
         for (const at of all) { fs.mkdirSync(at); for (let i = 0; i < 300; i++) fs.writeFileSync(path.join(at, String(i)), ''); } \
         Promise.allSettled(all.map((at) => fs.promises.rm(at, { recursive: true }))).then((r) => { \
           console.log(r.find((x) => x.status === 'rejected')?.reason.code, fs.readdirSync(top).length); \
           fs.rmSync(top, { recursive: true }); \
         })";
    let out = Command::new("sh")
        .args(["-c", "ulimit -n 64 && exec \"$0\" -e \"$1\""])
        .args([env!("CARGO_BIN_EXE_ep9rt"), src])
        .output()
        .expect("run ep9rt");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "undefined 0\n",
        "{out:?}"
    );
}

/// `.` as the folder to remove is no name: the async forms remove nothing. (`fs.rmSync` is the C++ library
/// in node: it removes what is in the folder first, but on Windows, where the folder is in use.)
#[test]
fn the_current_folder_is_not_removed() {
    let top = std::env::temp_dir().join(format!("ep9_rt_dot_{}", std::process::id()));
    std::fs::create_dir_all(top.join("d")).expect("a folder");
    std::fs::write(top.join("d").join("x"), "x").expect("a file");
    let mut calls = vec![
        "fs.rm('.', o, (e) => console.log(e.syscall))",
        "fs.promises.rm('.', o).catch((e) => console.log(e.syscall))",
    ];
    if cfg!(windows) {
        calls.push("try { fs.rmSync('.', o) } catch (e) { console.log(e.code === 'EPERM' ? 'rmdir' : e.code) }");
    }
    for call in calls {
        let src =
            format!("const fs = require('fs'), o = {{ recursive: true, force: true }}; {call}");
        let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
            .args(["-e", &src])
            .current_dir(&top)
            .output()
            .expect("run ep9rt");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "rmdir\n",
            "{call} {out:?}"
        );
        assert!(top.join("d").join("x").exists(), "{call}");
    }
    std::fs::remove_dir_all(&top).expect("the folder");
}

/// What ep9 does on purpose and node does not: a write has its bytes at its turn and not at the call. So a buffer
/// that is transferred meanwhile is an error (node writes what is in the memory), and also a number that is closed
/// meanwhile: the next file has it, and keeps its bytes (in node it is chance).
#[test]
fn fs_a_buffer_or_a_number_that_is_gone_at_the_turn() {
    let src = r#"process.chdir(require('fs').mkdtempSync(require('path').join(require('os').tmpdir(), 'ep9_rt_gone_')));
const fs = require('fs');
const cb = (k, ...a) => new Promise((r) => fs[k](...a, (e, v) => r(e ?? v)));
const parts = () => [Buffer.from('first,'), Buffer.from(new ArrayBuffer(3)).fill('b'), Buffer.from(',last')];
(async () => {
  const h = await fs.promises.open('gone', 'w+'), { fd } = h;
  const cork = (l) => new Promise((done) => {
    const s = fs.createWriteStream('gone');
    s.on('error', done).on('close', () => done('closed'));
    s.on('ready', () => setImmediate(() => { s.cork(); for (const c of l) s.write(c); s.end(); l[1].buffer.transfer(); }));
  });
  const calls = { write: (l) => cb('write', fd, l[1]), writev: (l) => cb('writev', fd, l, 0), 'h.write': (l) => h.write(l[1]), 'h.writev': (l) => h.writev(l, 0), cork };
  for (const k in calls) {
    fs.ftruncateSync(fd);
    const l = parts(), made = calls[k](l);
    if (k !== 'cork') l[1].buffer.transfer();
    const v = await made.catch((e) => e);
    console.log(k, v.code, fs.statSync('gone').size);
  }
  await h.close();
  for (const [k, ...a] of [['write', 'new'], ['writev', [Buffer.from('new')]], ['writeFile', 'new'], ['appendFile', 'new'], ['ftruncate', 0]]) {
    fs.writeFileSync('other', 'old');
    const fd = fs.openSync('gone', 'w'), made = cb(k, fd, ...a);
    fs.closeSync(fd);
    const next = fs.openSync('other', 'r+'), v = await made;
    console.log(k, fd === next, v?.code, v?.syscall, fs.readFileSync('other', 'utf8'));
    fs.closeSync(next);
  }
  const dir = process.cwd();
  process.chdir('..');
  fs.rmSync(dir, { recursive: true });
})();
"#;
    let out = ep9rt(&["-e", src], &[]);
    let mut want = String::new();
    for k in ["write", "writev", "h.write", "h.writev", "cork"] {
        want += &format!("{k} ERR_INVALID_STATE 0\n");
    }
    for k in ["write", "writev", "writeFile", "appendFile"] {
        want += &format!("{k} true EBADF write old\n");
    }
    want += "ftruncate true EBADF ftruncate old\n";
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), want.as_str(), "")
    );
}

/// `terminate()` while a worker waits between two steps of a copy: the target is whole when the event `exit` comes.
#[test]
fn a_copy_of_a_worker_that_is_terminated_is_whole() {
    let src = "const fs = require('fs'), path = require('path'), { Worker } = require('worker_threads'); \
         const dir = fs.mkdtempSync(path.join(require('os').tmpdir(), 'ep9_rt_copy_')), p = (n) => path.join(dir, n), size = 8e7; \
         fs.writeFileSync(p('from'), Buffer.alloc(size, 'x')); \
         const flag = new Int32Array(new SharedArrayBuffer(4)); \
         const w = new Worker(`const fs = require('fs'), { parentPort, workerData: { from, to, flag } } = require('worker_threads'); \
           fs.copyFile(from, to, () => {}); \
           setImmediate(() => setImmediate(() => { parentPort.postMessage(1); Atomics.wait(flag, 0, 0); }));`, { eval: true, workerData: { from: p('from'), to: p('to'), flag } }); \
         w.on('message', () => w.terminate()).on('exit', (code) => { \
           console.log(code, fs.readFileSync(p('to')).equals(fs.readFileSync(p('from')))); \
           fs.rmSync(dir, { recursive: true }); });";
    let out = ep9rt(&["-e", src], &[]);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), "1 true\n", "")
    );
}

/// An async call with a relative path, then `process.chdir`. On Windows node makes the path absolute at the call; on
/// unix the system does it when a thread makes the call, which is nearly always later (M: 58 to 60 of 60 calls).
/// Also in a worker, whose current directory the main thread changes.
#[test]
fn an_async_call_and_a_change_of_the_current_directory() {
    let src = "const fs = require('fs'), path = require('path'), { Worker } = require('worker_threads'), P = fs.promises; \
         const top = fs.realpathSync(fs.mkdtempSync(path.join(require('os').tmpdir(), 'ep9_rt_cwd_'))), old = process.cwd(); \
         for (const d of 'ab') { fs.mkdirSync(path.join(top, d, 'dir'), { recursive: true }); fs.writeFileSync(path.join(top, d, 'f'), d); fs.writeFileSync(path.join(top, d, 'dir', d), ''); } \
         const calls = { \
           readFile: () => P.readFile('f', 'utf8'), readdir: async () => (await P.readdir('dir'))[0], \
           realpath: async () => path.basename(path.dirname(await P.realpath('f'))), \
           opendir: async () => { const d = await P.opendir('dir'), e = await d.read(); await d.close(); return e.name; }, \
           copyFile: async () => { await P.copyFile('f', 'c'); const d = 'ab'.split('').find((d) => fs.existsSync(path.join(top, d, 'c'))); fs.unlinkSync(path.join(top, d, 'c')); return d; }, \
           stream: () => new Promise((r) => fs.createReadStream('f', 'utf8').on('data', r)), \
           realpathCallback: () => new Promise((r) => fs.realpath('f', (e, at) => r(path.basename(path.dirname(at))))), \
           mkdtempDisposable: async () => { await (await P.mkdtempDisposable('t-')).remove(); return [...fs.readdirSync(path.join(top, 'a')), ...fs.readdirSync(path.join(top, 'b'))].join(''); }, \
         }; \
         const flag = new Int32Array(new SharedArrayBuffer(8)); \
         const code = `const fs = require('fs'), { parentPort, workerData: flag } = require('worker_threads'); \
           const out = []; fs.readFile('f', 'utf8', (e, s) => { out.push(s, require('path').basename(process.cwd())); parentPort.postMessage(out.join(' ')); }); \
           out.push(require('path').basename(process.cwd())); Atomics.store(flag, 0, 1); Atomics.notify(flag, 0); Atomics.wait(flag, 1, 0);`; \
         (async () => { \
           for (const k in calls) { process.chdir(path.join(top, 'a')); const p = calls[k](); process.chdir(path.join(top, 'b')); console.log(k, await p, path.basename(process.cwd())); } \
           process.chdir(path.join(top, 'a')); const w = new Worker(code, { eval: true, workerData: flag }); \
           const said = new Promise((r) => w.on('message', r)); Atomics.wait(flag, 0, 0); process.chdir(path.join(top, 'b')); \
           Atomics.store(flag, 1, 1); Atomics.notify(flag, 1); console.log('worker', await said); \
           process.chdir(old); w.on('exit', () => fs.rmSync(top, { recursive: true })); \
         })();";
    let out = ep9rt(&["-e", src], &[]);
    let at = if cfg!(windows) { "a" } else { "b" };
    let mut want = String::new();
    for k in ["readFile", "readdir", "realpath", "opendir", "copyFile"] {
        want += &format!("{k} {at} b\n");
    }
    // (a stream opens its file one tick later)
    want += "stream b b\n";
    // (node makes this path absolute at the call on each system)
    want += "realpathCallback a b\n";
    // (the folder is where the call made it: nothing stays)
    want += "mkdtempDisposable dirfdirf b\n";
    want += &format!("worker a {at} b\n");
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), want.as_str(), "")
    );
}

/// An async call of `node:fs` right before the end is made, before the event `exit` and also in it, in a program
/// and in a worker. (`tests/e2e/fs/at_exit.js` has the calls that node always makes; it can lose those of a worker.)
#[test]
fn a_call_before_the_end_is_made() {
    let calls = "const w = (n) => fs.openSync(p(n), 'w'), no = () => fs.writeSync(1, 'no'); \
                 fs.unlink(p('f'), no); fs.write(w('w'), 'text', no); fs.copyFile(p('g'), p('c'), no); \
                 fs.promises.mkdir(p('d')).then(no); fs.promises.rm(p('t'), { recursive: true }).then(no); \
                 const fd = w('e'); fs.write(fd, 'call,', no); fs.write(fd, 'next,', no); \
                 process.on('exit', () => { fs.writeSync(fd, 'event,'); fs.write(fd, 'last', no); });";
    let src = format!(
        "const fs = require('fs'), path = require('path'), {{ Worker }} = require('worker_threads'); \
         const top = fs.mkdtempSync(path.join(require('os').tmpdir(), 'ep9_rt_end_')), dir = path.join(top, 'x'); \
         const show = (at) => fs.readdirSync(at, {{ withFileTypes: true }}).map((e) => e.name + (e.isFile() ? '=' + fs.readFileSync(path.join(at, e.name), 'utf8') : '/')).sort().join(' '); \
         const head = `const fs = require('fs'), p = (n) => require('path').join(${{JSON.stringify(dir)}}, n); {calls}`; \
         const ends = {{ exit: 'process.exit()', really: 'process.reallyExit(0)', throw: 'throw 1', reject: 'Promise.reject(1)' }}; \
         const job = head.slice(0, head.indexOf('const w =')) + `process.on('exit', () => Promise.resolve().then(() => fs.unlink(p('f'), () => {{}})))`; \
         (async () => {{ \
           for (const k in ends) for (const where of ['program', 'worker']) {{ \
             fs.mkdirSync(path.join(dir, 't'), {{ recursive: true }}); \
             for (const n of 'fg') fs.writeFileSync(path.join(dir, n), n); \
             if (where === 'program') require('child_process').spawnSync(process.execPath, ['-e', head + ends[k]], {{ stdio: ['ignore', 'inherit', 'ignore'] }}); \
             else await new Promise((r) => new Worker(head + ends[k], {{ eval: true }}).on('error', () => {{}}).on('exit', r)); \
             console.log(k, where, show(dir)); fs.rmSync(dir, {{ recursive: true }}); \
           }} \
           fs.mkdirSync(dir); fs.writeFileSync(path.join(dir, 'f'), 'f'); \
           await new Promise((r) => new Worker(job, {{ eval: true }}).on('exit', r)); \
           console.log('job', show(dir) === ''); \
           fs.rmSync(top, {{ recursive: true }}); \
         }})();"
    );
    let out = ep9rt(&["-e", &src], &[]);
    let mut want = String::new();
    for end in ["exit", "really", "throw", "reject"] {
        for place in ["program", "worker"] {
            let event = if end == "really" { "" } else { "event,last" };
            want += &format!("{end} {place} c=g d/ e=call,next,{event} g=g t/ w=text\n");
        }
    }
    // (a job behind the event 'exit' of a worker)
    want += "job true\n";
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), want.as_str(), "")
    );
}

/// `process.exit()` waits for a write to a pipe whose reader comes late (node waits too), and does not wait
/// for a FIFO that nobody opens (node waits without end).
#[cfg(unix)]
#[test]
fn the_exit_waits_for_a_write_and_not_for_a_fifo() {
    let src = "const fs = require('fs'); fs.write(1, 'x'.repeat(300000), () => console.log('no')); \
               setTimeout(() => { console.error('exit'); process.exit(3); }, 20);";
    let (code, out, err) = with_late_input(src, b"");
    assert_eq!(
        (code, out.len(), err.as_str()),
        (Some(3), 300_000, "exit\n")
    );

    let at = std::env::temp_dir().join(format!("ep9_rt_fifo_exit_{}", std::process::id()));
    let _ = std::fs::remove_file(&at);
    let made = Command::new("mkfifo").arg(&at).status().expect("mkfifo");
    assert!(made.success());
    for call in [
        "fs.open(at, 'r', no)",
        "fs.copyFile(at, at + '.copy', no)",
        "fs.readFile(at, no)",
    ] {
        for end in ["process.exit(3)", "setTimeout(() => process.exit(3), 20)"] {
            let src = format!(
                "const fs = require('fs'), at = {:?}, no = () => console.log('no'); console.error('on'); {call}; {end}",
                at.display().to_string()
            );
            let (code, out, _) = with_late_input(&src, b"");
            assert_eq!((code, out.as_str()), (Some(3), ""), "{call} {end}");
        }
    }
    std::fs::remove_file(&at).expect("the fifo");
}

/// `process.exit()` while a write waits for a slow reader: the limit is 10 seconds in which the reader takes nothing,
/// however long all of it takes. (node waits without end.)
#[test]
fn the_exit_waits_for_a_slow_reader_of_a_write() {
    use std::io::Read as _;
    use std::process::Stdio;
    use std::time::Duration;
    let src =
        "const fs = require('fs'); fs.write(1, Buffer.alloc(6e5, 'x'), () => {}); process.exit(3)";
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(["-e", src])
        .stdout(Stdio::piped())
        .spawn()
        .expect("run ep9rt");
    let mut from = child.stdout.take().expect("stdout");
    std::thread::sleep(Duration::from_secs(5));
    let mut part = [0; 4_096];
    let mut n = 0;
    for _ in 0..80 {
        n += from.read(&mut part).expect("a read");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut rest = Vec::new();
    from.read_to_end(&mut rest).expect("a read");
    assert_eq!(n + rest.len(), 600_000);
    assert_eq!(child.wait().expect("the end").code(), Some(3));
}

/// `process.exit()` where the stack is full: there is no room for the calls that wait, nor for the texts that wait in a
/// stream. Both are made on an empty stack, in their order.
#[test]
fn a_call_before_an_exit_at_the_end_of_the_stack_is_made() {
    let deep = "(function f() { try { f(); } catch { process.exit(3); } })()";
    let src = format!(
        "const fs = require('fs'), path = require('path'); \
         const top = fs.mkdtempSync(path.join(require('os').tmpdir(), 'ep9_rt_deep_')), p = (n) => path.join(top, n), no = () => {{}}; \
         if (process.env.EP9_DEEP) {{ \
           const p = (n) => path.join(process.env.EP9_DEEP, n), fd = fs.openSync(p('w'), 'w'); fs.rmdirSync(top); \
           fs.unlink(p('lock'), no); fs.write(fd, 'a', no); fs.write(fd, 'b', no); fs.close(fd, no); fs.promises.copyFile(p('w'), p('c')).then(no); \
           {deep}; \
         }} else {{ \
           fs.writeFileSync(p('lock'), ''); \
           const r = require('child_process').spawnSync(process.execPath, ['-e', process.env.EP9_SRC], {{ env: {{ ...process.env, EP9_DEEP: top }}, encoding: 'utf8' }}); \
           console.log(r.status, r.stderr, fs.readdirSync(top).sort().map((n) => n + '=' + fs.readFileSync(p(n), 'utf8')).join(' ')); \
           fs.rmSync(top, {{ recursive: true }}); \
         }}"
    );
    let out = ep9rt(&["-e", &src], &[("EP9_SRC", &src)]);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), "3  c=ab w=ab\n", "")
    );

    let texts = format!(
        "console.error('on'); process.stdout.write('x'.repeat(3e5)); process.stdout.write('A'); process.stdout.write('B'); {deep}"
    );
    let (code, out, _) = with_late_input(&texts, b"");
    assert_eq!((code, out.len()), (Some(3), 300_002));
    assert!(out.ends_with("xAB"));
}

/// On Windows, async `opendir('')` (promise and callback) captures call-time cwd before a
/// subsequent `process.chdir()` (isolated child process so `chdir` never races other tests,
/// and separate from Node's e2e twin where `toNamespacedPath('') === ''` races libuv).
#[cfg(windows)]
#[test]
fn win32_async_opendir_empty_captures_call_time_cwd() {
    let src = r#"
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
(async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-win-empty-dir-'));
  const orig = process.cwd();
  try {
    const d1 = path.join(root, 'd1');
    const d2 = path.join(root, 'd2');
    fs.mkdirSync(d1);
    fs.mkdirSync(d2);
    fs.writeFileSync(path.join(d1, 'from_d1.txt'), '1');
    fs.writeFileSync(path.join(d2, 'from_d2.txt'), '2');
    process.chdir(d1);
    const pDir = fs.promises.opendir('');
    const cbDirP = new Promise((res, rej) => fs.opendir('', (e, d) => (e ? rej(e) : res(d))));
    process.chdir(d2);
    const [dir1, dir2] = await Promise.all([pDir, cbDirP]);
    const e1 = dir1.readSync();
    const e2 = dir2.readSync();
    dir1.closeSync();
    dir2.closeSync();
    console.log(e1 && e1.name, e2 && e2.name);
  } finally {
    process.chdir(orig);
    fs.rmSync(root, { recursive: true, force: true });
  }
})();
"#;
    let out = ep9rt(&["-e", src], &[]);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), "from_d1.txt from_d1.txt\n", "")
    );
}
