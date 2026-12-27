//! Signals that another process sends (the programs of tests/e2e get none). The terminal and its keys: stdio.rs.
//!
//! ```text
//!  the parent (this file)       the child: ep9rt -e <text>
//!    waits for "ready"    ◄─     process.stdout
//!    kill -TERM           ─►     process.on('SIGTERM') while the program waits, runs JS, or ends
//!    the rest, the status ◄─     its output, and the status or the signal that ended it
//! ```
//!
//! Every expected text and status is what node 24.22.1 gives; where ep9 differs the test says so.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// The status of a program: its code, or the signal that ended it.
type End = Result<i32, i32>;

const TERM: End = Err(15);

struct Program {
    child: Child,
    _to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
}

impl Program {
    /// Runs `text` until it has written "ready".
    fn new(text: &str) -> Program {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
        let c = c.args(["-e", text]).stderr(Stdio::null());
        let c = c.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = c.spawn().expect("a child");
        let from = BufReader::new(child.stdout.take().expect("stdout"));
        let _to = child.stdin.take();
        let mut p = Program { child, _to, from };
        p.until("ready");
        p
    }

    fn until(&mut self, what: &str) {
        let mut line = String::new();
        self.from.read_line(&mut line).expect("a line");
        assert_eq!(line.trim_end(), what);
    }

    /// Sends `kill -name`; to the whole group of the child if `group`.
    fn send(&self, name: &str) {
        let pid = self.child.id().to_string();
        let r = Command::new("kill").args([name, &pid]).status();
        assert!(r.expect("kill").success(), "{name}");
    }

    /// The status, if the end comes within `limit` seconds.
    fn end(&mut self, limit: u64) -> End {
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("a state") {
                break status;
            }
            if start.elapsed() > Duration::from_secs(limit) {
                self.child.kill().expect("a kill");
                panic!("no end after {limit} s");
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        (status.code()).ok_or_else(|| status.signal().expect("a signal"))
    }

    /// What it writes until its end, and the status.
    fn rest(mut self) -> (String, End) {
        let mut rest = String::new();
        self.from.read_to_string(&mut rest).expect("the rest");
        let end = self.end(60);
        (rest.trim_end().replace('\n', "|"), end)
    }
}

fn wait(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// A signal ends each kind of wait of the loop. With no listener, and with one that is gone, it ends the process.
#[test]
fn a_signal_ends_each_kind_of_wait() {
    const ON: &str = "process.on('SIGTERM', (...a) => {
        console.log(...a, process.listenerCount('SIGTERM')); process.exit(4); });";
    const OFF: &str =
        "process.on('SIGTERM', f); function f() {} process.removeListener('SIGTERM', f);";
    for kind in [
        "setInterval(() => {}, 1e6)",
        "Ep9.serve({ port: 0, fetch: () => new Response('x') })",
        "process.stdin.resume()",
        "Ep9.serve({ port: 0, fetch() {} }); setInterval(() => {}, 1e6)",
        "setImmediate(function f() { setImmediate(f); })",
        "const { Worker } = require('worker_threads'); new Worker('for (;;);', { eval: true })",
    ] {
        for (first, want) in [
            (ON, ("SIGTERM 15 1", Ok(4))),
            (OFF, ("", TERM)),
            ("", ("", TERM)),
        ] {
            let p = Program::new(&format!("{first} {kind}; console.log('ready')"));
            wait(60);
            p.send("-TERM");
            let (rest, end) = p.rest();
            assert_eq!((&*rest, end), want, "{kind} {first}");
        }
    }
}

/// A signal that comes while JS runs, or while the program waits in a call, has its turn behind it: with one event for
/// each signal, before the timers and immediates. With no listener it ends the process at once.
#[test]
fn a_signal_waits_for_the_end_of_a_turn() {
    const BUSY: &str = "const t = Date.now(); while (Date.now() - t < 900);";
    const SYNC: &str = "require('child_process').spawnSync('sleep', ['0.9']);";
    const WAIT: &str = "Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 900);";
    for turn in [BUSY, SYNC, WAIT] {
        let program = |first: &str| {
            Program::new(&format!(
                "{first} setImmediate(() => {{ console.log('immediate'); process.exit(); }});
                 console.log('ready'); {turn} console.log('turn')"
            ))
        };
        let p = program(
            "let n = 0; process.on('SIGTERM', () => console.log('term', ++n));
             process.on('SIGUSR2', () => console.log('usr2'));",
        );
        // (one process for all three: on a busy machine the start of each one takes a while)
        let pid = p.child.id();
        let three =
            format!("kill -TERM {pid}; sleep 0.1; kill -USR2 {pid}; sleep 0.1; kill -TERM {pid}");
        let r = Command::new("sh").args(["-c", &three]).status();
        assert!(r.expect("sh").success());
        let want = "turn|term 1|usr2|term 2|immediate".to_owned();
        assert_eq!(p.rest(), (want, Ok(0)), "{turn}");
        let p = program("");
        wait(100);
        p.send("-TERM");
        assert_eq!(p.rest(), (String::new(), TERM), "{turn}");
    }
}

