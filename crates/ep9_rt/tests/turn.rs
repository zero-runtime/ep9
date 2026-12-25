//! T1.2 (a)-(e): the turn with the VM (lane L5 design 12.1). Each program runs through
//! `ep9_rt::run` (the isolate thread with a 64 MiB stack) with the virtual clock and the output
//! captured; (d) runs a `Runtime` on its own thread to read the keep table after the run.
//! Stage 1 has no `process.nextTick`: the programs push `[fn, ...args]` on `K.ticks`.
//! (f) and (g) run the `ep9rt` binary: tests/cli.rs.

use std::sync::{Arc, Mutex};

use ep9_rt::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

/// The keep table and a tick helper, as the programs use them.
const PRELUDE: &str = "const K = globalThis[Symbol.for('ep9.rt')];\n\
                       const tick = (f, ...a) => K.ticks.push([f, ...a]);\n";

fn opts(code: &str, kind: EntryKind, buf: &Arc<Mutex<Vec<u8>>>) -> RuntimeOptions {
    RuntimeOptions {
        entry: Entry::Eval {
            code: format!("{PRELUDE}{code}"),
            kind,
        },
        stdio: Stdio::Capture(Arc::clone(buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    }
}

/// Runs `code` (after [`PRELUDE`]); gives the exit status and the captured output.
fn run(code: &str, kind: EntryKind) -> (u8, String) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(opts(code, kind, &buf));
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    (status, out)
}

fn script(code: &str) -> (u8, String) {
    run(code, EntryKind::Script)
}

#[test]
fn a_ticks_run_before_promise_jobs_after_each_callback() {
    let (status, out) = script(
        "tick(print, 'tick 0');\n\
         Promise.resolve().then(() => print('promise 0'));\n\
         setTimeout(() => {\n\
           print('timeout');\n\
           Promise.resolve().then(() => { print('promise'); tick(print, 'tick from a job'); });\n\
           queueMicrotask(() => print('microtask'));\n\
           tick(() => { print('tick'); tick(print, 'tick from a tick'); });\n\
         }, 1);\n\
         setTimeout(() => print('timeout 2'), 1);\n\
         print('main');\n",
    );
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "main\ntick 0\npromise 0\ntimeout\ntick\ntick from a tick\npromise\nmicrotask\n\
             tick from a job\ntimeout 2\n"
        )
    );
}

#[test]
fn a_ticks_and_jobs_run_after_an_immediate_too() {
    let (status, out) = script(
        "setImmediate(() => {\n\
           Promise.resolve().then(() => print('promise'));\n\
           tick(print, 'tick');\n\
           print('immediate 1');\n\
         });\n\
         setImmediate(() => print('immediate 2'));\n",
    );
    assert_eq!(
        (status, out.as_str()),
        (0, "immediate 1\ntick\npromise\nimmediate 2\n")
    );
}

#[test]
fn b_a_job_that_throws_ends_the_run() {
    let (status, out) = script(
        "setTimeout(() => print('timer'), 1);\n\
         queueMicrotask(() => { tick(print, 'tick behind'); throw new Error('job threw'); });\n\
         queueMicrotask(() => print('job behind'));\n\
         print('main');\n",
    );
    assert_eq!(status, 1, "{out}");
    // The report: `[eval]:line:col: Uncaught Error: job threw`, then the stack.
    assert!(out.starts_with("main\n[eval]:"), "{out}");
    assert!(out.contains(": Uncaught Error: job threw\n"), "{out}");
    for never in ["timer", "tick behind", "job behind"] {
        assert!(!out.contains(never), "{never} ran: {out}");
    }
}

#[test]
fn b_a_callback_that_throws_ends_the_run_with_no_drain() {
    let (status, out) = script(
        "setTimeout(() => {\n\
           Promise.resolve().then(() => print('job of the callback'));\n\
           tick(print, 'tick of the callback');\n\
           throw new TypeError('callback threw');\n\
         }, 1);\n\
         setTimeout(() => print('later timer'), 2);\n\
         setImmediate(() => print('immediate'));\n",
    );
    assert_eq!(status, 1, "{out}");
    assert!(out.starts_with("immediate\n[eval]:"), "{out}");
    assert!(
        out.contains(": Uncaught TypeError: callback threw\n"),
        "{out}"
    );
    for never in ["job of the callback", "tick of the callback", "later timer"] {
        assert!(!out.contains(never), "{never} ran: {out}");
    }
}

#[test]
fn b_an_entry_that_throws_runs_its_jobs_once() {
    let (status, out) = script(
        "setTimeout(() => print('timer'), 1);\n\
         Promise.resolve().then(() => print('job'));\n\
         tick(print, 'tick');\n\
         throw new RangeError('entry threw');\n",
    );
    assert_eq!(status, 1, "{out}");
    assert!(
        out.starts_with("tick\njob\n") && out.contains("Uncaught RangeError: entry threw"),
        "{out}"
    );
    assert!(!out.contains("timer"), "{out}");
}

#[test]
fn c_an_unhandled_rejection_gives_status_1() {
    let (status, out) = script(
        "setTimeout(() => { Promise.reject(new Error('nobody caught this')); print('t1'); }, 1);\n\
         setTimeout(() => print('t2'), 2);\n",
    );
    assert_eq!(status, 1, "{out}");
    assert!(out.starts_with("t1\n[eval]:"), "{out}");
    assert!(
        out.contains(": Uncaught Error: nobody caught this"),
        "{out}"
    );
    assert!(!out.contains("t2"), "{out}");
    // A handler that comes in the same drain: no report.
    let (status, out) = script(
        "setTimeout(() => {\n\
           const p = Promise.reject(new Error('late'));\n\
           Promise.resolve().then(() => p.catch((e) => print('handled', e.message)));\n\
         }, 1);\n",
    );
    assert_eq!((status, out.as_str()), (0, "handled late\n"));
}

/// The keys of `K.cb`, the length of `K.ticks` and the objects in the table of the timers (`K.timers[3]`)
/// after the run.
fn keep_table_size(rt: &mut Runtime) -> (usize, f64, usize) {
    rt.isolate()
        .with_cx(|cx| {
            let key = cx.new_string("ep9.rt")?;
            let sym = cx.symbol_for(key)?;
            let g = cx.global();
            let k = cx.get(g, sym)?.as_object().expect("K");
            let cb = cx.get(k, "cb")?.as_object().expect("K.cb");
            let keys = cx.own_property_keys(cb)?;
            let n = cx.get(keys, "length")?.as_number().expect("a length");
            let ticks = cx.get(k, "ticks")?.as_object().expect("K.ticks");
            let t = cx.get(ticks, "length")?.as_number().expect("a length");
            let record = cx.get(k, "timers")?.as_object().expect("K.timers");
            let table = cx.get(record, "3")?.as_object().expect("K.timers[3]");
            let places = cx.get(table, "length")?.as_number().expect("a length") as u32;
            let mut held = 0;
            for i in 0..places {
                held += usize::from(cx.get(table, i.to_string().as_str())?.is_object());
            }
            Ok((n as usize, t, held))
        })
        .expect("the keep table reads")
}

#[test]
fn d_the_keep_table_is_empty_after_the_run() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let o = opts(
        "const a = setTimeout((x) => print('a', x), 1, 'arg');\n\
         const b = setTimeout(() => print('never'), 2);\n\
         clearTimeout(b);\n\
         setTimeout(() => { setTimeout(() => print('never'), 60000).unref(); }, 1);\n\
         let n = 0;\n\
         const i = setInterval(() => { n += 1; print('i', n); if (n === 3) clearInterval(i); }, 1);\n\
         setImmediate((x, y) => print('imm', x, y), 1, 2);\n\
         clearImmediate(setImmediate(() => print('never')));\n\
         tick(print, 'tick');\n",
        EntryKind::Script,
        &buf,
    );
    let (status, sizes) = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(o).expect("a runtime");
            let status = rt.run_main();
            (status, keep_table_size(&mut rt))
        })
        .expect("a thread")
        .join()
        .expect("no panic");
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!(
        (status, out.as_str()),
        (0, "tick\nimm 1 2\na arg\ni 1\ni 2\ni 3\n")
    );
    // (the one timer that waits and does not keep the loop alive)
    assert_eq!(sizes, (0, 0.0, 1));
}