/// A signal that the program sends to itself is there before the immediates that it queues after it, each time; and
/// more of them than can wait at one time (4,096), one after the other, all have their turn.
#[test]
fn a_signal_to_itself() {
    let p = Program::new(
        "let n = 0, late = 0; console.log('ready');
         process.on('SIGUSR2', () => n++);
         setImmediate(function send() {
           const before = n; process.kill(process.pid, 'SIGUSR2');
           setImmediate(() => { late += n === before; if (n + late < 6000) send(); else {
             console.log(n, late); process.exit(); } }); });",
    );
    assert_eq!(p.rest(), ("6000 0".to_owned(), Ok(0)));

    // In one turn: 4,096 of them wait (the pipe of libuv has that room), and it goes on after.
    let p = Program::new(
        "let n = 0; process.on('SIGUSR2', () => n++); console.log('ready');
         for (let i = 0; i < 9000; i++) process.kill(process.pid, 'SIGUSR2');
         setImmediate(() => { const all = n; process.kill(process.pid, 'SIGUSR2');
           setImmediate(() => { console.log(all, n - all); process.exit(); }); });",
    );
    assert_eq!(p.rest(), ("4096 1".to_owned(), Ok(0)));
}

/// The order of node beside other events: a signal that a message sends comes behind the one that waited already, and
/// before the immediates; a listener that goes with its signal waits one more round of the loop for the others; and
/// after a listener that throws, its ticks and jobs run behind the next event.
#[test]
fn signals_beside_other_events() {
    let run = |text: &str| {
        let p = Program::new(&format!(
            "const say = (...a) => console.log(...a), send = (s) => process.kill(process.pid, s);
             process.on('SIGUSR2', () => say('usr2')); console.log('ready'); {text}"
        ));
        p.rest()
    };
    let port = "process.on('SIGHUP', () => say('hup')); setImmediate(() => say('immediate'));
         const { port1, port2 } = new (require('worker_threads').MessageChannel)();
         port2.on('message', () => { say('port'); send('SIGUSR2'); }); port2.unref();
         send('SIGHUP'); port1.postMessage(1);";
    let want = "port|hup|usr2|immediate".to_owned();
    assert_eq!(run(port), (want, Ok(0)));
    let gone = "const f = () => say('never'); setImmediate(() => { process.on('SIGHUP', f); send('SIGHUP'); send('SIGUSR2');
         process.off('SIGHUP', f); });";
    assert_eq!(run(gone), ("usr2".to_owned(), Ok(0)));
    // (200 times, and the signals come right before the watch ends: they can still be in the queue of the handler)
    let gone = "process.removeAllListeners('SIGUSR2'); let n = 0; const f = () => say('never');
         process.prependListener('removeListener', (s) => { if (s === 'SIGHUP') { send('SIGUSR2'); send('SIGHUP'); } });
         const round = () => { process.on('SIGHUP', f); process.off('SIGHUP', f); };
         process.on('SIGUSR2', () => { if (++n < 200) setImmediate(round); }); process.on('exit', () => say(n)); setImmediate(round);";
    assert_eq!(run(gone), ("200".to_owned(), Ok(0)));
    let throws = "process.on('uncaughtException', (e) => say(e.message)); let n = 0;
         process.on('SIGHUP', () => { say('hup', ++n); process.nextTick(() => say('tick'));
           Promise.resolve().then(() => say('job')); if (n === 1) throw new Error('x'); });
         setImmediate(() => {}); send('SIGHUP'); send('SIGHUP');";
    let want = "hup 1|x|hup 2|tick|tick|job|job".to_owned();
    assert_eq!(run(throws), (want, Ok(0)));
    // (the last signal: before the immediates, also those that a tick makes)
    let throws = "process.on('uncaughtException', (e) => say(e.message));
         process.on('SIGHUP', () => { process.nextTick(() => { say('tick'); setImmediate(() => say('immediate 2')); });
           Promise.resolve().then(() => say('job')); throw new Error('x'); });
         setImmediate(() => { say('immediate'); setImmediate(() => say('immediate 3')); }); send('SIGHUP');";
    let want = "x|tick|job|immediate|immediate 2|immediate 3".to_owned();
    assert_eq!(run(throws), (want, Ok(0)));
}