#[test]
fn e_an_esm_entry_runs_its_promise_jobs_before_the_ticks() {
    // The module body runs in a job of the boot import (the VM's order: the checkpoint that
    // evaluates the module runs its promise jobs; the drain runs the ticks after it).
    let (status, out) = run(
        "tick(print, 'tick');\n\
         Promise.resolve().then(() => print('promise'));\n\
         print('sync');\n",
        EntryKind::Module,
    );
    assert_eq!((status, out.as_str()), (0, "sync\npromise\ntick\n"));
    // In a timer callback of a module, ticks come first again.
    let (status, out) = run(
        "setTimeout(() => {\n\
           Promise.resolve().then(() => print('promise'));\n\
           tick(print, 'tick');\n\
         }, 1);\n",
        EntryKind::Module,
    );
    assert_eq!((status, out.as_str()), (0, "tick\npromise\n"));
}

#[test]
fn timers_coerce_the_delay_and_pass_their_arguments() {
    let (status, out) = script(
        "setTimeout(() => print('2 as a string'), '2');\n\
         process.removeAllListeners('warning').on('warning', (w) => print(w.name));\n\
         setTimeout(() => print('-5 is 1'), -5);\n\
         setTimeout(() => print('NaN is 1'), NaN);\n\
         setTimeout(() => print('2**31 is 1'), 2 ** 31);\n\
         setTimeout(() => print('1.9 is 1'), 1.9);\n\
         setTimeout((a, b, c) => print('args', a, b, c), 3, 'x', 'y');\n\
         print(typeof setTimeout(() => {}, 1), setTimeout.length, setImmediate.length);\n",
    );
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "object 2 1\nTimeoutNegativeWarning\nTimeoutNaNWarning\nTimeoutOverflowWarning\n-5 is 1\nNaN is 1\n2**31 is 1\n1.9 is 1\n2 as a string\nargs x y undefined\n"
        )
    );
}

/// An Immediate that a program gives to `clearTimeout` as a timer, and the other way round: it ends, and
/// what waits behind it runs. (node's own lists break there: nothing behind it runs, and node does not
/// end.)
#[test]
fn an_object_of_one_timer_class_used_as_one_of_the_other() {
    let (status, out) = script(
        "const mixed = setImmediate(() => print('never'));\n\
         mixed._onTimeout = () => print('never');\n\
         clearTimeout(mixed);\n\
         setImmediate(() => print('next', mixed._destroyed));\n\
         const other = setTimeout(() => print('never'), 1);\n\
         other._onImmediate = () => print('never');\n\
         clearImmediate(other);\n\
         setTimeout(() => print('last', other._destroyed), 5);\n\
         const both = setImmediate(() => print('once'));\n\
         both._idleTimeout = 2 ** 31 - 1;\n\
         other.refresh.call(both);\n",
    );
    assert_eq!((status, out.as_str()), (0, "next true\nonce\nlast true\n"));
}

/// The table of the timers holds them as own elements: setters for indices on the prototypes of Array do
/// not get them. (node's own queue of the lists breaks there.)
#[test]
fn setters_for_indices_do_not_get_the_timers() {
    let (status, out) = script(
        "for (const proto of [Array.prototype, Object.prototype]) {\n\
           for (let i = 0; i < 4; i++) {\n\
             Object.defineProperty(proto, i, { get() {}, set() { print('a setter ran'); } });\n\
           }\n\
         }\n\
         const cleared = setTimeout(print, 1, 'never');\n\
         setTimeout(print, 1, 'timeout');\n\
         setImmediate(print, 'immediate');\n\
         clearTimeout(cleared);\n\
         const again = setInterval(() => { print('interval'); clearInterval(again); }, 20);\n",
    );
    let mut lines: Vec<&str> = out.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        (status, lines),
        (0, vec!["immediate", "interval", "timeout"])
    );
}

#[test]
fn a_callback_that_is_not_a_function_is_a_type_error() {
    // (the texts of node 24)
    for (call, received) in [
        ("setTimeout(1)", "type number (1)"),
        ("setInterval('x', 1)", "type string ('x')"),
        ("setImmediate({})", "an instance of Object"),
        ("queueMicrotask(null)", "null"),
    ] {
        let (status, out) = script(&format!(
            "try {{ {call}; }} catch (e) {{ print(e.name, e.code, e.message); }}"
        ));
        assert_eq!(
            (status, out),
            (
                0,
                format!(
                    "TypeError ERR_INVALID_ARG_TYPE The \"callback\" argument must be of type \
                     function. Received {received}\n"
                )
            ),
            "{call}"
        );
    }
}