/// `process.once`, the removal, and the way of the package `signal-exit`: the program takes its listeners away and
/// sends the signal to itself, so its parent sees the signal.
#[test]
fn the_default_action_comes_back() {
    let mut p = Program::new(
        "process.once('SIGTERM', () => console.log('once'));
         setInterval(() => {}, 1e6); console.log('ready')",
    );
    p.send("-TERM");
    p.until("once");
    p.send("-TERM");
    assert_eq!(p.rest(), (String::new(), TERM));

    let p = Program::new(
        "process.on('SIGTERM', function f() {
           console.log('clean up'); process.off('SIGTERM', f); process.kill(process.pid, 'SIGTERM');
           console.log('never'); });
         process.on('exit', () => console.log('never'));
         setInterval(() => {}, 1e6); console.log('ready')",
    );
    p.send("-TERM");
    assert_eq!(p.rest(), ("clean up".to_owned(), TERM));
}

/// Signals belong to the main thread: a listener of a worker is taken and never called, and it changes nothing.
#[test]
fn a_worker_gets_no_signal() {
    const WORKER: &str = "const { Worker } = require('worker_threads');
        const w = new Worker(`process.on('SIGTERM', () => console.log('never')); process.on('SIGKILL', () => {});
          process.removeAllListeners('SIGTERM'); process.on('SIGTERM', () => console.log('never'));
          require('worker_threads').parentPort.postMessage(process.listenerCount('SIGTERM'));
          setInterval(() => {}, 1e6)`, { eval: true });";
    for (main, want) in [
        (
            "process.on('SIGTERM', () => { console.log('main'); process.exit(3); });",
            ("main", Ok(3)),
        ),
        ("", ("", TERM)),
    ] {
        let mut p = Program::new(&format!(
            "{main} {WORKER} w.on('message', (n) => console.log('count', n)); console.log('ready')"
        ));
        p.until("count 1");
        p.send("-TERM");
        let (rest, end) = p.rest();
        assert_eq!((&*rest, end), want);
    }
}

/// The end of a program: a signal does not change its status if the program has a listener.
#[test]
fn a_signal_in_the_end_of_the_program() {
    for (first, want) in [
        (
            "process.on('SIGTERM', () => console.log('never'));",
            ("last", Ok(3)),
        ),
        ("", ("", TERM)),
    ] {
        let p = Program::new(&format!(
            "{first} process.on('exit', () => {{ console.log('ready');
               const t = Date.now(); while (Date.now() - t < 500); console.log('last'); }}); process.exit(3)"
        ));
        wait(50);
        p.send("-TERM");
        let (rest, end) = p.rest();
        assert_eq!((&*rest, end), want);
    }
}

/// A program that ended writes to a reader that takes nothing: ep9 waits 10 seconds for it (node: without end). A
/// signal makes the wait short: with a listener the status stays, with none it is the signal. A reader that takes
/// something gets all of it.
#[test]
fn a_signal_ends_the_wait_for_a_reader() {
    const STREAM: &str = "process.stdout.write('x'.repeat(3e6));";
    const FILE: &str = "require('fs').write(1, 'x'.repeat(3e6), () => {});";
    const WORKER: &str = "const { Worker } = require('worker_threads');
        new Worker('setInterval(() => {}, 1e6)', { eval: true }); process.stdout.write('x'.repeat(3e6));";
    let mut all = Vec::new();
    for write in [STREAM, FILE, WORKER] {
        for listener in [true, false] {
            all.push(std::thread::spawn(move || {
                let on = "process.on('SIGTERM', () => console.log('never'));";
                let first = if listener { on } else { "" };
                let mut p = Program::new(&format!(
                    "{first} console.log('ready'); {write} setTimeout(() => process.exit(5), 100)"
                ));
                // (a signal before the end is for the listener)
                wait(1500);
                p.send("-TERM");
                let want = if listener { Ok(5) } else { TERM };
                assert_eq!(p.end(6), want, "{write} {listener}");
            }));
        }
    }
    for case in all {
        case.join().expect("a case");
    }

    let mut p = Program::new(
        "process.on('SIGTERM', () => process.exit(7)); process.on('exit', () => {
           console.log('exit'); process.stdout.write('x'.repeat(2e6)); });
         setInterval(() => {}, 1e6); console.log('ready')",
    );
    p.send("-TERM");
    p.until("exit");
    let (mut n, mut part) = (0, vec![0; 16384]);
    for i in 0.. {
        match p.from.read(&mut part).expect("a read") {
            0 => break,
            more => n += more,
        }
        if i == 30 {
            p.send("-TERM");
        }
        wait(5);
    }
    assert_eq!((n, p.end(60)), (2_000_000, Ok(7)));
}

/// Nobody reads stdout, and stderr has a slow reader. Each of them has a wait of its own, so a signal, which ends the first
/// one, takes nothing from the other: also with a worker, where a thread waits, and with one that hangs in `print` and has
/// the lock of std's stdout.
#[test]
fn a_reader_of_stderr_beside_a_stdout_that_nobody_reads() {
    const BOTH: &str =
        "process.stdout.write('x'.repeat(3e6)); process.stderr.write('y'.repeat(6e5));";
    const EXIT: &str = "setTimeout(() => process.exit(5), 200);";
    let worker = |code: &str| {
        format!(
            "const {{ Worker }} = require('worker_threads'); const w = new Worker(`{code}`, {{ eval: true }});"
        )
    };
    let hangs = "require('worker_threads').parentPort.postMessage(1); print('x'.repeat(1 << 20))";
    let cases = [
        format!("{BOTH} {EXIT}"),
        format!("{} {BOTH} {EXIT}", worker("setInterval(() => {}, 1e6)")),
        format!(
            "process.stderr.write('y'.repeat(6e5)); {} w.on('message', () => {{ {EXIT} }});",
            worker(hangs)
        ),
    ];
    let cases = cases.map(|program| {
        std::thread::spawn(move || {
            let text =
                format!("process.on('SIGTERM', () => {{}}); console.log('ready'); {program}");
            let mut c = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
            c.args(["-e", &text]).stdin(Stdio::null());
            let mut child =
                (c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()).expect("a child");
            let mut err = child.stderr.take().expect("stderr");
            let (from, _to) = (BufReader::new(child.stdout.take().expect("stdout")), None);
            let mut p = Program { child, _to, from };
            p.until("ready");
            // (a worker that hangs has 2 seconds, and then the program waits for the readers)
            wait(3500);
            let (mut all, mut part) = (0, vec![0; 8192]);
            for i in 0.. {
                match err.read(&mut part).expect("a read") {
                    0 => break,
                    n => all += n,
                }
                // (not in the last part, which the pipe takes at once: a debug build drops the runtime then, and its
                // watches with it)
                if [5, 15, 25].contains(&i) {
                    p.send("-TERM");
                }
                wait(20);
            }
            assert_eq!((all, p.end(20)), (600_000, Ok(5)), "{program}");
        })
    });
    for case in cases {
        case.join().expect("a case");
    }
}

/// Not each signal asks for the end: a terminal with a new size, or the end of a child, takes no time from the reader.
/// (`process.stderr` of a terminal listens to SIGWINCH, and stdout can go to a pager meanwhile.)
#[test]
fn a_new_size_does_not_cut_the_last_text() {
    let mut p = Program::new(
        "for (const s of ['SIGWINCH', 'SIGCHLD', 'SIGUSR2']) process.on(s, () => {}); console.log('ready');
         process.stdout.write('x'.repeat(3e6)); setTimeout(() => process.exit(5), 100)",
    );
    wait(600);
    for name in ["-WINCH", "-CHLD", "-USR2"] {
        p.send(name);
    }
    wait(900);
    let mut rest = Vec::new();
    p.from.read_to_end(&mut rest).expect("the rest");
    assert_eq!((rest.len(), p.end(60)), (3_000_000, Ok(5)));
}

/// A signal and the end of a child, both in one long turn: Linux gives them in the order in which they came, macOS
/// gives the end first.
#[test]
fn the_end_of_a_child_beside_a_signal() {
    let run = |time: &str| {
        let p = Program::new(&format!(
            "process.on('SIGTERM', () => console.log('term'));
             const c = require('child_process').spawn('sleep', ['{time}'], {{ stdio: 'ignore' }});
             c.on('exit', () => {{ console.log('exit'); setTimeout(() => process.exit(), 50); }});
             c.on('spawn', () => {{ console.log('ready');
               const t = Date.now(); while (Date.now() - t < 1500); console.log('turn'); }})"
        ));
        wait(500);
        p.send("-TERM");
        p.rest()
    };
    let first = "turn|exit|term".to_owned();
    let behind = match cfg!(target_os = "macos") {
        true => first.clone(),
        false => "turn|term|exit".to_owned(),
    };
    assert_eq!(run("0.05"), (first, Ok(0)));
    assert_eq!(run("1"), (behind, Ok(0)));
}

/// A child of a program that listens has the default actions.
#[test]
fn a_child_has_the_default_actions() {
    let p = Program::new(
        "process.on('SIGTERM', () => console.log('never')); process.on('SIGHUP', () => {});
         console.log('ready');
         const { spawnSync, spawn } = require('child_process');
         for (const s of ['TERM', 'HUP']) {
           const r = spawnSync('sh', ['-c', `kill -${s} $$; echo alive`]); console.log(r.signal, String(r.stdout));
         }
         spawn('sh', ['-c', 'kill -TERM $$; echo alive']).on('exit', (c, s) => console.log(c, s))",
    );
    let want = "SIGTERM |SIGHUP |null SIGTERM".to_owned();
    assert_eq!(p.rest(), (want, Ok(0)));
}