#[test]
fn clear_functions_ignore_values_that_are_no_live_id() {
    let (status, out) = script(
        "clearTimeout(); clearTimeout(null); clearTimeout('1'); clearTimeout(1.5); clearTimeout(-1);\n\
         clearImmediate(12345); clearInterval({});\n\
         const id = setImmediate(() => print('imm'));\n\
         clearTimeout(id);\n\
         print('ok');\n",
    );
    assert_eq!((status, out.as_str()), (0, "ok\nimm\n"));
}

#[test]
fn queue_microtask_runs_in_fifo_order_with_promise_jobs() {
    let (status, out) = script(
        "queueMicrotask(() => print(1));\n\
         Promise.resolve().then(() => print(2));\n\
         queueMicrotask(() => print(3));\n",
    );
    assert_eq!((status, out.as_str()), (0, "1\n2\n3\n"));
}

#[test]
fn a_compile_error_of_the_entry_gives_status_1() {
    let (status, out) = script("let let = 1;");
    assert_eq!(status, 1, "{out}");
    assert!(out.starts_with("[eval]:"), "{out}");
    assert!(out.contains("SyntaxError"), "{out}");
}

#[test]
fn a_missing_entry_file_gives_status_2() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        entry: Entry::File("/nonexistent/ep9-rt-no-such-file.js".into()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        ..RuntimeOptions::default()
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!(status, 2, "{out}");
    assert!(out.starts_with("ep9rt: cannot read "), "{out}");
}

#[test]
fn the_real_clock_runs_timers_too() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let status = ep9_rt::run(RuntimeOptions {
        clock: ClockKind::Monotonic,
        ..opts(
            "setTimeout(() => print('b'), 20); setTimeout(() => print('a'), 1);",
            EntryKind::Script,
            &buf,
        )
    });
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!((status, out.as_str()), (0, "a\nb\n"));
}

/// Codex r1 F1: a termination from another thread (`TerminateHandle::terminate`, then
/// `Waker::wake`) ends the loop with status 1, whatever keeps it alive: an interval, a long
/// timer sleep in POLL, an interval beside an idle `Atomics.waitAsync` waiter (POLL waits in
/// slices then), a long timer beside a finite waiter (its `then` must not run). The real clock;
/// each runtime on its own thread, all at once.
#[test]
fn a_termination_from_another_thread_ends_the_loop() {
    use std::sync::mpsc;
    use std::time::Duration;
    let programs = [
        "setInterval(() => {}, 50);",
        "setTimeout(() => print('x'), 60000);",
        "Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0);\n\
         setInterval(() => {}, 50);",
        "Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1500)\n\
         .value.then((v) => print(v));\n\
         setTimeout(() => print('x'), 60000);",
    ];
    let mut runs = Vec::new();
    for code in programs {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let o = RuntimeOptions {
            clock: ClockKind::Monotonic,
            ..opts(code, EntryKind::Script, &buf)
        };
        let (htx, hrx) = mpsc::channel();
        let (stx, srx) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(o).expect("a runtime");
                htx.send((rt.isolate().terminate_handle(), rt.waker()))
                    .expect("the test waits");
                let _ = stx.send(rt.run_main());
            })
            .expect("a thread");
        let (term, waker) = hrx.recv().expect("the handles");
        runs.push((code, buf, term, waker, srx));
    }
    std::thread::sleep(Duration::from_millis(100));
    for (_, _, term, waker, _) in &runs {
        term.terminate();
        waker.wake();
    }
    for (code, buf, _, _, srx) in runs {
        let status = srx.recv_timeout(Duration::from_secs(10));
        let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        assert_eq!((status, out.as_str()), (Ok(1), ""), "{code}");
    }
}

/// RT call R3 (node's rule): a pending `Atomics.waitAsync` waiter does not keep the run alive.
/// node 26.14.0 prints `async true` and exits 0 at once; the `then` never runs. A waiter that
/// a timer's notify ends still resolves in that turn's drain. The real clock: the run must not
/// wait for the 2 s timeout.
#[test]
fn r3_a_waiter_does_not_keep_the_run_alive() {
    let started = std::time::Instant::now();
    let buf = Arc::new(Mutex::new(Vec::new()));
    let o = RuntimeOptions {
        clock: ClockKind::Monotonic,
        ..opts(
            "const r = Atomics.waitAsync(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 2000);\n\
             print('async', r.async);\n\
             r.value.then((v) => print('then', v));\n",
            EntryKind::Script,
            &buf,
        )
    };
    let status = ep9_rt::run(o);
    let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
    assert_eq!((status, out.as_str()), (0, "async true\n"));
    assert!(
        started.elapsed() < std::time::Duration::from_millis(1500),
        "the run waited for the waiter: {:?}",
        started.elapsed()
    );
    let (status, out) = script(
        "const ia = new Int32Array(new SharedArrayBuffer(4));\n\
         Atomics.waitAsync(ia, 0, 0, 2000).value.then((v) => print('then', v));\n\
         setTimeout(() => print('notify', Atomics.notify(ia, 0)), 5);\n",
    );
    assert_eq!((status, out.as_str()), (0, "notify 1\nthen ok\n"));
}

/// RT call C1 (stage 3): `process.exit(n)` stores n before it terminates the isolate, so n is
/// the status (its low 8 bits): in the entry, in a timer callback (an interval keeps the loop
/// alive), in a job and in an `exit` listener; nothing after the call runs. A termination from
/// another thread keeps status 1 (`a_termination_from_another_thread_ends_the_loop`).
#[test]
fn c1_the_code_of_process_exit_wins() {
    for (code, want, printed) in [
        ("process.exit(5); print('never');", 5, ""),
        (
            "setInterval(() => {}, 1000);\n\
             setTimeout(() => { print('t'); process.exit(6); print('never'); }, 1);",
            6,
            "t\n",
        ),
        (
            "Promise.resolve().then(() => process.exit(257)).then(() => print('never'));",
            1,
            "",
        ),
        (
            "process.on('exit', (c) => { print('exit', c); process.exit(9); });\n\
             process.exitCode = 2;",
            9,
            "exit 2\n",
        ),
        ("process.exitCode = -1;", 255, ""),
        ("process.exitCode = 3; process.exit();", 3, ""),
    ] {
        let (status, out) = script(code);
        assert_eq!((status, out.as_str()), (want, printed), "{code}");
    }
}

/// H40 rule 2, the listener form (stage 3): an `uncaughtException` listener takes a throw of a
/// callback, a tick and a job, and the work behind each still runs.
#[test]
fn b_an_uncaught_exception_listener_keeps_the_run_going() {
    let (status, out) = script(
        "process.on('uncaughtException', (e, o) => print('caught', e.message, o));\n\
         setTimeout(() => { throw new Error('t1'); }, 1);\n\
         setTimeout(() => print('t2'), 2);\n\
         process.nextTick(() => { throw new Error('k1'); });\n\
         process.nextTick(() => print('k2'));\n\
         queueMicrotask(() => { throw new Error('j1'); });\n\
         queueMicrotask(() => print('j2'));\n",
    );
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            "caught k1 uncaughtException\nk2\ncaught j1 uncaughtException\nj2\n\
             caught t1 uncaughtException\nt2\n"
        )
    );
}

/// node's status after an uncaught error or an unhandled rejection (no `uncaughtException`
/// listener): the low 8 bits of `process.exitCode`, 1 if it is not set, so an `exit` listener
/// that sets it changes the status (M: node 24.22.1 gives 5, 1 and 0 for these 3 listeners).
/// This holds in every guarded turn: the `-e` entry (`EntryKind::Auto`) and every turn after
/// turn 0. The `--script` entry turn keeps status 1 (the ep9 CLI form).
#[test]
fn an_exit_listener_sets_the_status_after_an_uncaught_error() {
    let five = "process.on('exit', () => { process.exitCode = 5; });\n";
    let unset = "process.on('exit', () => { process.exitCode = undefined; });\n";
    let wraps = "process.on('exit', () => { process.exitCode = 256; });\n";
    let throws = "throw new Error('x');";
    let rejects = "Promise.reject(new Error('r'));";
    let later_throws = "setTimeout(() => { throw new Error('x'); }, 1);";
    let later_rejects = "setTimeout(() => Promise.reject(new Error('r')), 1);";
    let (auto, script) = (EntryKind::Auto, EntryKind::Script);
    for (listener, body, kind, want) in [
        (five, throws, auto, 5),
        (five, rejects, auto, 5),
        (unset, throws, auto, 1),
        (wraps, rejects, auto, 0),
        (five, later_throws, script, 5),
        (five, later_rejects, script, 5),
        (five, throws, script, 1),
        (five, rejects, script, 1),
    ] {
        let code = format!("{listener}{body}\n");
        let (status, _) = run(&code, kind);
        assert_eq!(status, want, "{code}");
    }
}
