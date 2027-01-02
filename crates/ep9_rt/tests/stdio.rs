//! The standard streams of a whole process: what the programs of tests/e2e cannot test, because their
//! harness has one kind of file for each stream.
//!
//! ```text
//!  the parent (this file)                          the child: ep9rt -e <text>
//!    a pipe, a file, nothing, a closed end    ─►     process.stdin, process.stdout, process.stderr
//!    a slow reader, one that never reads      ◄─     write, console.log, the end of the process
//!    terminal.py: a terminal                  ◄─►    node:tty, colors, raw mode, ctrl+c, the window size
//! ```
//!
//! Every expected text is what node 24.22.1 gives; where ep9 differs the test says so.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

const EP9RT: &str = env!("CARGO_BIN_EXE_ep9rt");

/// `ep9rt -e text`, with no variable that changes colors.
fn ep9rt(text: &str) -> Command {
    let mut c = Command::new(EP9RT);
    c.args(["-e", text]);
    for v in ["FORCE_COLOR", "NO_COLOR", "NODE_DISABLE_COLORS", "TERM"] {
        c.env_remove(v);
    }
    c
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn lines(o: &Output) -> String {
    text(&o.stdout).trim_end().replace('\n', "|")
}

/// The end of `child`, and all that it wrote; a child that runs for more than 60 seconds fails the test.
///
/// A test that takes the time uses [`status_of`]: the pipes can end later than the child. On macOS std opens a pipe and
/// closes it for other programs in two steps, so a child that another thread starts between the two holds it as well.
fn end_of(mut child: Child) -> Output {
    status_of(&mut child);
    child.wait_with_output().expect("an output")
}

/// The status of `child` as soon as it ends.
fn status_of(child: &mut Child) -> ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("a state") {
            return status;
        }
        if start.elapsed() > Duration::from_secs(60) {
            child.kill().expect("a kill");
            panic!("the child did not end: {:?}", child.wait());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> TempFile {
        let name = format!("ep9-rt-stdio-{name}-{}", std::process::id());
        TempFile(std::env::temp_dir().join(name))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn the_class_of_each_stream() {
    const SHOW: &str = "const t = (s) => `${s.constructor.name} ${s._type} ${s.isTTY} ${s.fd}`;
        process.stderr.write([process.stdin, process.stdout].map(t).join() + '\\n')";
    let run = |stdin: Stdio, stdout: Stdio| {
        let mut c = ep9rt(SHOW);
        let c = c.stdin(stdin).stdout(stdout).stderr(Stdio::piped());
        let o = end_of(c.spawn().expect("a child"));
        assert!(o.status.success(), "{o:?}");
        text(&o.stderr)
    };
    assert_eq!(
        run(Stdio::piped(), Stdio::piped()),
        "Socket undefined undefined 0,Socket pipe undefined 1\n"
    );
    let file = TempFile::new("class");
    let out = File::create(&file.0).expect("a file");
    let input = File::open(&file.0).expect("a file");
    let want = "ReadStream undefined undefined 0,SyncWriteStream fs undefined 1\n";
    assert_eq!(run(input.into(), out.into()), want);
    assert_eq!(run(Stdio::null(), Stdio::null()), want);
}

/// A program that prints what comes from stdin.
const READ: &str = "const { stdin } = process;
    stdin.on('data', (d) => console.log('data', String(d).trim()));
    stdin.on('end', () => console.log('end'));
    stdin.on('close', () => console.log('close'));";

#[test]
fn stdin_gives_its_parts_then_the_end() {
    let mut c = ep9rt(READ);
    let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped());
    c = c.stderr(Stdio::piped());
    let mut child = c.spawn().expect("a child");
    let mut to = child.stdin.take().expect("stdin");
    let mut from = BufReader::new(child.stdout.take().expect("stdout"));
    for part in ["one", "two", "three"] {
        // (one write: two of them can be two events)
        let bytes = format!("{part}\n");
        to.write_all(bytes.as_bytes()).expect("a write");
        let mut line = String::new();
        from.read_line(&mut line).expect("a line");
        assert_eq!(line.trim_end(), format!("data {part}"));
    }
    drop(to);
    let mut rest = String::new();
    from.read_to_string(&mut rest).expect("the rest");
    assert_eq!(rest.replace("\r\n", "\n"), "end\nclose\n");
    assert!(end_of(child).status.success());

    // A file has the same events, and no 'close' (the file number stays open).
    let file = TempFile::new("input");
    std::fs::write(&file.0, "all of it\n").expect("a file");
    let mut c = ep9rt(READ);
    let c = c.stdin(File::open(&file.0).expect("a file"));
    assert_eq!(lines(&c.output().expect("a run")), "data all of it|end");
    let mut c = ep9rt(READ);
    assert_eq!(
        lines(&c.stdin(Stdio::null()).output().expect("a run")),
        "end"
    );

    // for await, and a large input.
    let file = TempFile::new("large");
    let large: Vec<u8> = (0..400_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&file.0, &large).expect("a file");
    for as_pipe in [false, true] {
        let mut c = ep9rt(
            "(async () => { const all = []; for await (const c of process.stdin) all.push(c);
             const b = Buffer.concat(all); let bad = 0;
             for (let i = 0; i < b.length; i++) if (b[i] !== i % 251) bad++;
             console.log(b.length, bad); })()",
        );
        c.stdout(Stdio::piped());
        let child = if as_pipe {
            let mut child = c.stdin(Stdio::piped()).spawn().expect("a child");
            let mut to = child.stdin.take().expect("stdin");
            to.write_all(&large).expect("a write");
            child
        } else {
            let input = File::open(&file.0).expect("a file");
            c.stdin(input).spawn().expect("a child")
        };
        assert_eq!(lines(&end_of(child)), "400000 0", "pipe: {as_pipe}");
    }
}

/// Only a stream that reads and has a reference keeps the process alive.
#[test]
fn a_stdin_that_nobody_reads_holds_nothing() {
    for program in [
        "process.stdin; console.log('ends')",
        "process.stdin.on('data', () => {}); process.stdin.unref(); console.log('ends')",
        "process.stdin.on('data', () => {}); setTimeout(() => process.stdin.pause(), 20); console.log('ends')",
        "process.stdin.once('data', () => {}); process.stdin.destroy(); console.log('ends')",
        "process.stdin.resume(); setTimeout(() => { console.log('ends'); process.exit(); }, 20)",
    ] {
        let mut c = ep9rt(program);
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("a child");
        // (the pipe stays open until the child has ended)
        let to = child.stdin.take();
        let o = end_of(child);
        drop(to);
        assert_eq!(
            (o.status.code(), &*lines(&o)),
            (Some(0), "ends"),
            "{program}"
        );
    }
}

/// A pause ends a wait for input: what comes later stays for the next reader.
#[test]
fn a_pause_and_a_resume_lose_nothing() {
    let mut c = ep9rt(
        "const got = []; const { stdin } = process;
         stdin.on('data', (d) => { got.push(String(d).trim()); stdin.pause(); console.log('paused');
             setTimeout(() => stdin.resume(), 30); });
         stdin.on('end', () => console.log(got.join('').length))",
    );
    let c = c.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = c.spawn().expect("a child");
    let mut to = child.stdin.take().expect("stdin");
    let mut from = BufReader::new(child.stdout.take().expect("stdout"));
    for _ in 0..4 {
        to.write_all(b"12345\n").expect("a write");
        let mut line = String::new();
        from.read_line(&mut line).expect("a line");
        assert_eq!(line.trim_end(), "paused");
    }
    drop(to);
    let mut rest = String::new();
    from.read_to_string(&mut rest).expect("the rest");
    assert_eq!(rest.trim_end(), "20");
    assert!(end_of(child).status.success());
}

/// A program that takes its input slowly: the thread that reads has more than two parts for it.
#[test]
fn a_slow_reader_of_stdin_gets_everything() {
    for program in [
        "i.on('data', (d) => { n += d.length; if (++k === 1) { i.pause(); setTimeout(() => i.resume(), 50); } })",
        "i.on('data', (d) => { n += d.length; }); setTimeout(() => { i.pause(); setTimeout(() => i.resume(), 30); }, 1)",
        "i.on('data', (d) => { n += d.length; i.pause(); setTimeout(() => i.resume(), 5); })",
        "(async () => { for await (const c of i) { n += c.length; await new Promise((r) => setTimeout(r, 5)); } })()",
        "(async () => { for await (const c of i) { n += c.length; if (++k === 1) await new Promise((r) => setTimeout(r, 50)); } })()",
        "const { Writable } = require('stream');
         i.pipe(new Writable({ write(c, e, done) { n += c.length; setTimeout(done, 3); } }))",
    ] {
        let mut c = ep9rt(&format!(
            "let n = 0, k = 0; const i = process.stdin; {program}; process.on('exit', () => console.log(n))"
        ));
        let c = c.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = c.spawn().expect("a child");
        let mut to = child.stdin.take().expect("stdin");
        let writer = std::thread::spawn(move || to.write_all(&[b'a'; 500_000]));
        assert_eq!(lines(&end_of(child)), "500000", "{program}");
        writer.join().expect("the writer").expect("a write");
    }
}

/// Writes 3 MB, and shows on stderr what the program sees of it.
const BIG: &str = "const s = process.stdout; const log = [];
    log.push(s.write('x'.repeat(3e6), () => log.push('written')));
    s.on('drain', () => log.push('drain')); log.push(s.writableLength > 0);
    setTimeout(() => { log.push('timer'); console.error('timer'); }, 1);
    process.on('exit', () => console.error(log.join()));";

#[test]
fn a_large_write_to_a_slow_reader_does_not_stop_the_program() {
    let mut c = ep9rt(BIG);
    let c = c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().expect("a child");
    let mut from = child.stdout.take().expect("stdout");
    let mut err = BufReader::new(child.stderr.take().expect("stderr"));
    let mut line = String::new();
    if !cfg!(windows) {
        // The timer runs before anybody has read a byte.
        err.read_line(&mut line).expect("a line");
        assert_eq!(line, "timer\n");
    }
    let mut all = Vec::new();
    from.read_to_end(&mut all).expect("a read");
    assert!(all.len() == 3_000_000 && all.iter().all(|b| *b == b'x'));
    let mut rest = String::new();
    err.read_to_string(&mut rest).expect("the rest");
    assert!(end_of(child).status.success());
    // On Windows a write to a pipe waits for the reader, in node too.
    let want = match cfg!(windows) {
        true => "timer\ntrue,false,written,timer\n",
        false => "false,true,timer,drain,written\n",
    };
    assert_eq!(text(rest.as_bytes()), want);
}

/// What `program` writes for a reader that starts late, what it says on stderr, and its status.
fn late_reader(program: &str) -> (Vec<u8>, String, Option<i32>) {
    let mut c = ep9rt(program);
    let c = c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().expect("a child");
    let from = child.stdout.take().expect("stdout");
    late(child, from)
}

fn late(child: Child, mut from: impl Read) -> (Vec<u8>, String, Option<i32>) {
    std::thread::sleep(Duration::from_millis(150));
    let mut all = Vec::new();
    from.read_to_end(&mut all).expect("a read");
    let o = end_of(child);
    (all, text(&o.stderr), o.status.code())
}

/// A reader that takes 4 KB at a time, so the thread that writes has many steps.
fn in_steps(mut from: impl Read) -> Vec<u8> {
    let (mut all, mut part) = (Vec::new(), [0; 4096]);
    loop {
        let n = from.read(&mut part).expect("a read");
        if n == 0 {
            return all;
        }
        all.extend_from_slice(&part[..n]);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The end of the stream comes behind the text of the console that still waits.
#[test]
fn an_end_of_stdout_cuts_nothing_off() {
    const PROGRAM: &str = "for (let i = 0; i < 20000; i++) console.log('line ' + i); console.log('x'.repeat(1e6));
         process.stdout.on('finish', () => console.error('finish'));
         process.stdout.end('last\\n', () => { console.error('ended'); console.log('to nobody'); })";
    let check = |(all, err, code): (Vec<u8>, String, Option<i32>)| {
        assert_eq!((&*err, code), ("ended\nfinish\n", Some(0)));
        let all = text(&all);
        let lines: Vec<&str> = all.lines().collect();
        assert_eq!(lines.len(), 20_002);
        assert!((0..20_000).all(|i| lines[i] == format!("line {i}")));
        assert_eq!((lines[20_000].len(), lines[20_001]), (1_000_000, "last"));
    };
    check(late_reader(PROGRAM));
    // (node gives its children a local socket: there the end is an event for the reader)
    #[cfg(unix)]
    {
        let socket = |program: &str| {
            let (from, to) = std::os::unix::net::UnixStream::pair().expect("a pair");
            let mut c = ep9rt(program);
            let to = std::os::fd::OwnedFd::from(to);
            let child = c.stdout(to).stderr(Stdio::piped()).spawn();
            // (the parent has the end that writes as long as `c` lives)
            drop(c);
            (child.expect("a child"), from)
        };
        let (child, from) = socket(PROGRAM);
        check(late(child, from));
        // (nothing of the stream itself waits here, only a text of the console; a fast reader takes all of it
        // in one write of the thread)
        let (child, from) = socket("console.log('x'.repeat(1e6)); process.stdout.end()");
        let all = in_steps(from);
        assert_eq!(
            (all.len(), end_of(child).status.code()),
            (1_000_001, Some(0))
        );
    }
}

/// After `setBlocking(true)`, which many command line programs call, the order stays, also with the console.
#[test]
fn a_blocking_write_comes_behind_what_waits() {
    const REST: &str =
        "process.stdout.write('one\\n'); console.log('two'); process.stdout.write('three\\n');";
    const BLOCK: &str = "process.stdout._handle.setBlocking(true);";
    const LARGE: &str = "console.log('x'.repeat(300000));";
    for start in [format!("{LARGE} {BLOCK}"), format!("{BLOCK} {LARGE}")] {
        let mut c = ep9rt(&format!("{start} {REST}"));
        let mut child = c.stdout(Stdio::piped()).spawn().expect("a child");
        let all = text(&in_steps(child.stdout.take().expect("stdout")));
        assert_eq!(end_of(child).status.code(), Some(0));
        assert_eq!(all.len(), 300_015);
        assert_eq!(
            all.trim_start_matches('x'),
            "\none\ntwo\nthree\n",
            "{start}"
        );
    }
    // A blocking write comes back when its text is out: also a text of the console behind another one that
    // waits. So nothing is lost if the process is killed right after it.
    #[cfg(unix)]
    {
        let kill = "console.log('two'); process.kill(process.pid, 'SIGKILL');";
        let mut c = ep9rt(&format!("{LARGE} console.log('one'); {BLOCK} {kill}"));
        let mut child = c.stdout(Stdio::piped()).spawn().expect("a child");
        let all = text(&in_steps(child.stdout.take().expect("stdout")));
        assert_eq!(end_of(child).status.code(), None);
        assert_eq!(all.trim_start_matches('x'), "\none\ntwo\n");
        assert_eq!(all.len(), 300_009);
    }
}

/// A pager that reads nothing for some seconds, then a reader of 20 KB/s: a program that has ended itself
/// waits for them. (The limit is 10 seconds in which the reader takes nothing.)
#[test]
fn the_end_waits_for_a_slow_reader() {
    let mut readers = Vec::new();
    for program in [
        "process.stdout.write('x'.repeat(4e5)); process.exit(5)",
        "for (let i = 0; i < 4000; i++) console.log('x'.repeat(99)); process.exit(5)",
        "console.log('x'.repeat(4e5 - 1)); process.exitCode = 5; throw new Error('the end')",
    ] {
        readers.push(std::thread::spawn(move || {
            let mut c = ep9rt(program);
            let c = c.stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = c.spawn().expect("a child");
            let mut from = child.stdout.take().expect("stdout");
            std::thread::sleep(Duration::from_millis(5_500));
            let mut part = [0; 2_048];
            let mut n = 0;
            for _ in 0..55 {
                n += from.read(&mut part).expect("a read");
                std::thread::sleep(Duration::from_millis(100));
            }
            let mut rest = Vec::new();
            from.read_to_end(&mut rest).expect("a read");
            assert_eq!(n + rest.len(), 400_000, "{program}");
            end_of(child).status.code()
        }));
    }
    let codes = readers.into_iter().map(|r| r.join().expect("a reader"));
    assert_eq!(codes.collect::<Vec<_>>(), [Some(5), Some(5), Some(1)]);
}

/// node drops what the reader has not taken when the process ends; ep9 waits for a reader that reads.
#[test]
fn the_end_of_the_process_and_the_bytes_that_wait() {
    for program in [
        "process.stdout.write('x'.repeat(3e6)); process.exit(5)",
        "console.log('x'.repeat(3e6 - 1)); process.exit(5)",
        "process.on('exit', () => { process.exitCode = 5; console.log('x'.repeat(3e6 - 1)); })",
        "console.log('x'.repeat(3e6 - 1)); throw new Error('the end')",
    ] {
        let mut c = ep9rt(program);
        let c = c.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().expect("a child");
        let mut from = child.stdout.take().expect("stdout");
        std::thread::sleep(Duration::from_millis(100));
        let mut all = Vec::new();
        from.read_to_end(&mut all).expect("a read");
        assert_eq!(all.len(), 3_000_000, "{program}");
        let code = if program.contains("throw") { 1 } else { 5 };
        assert_eq!(end_of(child).status.code(), Some(code), "{program}");
    }
    // A reader that never reads does not hold the process for ever. (On Windows it does, as in node: the
    // write itself waits.)
    if !cfg!(windows) {
        let mut c = ep9rt("process.stdout.write('x'.repeat(3e6)); process.exit(5)");
        let mut child = c.stdout(Stdio::piped()).spawn().expect("a child");
        let from = child.stdout.take();
        assert_eq!(end_of(child).status.code(), Some(5));
        drop(from);
    }
}

/// Five threads write to one stdout whose reader starts late: every line stays whole, and those of one thread stay
/// in their order. `write` and the console of a thread share one queue with the other threads.
#[test]
fn the_lines_of_all_threads_stay_whole() {
    const PROGRAM: &str = r"const { Worker, isMainThread } = require('worker_threads');
        const code = `const n = require('worker_threads').threadId;
          for (let i = 0; i < 30; i++) {
            const line = n + ' ' + i + ' ' + String(n).repeat(9000);
            i % 2 ? console.log(line) : process.stdout.write(line + '\\n');
          }`;
        for (let i = 0; i < 4; i++) new Worker(code, { eval: true });
        eval(code);";
    let (all, err, status) = late_reader(PROGRAM);
    assert_eq!((err.as_str(), status), ("", Some(0)));
    let all = text(&all);
    let mut next = [0; 5];
    for line in all.lines() {
        let parts: Vec<&str> = line.split(' ').collect();
        let [n, i, body] = parts[..] else {
            panic!("a line with {} parts", parts.len());
        };
        let thread: usize = n.parse().expect("a thread");
        assert_eq!(i.parse(), Ok(next[thread]), "thread {n}");
        assert_eq!(body, n.repeat(9_000), "thread {n}, line {i}");
        next[thread] += 1;
    }
    assert_eq!(next, [30; 5]);
}

/// A worker ends while its text still waits for the reader, a part of it in the stream: however it ends, all of the
/// text comes, and before the word of the end.
#[test]
fn a_worker_that_ends_loses_no_text() {
    const TEXT: &str = "w(big); w('A\\n'); console.log('B');";
    let thrown = format!("process.on('exit', () => w('L\\n')); {TEXT} throw new Error('no')");
    let rejected = format!("{TEXT} Promise.reject(new Error('no'))");
    let listener = "process.on('uncaughtException', () => { w('U\\n'); throw new Error('no'); });";
    let listener = format!("{listener} {TEXT} setTimeout(() => {{ throw 1; }})");
    let jobs =
        "process.on('exit', () => { w(big); w('A\\n'); Promise.resolve().then(() => w('J\\n')); })";
    for (code, rest, end) in [
        (&*format!("{TEXT} process.exit(3)"), "A,B", "exit 3"),
        (&thrown, "A,B,L", "error no,exit 1"),
        (&rejected, "A,B", "error no,exit 1"),
        (&listener, "A,B,U", "error no,exit 1"),
        (jobs, "A,J", "exit 0"),
    ] {
        let start = "const big = 'x'.repeat(299999) + '\\n', w = (t) => process.stdout.write(t);";
        let worker = format!("{start} {code}");
        let (all, err, status) = late_reader(&format!(
            "new (require('worker_threads').Worker)({worker:?}, {{ eval: true }})
               .on('error', (e) => console.error('error', e.message))
               .on('exit', (c) => console.error('exit', c));"
        ));
        let all = text(&all);
        let lines = all.trim_start_matches('x');
        assert_eq!(all.len() - lines.len(), 299_999, "{code}");
        assert_eq!(lines.trim().replace('\n', ","), rest, "{code}");
        let err = err.trim_end().replace('\n', ",");
        assert_eq!((err.as_str(), status), (end, Some(0)), "{code}");
    }
}

/// `new Worker` with the text `code` and what the main thread does 300 ms after its start, when it has written `now`
/// to stderr.
fn beside_a_worker(code: &str, then: &str) -> Command {
    let worker = format!("require('worker_threads').parentPort.postMessage(1); {code}");
    let mut c = ep9rt(&format!(
        "const {{ Worker }} = require('worker_threads');\n\
         const w = new Worker({worker:?}, {{ eval: true }});\n\
         w.on('message', () => setTimeout(() => {{ console.error('now'); {then} }}, 300));"
    ));
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

/// A pipe with no writer: a read of it does not return.
#[cfg(unix)]
fn fifo(name: &str) -> (TempFile, String) {
    let fifo = TempFile::new(name);
    let made = Command::new("mkfifo").arg(&fifo.0).status();
    assert!(made.expect("mkfifo").success());
    let read = format!("require('fs').readFileSync({:?})", fifo.0);
    (fifo, read)
}

/// A worker in a call of the system that does not return: an end of the main thread ends the program after the
/// 2 seconds of `node/worker.rs`. The file is a pipe with no writer (node 24.22.1 on macOS waits there without an
/// end), or stdout, which nobody reads. A text that waits behind the program is another case: it has the 10 seconds of
/// every reader, once (node drops it).
#[test]
fn a_worker_that_hangs_does_not_hold_the_end() {
    const EXIT: (&str, i32) = ("process.exit(3)", 3);
    const THROW: (&str, i32) = ("throw new Error('the end')", 1);
    let mut cases: Vec<(String, (&str, i32), u64)> = Vec::new();
    for end in [EXIT, THROW] {
        cases.push((
            "require('fs').writeSync(1, 'x'.repeat(1 << 20))".into(),
            end,
            9,
        ));
        #[cfg(unix)]
        for (hangs, limit) in [
            ("console.log('x'.repeat(1 << 20))", 16),
            ("process.stdout.write('x'.repeat(1 << 20))", 16),
        ] {
            cases.push((hangs.into(), end, limit));
        }
    }
    #[cfg(unix)]
    let (_file, read) = fifo("fifo");
    #[cfg(unix)]
    cases.extend([
        (read.clone(), EXIT, 9),
        (read.clone(), THROW, 9),
        (read, ("console.log('x'.repeat(1 << 20)); throw 1", 1), 16),
    ]);
    let ends = cases.into_iter().map(|(hangs, (then, code), limit)| {
        std::thread::spawn(move || {
            let mut child = beside_a_worker(&hangs, then).spawn().expect("a child");
            let nobody_reads = child.stdout.take();
            let mut now = String::new();
            let err = child.stderr.as_mut().expect("stderr");
            BufReader::new(err).read_line(&mut now).expect("a line");
            assert_eq!(now.trim_end(), "now", "{hangs}");
            let start = Instant::now();
            let status = status_of(&mut child);
            let took = start.elapsed();
            assert_eq!(status.code(), Some(code), "{hangs} {then}");
            assert!(
                took < Duration::from_secs(limit),
                "{hangs} {then}: {took:?}"
            );
            drop(nobody_reads);
        })
    });
    for end in ends.collect::<Vec<_>>() {
        end.join().expect("an end");
    }
}

/// The worker hangs in `print`, so it has the lock of std's stdout for ever: no step of the end of the program waits for
/// that lock.
#[test]
fn a_worker_that_hangs_with_the_lock_of_stdout() {
    let program = "const { Worker } = require('worker_threads');
        const w = new Worker(\"require('worker_threads').parentPort.postMessage(1); print('x'.repeat(1 << 20))\", { eval: true });
        w.on('message', () => setTimeout(() => process.exit(3), 300));";
    let mut c = ep9rt(program);
    c.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().expect("a child");
    let nobody_reads = child.stdout.take();
    let start = Instant::now();
    assert_eq!(status_of(&mut child).code(), Some(3));
    let took = start.elapsed();
    assert!(took < Duration::from_secs(25), "{took:?}");
    drop(nobody_reads);
}

/// [`the_end_waits_for_a_slow_reader`] beside a worker that hangs: the limit is there too 10 seconds in which the reader
/// takes nothing, however long all of it takes.
#[cfg(unix)]
#[test]
fn a_slow_reader_beside_a_worker_that_hangs() {
    let (_file, read) = fifo("slow");
    let then = "process.stdout.write('x'.repeat(4e5)); process.exit(5)";
    let mut child = (beside_a_worker(&read, then).stderr(Stdio::null()).spawn()).expect("a child");
    let mut from = child.stdout.take().expect("stdout");
    std::thread::sleep(Duration::from_millis(6_000));
    let mut part = [0; 2_048];
    let mut n = 0;
    for _ in 0..80 {
        n += from.read(&mut part).expect("a read");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut rest = Vec::new();
    from.read_to_end(&mut rest).expect("a read");
    assert_eq!(n + rest.len(), 400_000);
    assert_eq!(end_of(child).status.code(), Some(5));
}

/// A stream gives its file one write at a time: the texts behind it wait in JS, and the end of the process
/// writes them too, in their order.
#[test]
fn the_end_of_the_process_and_many_writes_that_wait() {
    const MANY: &str = "const w = () => { for (let i = 0; i < 300; i++) {
          process.stdout.write(`${i % 10}`.repeat(9_999)); console.log(); } };";
    for (program, code) in [
        ("w(); process.exit(5)", 5),
        ("w(); process.reallyExit(5)", 5),
        ("w(); setTimeout(() => process.exit(5), 5)", 5),
        (
            "process.on('exit', () => { process.exitCode = 5; w(); })",
            5,
        ),
        ("w(); throw new Error('the end')", 1),
        ("w(); Promise.reject(new Error('the end'))", 1),
        ("process.stdout.cork(); w(); process.exit(5)", 5),
    ] {
        let (all, _, status) = late_reader(&format!("{MANY} {program}"));
        assert_eq!((all.len(), status), (3_000_000, Some(code)), "{program}");
        let line = |i: usize| all[i * 10_000..][..10_000].iter();
        let digit = |i: usize| b'0' + (i % 10) as u8;
        assert!(
            (0..300).all(|i| line(i).take(9_999).all(|b| *b == digit(i))),
            "{program}"
        );
    }
}

/// The text of the error that ends the program, a warning and `print` come behind the text that waits, also if
/// stdout and stderr are one pipe.
#[cfg(unix)]
#[test]
fn the_last_words_come_last() {
    for (program, last) in [
        ("console.log(t); throw new Error('last')", "last"),
        ("console.error(t); throw new Error('last')", "last"),
        (
            "process.stdout.write(t); process.stdout.write(t); throw new Error('last')",
            "last",
        ),
        ("console.log(t); Promise.reject(new Error('last'))", "last"),
        ("console.log(t); print('last')", "last"),
        ("console.error(t); process.emitWarning('last')", "last"),
    ] {
        let (from, to) = std::io::pipe().expect("a pipe");
        let mut c = ep9rt(&format!("const t = 'x'.repeat(3e5); {program}"));
        c.stdout(to.try_clone().expect("a copy")).stderr(to);
        let child = c.spawn().expect("a child");
        // (the parent has the end that writes as long as `c` lives)
        drop(c);
        let (all, ..) = late(child, from);
        let all = text(&all);
        let at = all.find(last).unwrap_or_else(|| panic!("{program}"));
        assert!(
            all[at..].bytes().filter(|b| *b == b'x').count() < 9,
            "{program}: at {at}"
        );
    }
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

/// The reader is gone: an error event of the stream; the console says nothing.
#[cfg(unix)]
#[test]
fn a_write_with_no_reader_is_an_error_event() {
    let run = |program: &str| {
        let mut c = ep9rt(&format!("setTimeout(() => {{ {program} }}, 60)"));
        let c = c.stdout(closed_pipe()).stderr(Stdio::piped());
        let o = end_of(c.spawn().expect("a child"));
        (o.status.code(), text(&o.stderr))
    };
    let (code, err) = run("console.log('a'); console.log({ b: 1 }); console.error('alive')");
    assert_eq!((code, &*err), (Some(0), "alive\n"));
    // The console tells the stream, whose event nobody takes: `program | head -1` ends.
    let (code, err) = run(
        "setInterval(() => console.log('a'), 4); setTimeout(() => console.error('never'), 9000)",
    );
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("Error: write EPIPE") && !err.contains("never"),
        "{err}"
    );
    let (code, err) =
        run("process.stdout.write('a'); setTimeout(() => console.error('never'), 50)");
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("Error: write EPIPE") && !err.contains("never"),
        "{err}"
    );
    let (code, err) = run(
        "const s = process.stdout;
         s.on('error', (e) => console.error(e.code, e.syscall, e.errno, e.message, Object.keys(e).join()));
         s.on('close', () => console.error('close')); s.write('a', (e) => console.error('callback', e.code));
         setTimeout(() => console.error(s.destroyed, s.writable), 20)",
    );
    let want =
        "callback EPIPE\nEPIPE write -32 write EPIPE errno,code,syscall\nclose\nfalse true\n";
    assert_eq!((code, &*err), (Some(0), want));
}

/// The console writes past the stream only if a program cannot see it. (The bytes are those of node.)
#[test]
fn the_console_takes_the_stream_if_a_program_can_see_it() {
    let bytes = |program: &str| {
        let o = ep9rt(program).output().expect("a run");
        assert!(o.status.success(), "{o:?}");
        o.stdout
    };
    let latin = "process.stdout.setDefaultEncoding('latin1'); console.log('\\u00e9')";
    assert_eq!(bytes(latin), b"\xE9\n");
    let ended = "console.log('a'); process.stdout.on('error', () => {}); process.stdout.end();
        console.log('b'); setTimeout(() => console.log('c'), 5)";
    // (a pipe of Windows still takes bytes after the end of the stream)
    let want: &[u8] = if cfg!(windows) { b"a\nc\n" } else { b"a\n" };
    assert_eq!(bytes(ended), want);
    let replaced = "const { Writable, Duplex } = require('node:stream');
        for (const { prototype: p } of [Writable, Duplex]) {
          const { write } = p;
          p.write = function (c, ...a) { return write.call(this, `[${c}]`, ...a); };
        }
        console.log('x')";
    assert_eq!(bytes(replaced), b"[x\n]");
}

/// Streams that the parent closed: node opens /dev/null for them.
#[cfg(unix)]
#[test]
fn closed_streams_are_files() {
    let mut c = Command::new("sh");
    let program = "require('fs').writeFileSync(process.argv[1], [process.stdin, process.stdout, process.stderr]
        .map((s) => s.constructor.name).join()); console.log('to nobody'); process.stdin.resume()";
    let file = TempFile::new("closed");
    let c = c.args([
        "-c",
        "exec \"$0\" -e \"$1\" \"$2\" <&- >&- 2>&-",
        EP9RT,
        program,
    ]);
    let o = c.arg(&file.0).output().expect("a run");
    assert!(o.status.success(), "{o:?}");
    let got = std::fs::read_to_string(&file.0).expect("the file");
    assert_eq!(got, "ReadStream,SyncWriteStream,SyncWriteStream");
}

/// `process.kill` of the own process with no listener, and `process.abort`.
#[test]
fn the_status_of_a_process_that_ends_itself() {
    let run = |program: &str| {
        let o = ep9rt(program).output().expect("a run");
        (o.status, lines(&o))
    };
    let (status, out) =
        run("console.log('before'); process.kill(process.pid); setInterval(() => {}, 9)");
    assert_eq!(out, "before");
    let (aborted, _) = run("process.abort()");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!((status.signal(), aborted.signal()), (Some(15), Some(6)));
    }
    #[cfg(windows)]
    assert_eq!((status.code(), aborted.code()), (Some(1), Some(134)));
    let (status, _) = run("process.reallyExit(7)");
    assert_eq!(status.code(), Some(7));
}

/// The console of a program with FORCE_COLOR, on a pipe.
#[test]
fn force_color_and_no_color() {
    let run = |set: &[(&str, &str)]| {
        let mut c =
            ep9rt("console.log('plain'); console.log({ a: 1 }, 's', 2); console.error([null])");
        for (k, v) in set {
            c.env(k, v);
        }
        let o = c.output().expect("a run");
        (text(&o.stdout), text(&o.stderr))
    };
    let colored = "plain\n{ a: \u{1b}[33m1\u{1b}[39m } s \u{1b}[33m2\u{1b}[39m\n";
    let null = "[ \u{1b}[1mnull\u{1b}[22m ]\n";
    assert_eq!(
        run(&[]),
        ("plain\n{ a: 1 } s 2\n".into(), "[ null ]\n".into())
    );
    assert_eq!(run(&[("FORCE_COLOR", "1")]), (colored.into(), null.into()));
    let off = run(&[("FORCE_COLOR", "0")]);
    assert_eq!(off.0, "plain\n{ a: 1 } s 2\n");
    let off = run(&[("NO_COLOR", "1")]);
    assert_eq!(off.0, "plain\n{ a: 1 } s 2\n");
    let (out, err) = run(&[("FORCE_COLOR", "1"), ("NO_COLOR", "1")]);
    assert_eq!(out, colored);
    let warning = "Warning: The 'NO_COLOR' env is ignored due to the 'FORCE_COLOR' env being set.";
    assert_eq!(err.matches(warning).count(), 1, "{err}");
}

// ---- a terminal ------------------------------------------------------------------------------------

/// Runs `program` through terminal.py; gives what it wrote and the last line.
fn terminal(steps: &str, env: &[(&str, &str)], program: &str) -> (String, String) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/terminal.py");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let mut c = Command::new(python);
    c.args([script, steps, EP9RT, "-e", program]);
    for v in [
        "FORCE_COLOR",
        "NO_COLOR",
        "NODE_DISABLE_COLORS",
        "COLORTERM",
        "TMUX",
        "CI",
        "TERM_PROGRAM",
    ] {
        c.env_remove(v);
    }
    c.env("TERM", "xterm-256color").envs(env.iter().copied());
    let o = c.output().expect("python3, which every machine of CI has");
    let all = text(&o.stdout);
    let at = all.rfind("status ").unwrap_or_else(|| panic!("{o:?}"));
    (all[..at].to_string(), all[at..].trim_end().to_string())
}

#[cfg(unix)]
#[test]
fn a_terminal_has_a_size_colors_and_an_event() {
    let (out, end) = terminal(
        r#"[["size", [100, 30]]]"#,
        &[],
        "const o = process.stdout; const tty = require('tty');
         o.write(`${[o.constructor.name, o.isTTY, o.columns, o.rows, o.getWindowSize(), o.getColorDepth(), o.hasColors(),
             o.hasColors(2 ** 24), o._type, process.stdin.constructor.name, process.stdin.isTTY, process.stdin.isRaw,
             tty.isatty(1), o instanceof tty.WriteStream].join(' ')}\\n`);
         console.log({ a: 1, b: 'x' }, 'text'); console.table([[1]]);
         o.on('resize', () => { o.write(`resize ${o.columns} ${o.rows}\\n`); process.exit(); });
         setTimeout(() => {}, 30000); o.write('ready\\n');",
    );
    let want = "WriteStream true 80 24 80,24 8 true false tty ReadStream true false true true
{ a: \u{1b}[33m1\u{1b}[39m, b: \u{1b}[32m'x'\u{1b}[39m } text
┌─────────┬───┐
│ (index) │ 0 │
├─────────┼───┤
│ 0       │ \u{1b}[33m1\u{1b}[39m │
└─────────┴───┘
ready
resize 100 30
";
    assert_eq!((&*out, &*end), (want, "status 0 mode same"));
    for (set, want) in [
        ([("NO_COLOR", "1")], "{ a: 1 } 1\n"),
        ([("TERM", "dumb")], "{ a: 1 } 1\n"),
        ([("NODE_DISABLE_COLORS", "1")], "{ a: 1 } 1\n"),
        (
            [("COLORTERM", "truecolor")],
            "{ a: \u{1b}[33m1\u{1b}[39m } \u{1b}[33m24\u{1b}[39m\n",
        ),
    ] {
        let (out, _) = terminal(
            "[]",
            &set,
            "console.log({ a: 1 }, process.stdout.getColorDepth())",
        );
        assert_eq!(out, want, "{set:?}");
    }
    let (out, _) = terminal(
        "[]",
        &[],
        "const o = process.stdout; o.cursorTo(3); o.cursorTo(1, 2); o.moveCursor(-1, 2); o.clearLine(0);
         o.clearScreenDown(() => { console.log('|'); console.clear(); })",
    );
    let want = "\u{1b}[4G\u{1b}[3;2H\u{1b}[1D\u{1b}[2B\u{1b}[2K\u{1b}[0J|\n\u{1b}[1;1H\u{1b}[0J";
    assert_eq!(out, want);
}

#[cfg(unix)]
#[test]
fn a_terminal_gives_lines_keys_and_ctrl_c() {
    // A line at a time, with the echo of the terminal; ctrl+d is the end.
    let (out, end) = terminal(
        r#"[["type", "hello\n"], ["eof", 0]]"#,
        &[],
        "process.stdin.on('data', (d) => process.stdout.write(`data ${JSON.stringify(String(d))}\\nready\\n`));
         process.stdin.on('end', () => console.log('end')); process.stdout.write('ready\\n')",
    );
    assert!(
        out.starts_with("ready\nhello\ndata \"hello\\n\"\nready\n"),
        "{out:?}"
    );
    assert!(out.ends_with("end\n"), "{out:?}");
    assert_eq!(end, "status 0 mode same");
    // Raw mode: each key at once, no echo, ctrl+c is a key; the end of the process puts the mode back.
    for (last, want) in [
        (
            "process.stdin.setRawMode(false); process.stdin.pause()",
            "status 0 mode same",
        ),
        ("process.exit(3)", "status 3 mode same"),
        (
            "process.kill(process.pid, 'SIGTERM')",
            "status -15 mode same",
        ),
    ] {
        let program = format!(
            "const i = process.stdin; console.log(i.setRawMode(true) === i, i.isRaw);
             i.on('data', (d) => {{ console.log(JSON.stringify(String(d))); {last}; }}); process.stdout.write('ready\\n')"
        );
        let (out, end) = terminal(r#"[["type", "\u0003"]]"#, &[], &program);
        assert_eq!(
            out,
            "\u{1b}[33mtrue\u{1b}[39m \u{1b}[33mtrue\u{1b}[39m\nready\n\"\\u0003\"\n"
        );
        assert_eq!(end, want);
    }
    // A signal of another process: with no listener it gives the mode back too, and with one the program decides.
    for (listener, status) in [
        ("", "status -15"),
        (
            "process.on('SIGTERM', () => { process.stdin.setRawMode(false); process.exit(4); });",
            "status 4",
        ),
        (
            "process.on('SIGTERM', () => {}); process.removeAllListeners('SIGTERM');",
            "status -15",
        ),
    ] {
        let program = format!(
            "{listener} process.stdin.setRawMode(true); process.stdin.resume(); process.stdout.write('ready\\n')"
        );
        let (_, end) = terminal(r#"[["send", 15]]"#, &[], &program);
        assert_eq!(end, format!("{status} mode same"), "{listener}");
    }
    // The signal comes right behind the change of the mode: the way back is ready before the change.
    let program = "process.stdin.setRawMode(true); process.stdin.resume()";
    let (_, end) = terminal(r#"[["raw", 15]]"#, &[], program);
    assert_eq!(end, "status -15 mode same");
    // The same in the background, where a change of the terminal can stop a program: it ends.
    let program = "process.stdin.setRawMode(true); process.stdin.resume(); console.log('ready')";
    let (out, end) = terminal(r#"[["background", 15]]"#, &[], program);
    assert_eq!((&*out, &*end), ("raw True\n", "status -15 mode same"));
    // Ctrl+c is a signal for all that read the terminal: a listener takes it, else it ends the program.
    for (listener, status) in [
        (
            "process.on('SIGINT', (s, n) => { process.stdout.write(`got ${s} ${n}\\n`); process.exit(4); });",
            "status 4",
        ),
        ("", "status -2"),
    ] {
        let program =
            format!("{listener} setInterval(() => {{}}, 1e6); process.stdout.write('ready\\n')");
        let (out, end) = terminal(r#"[["type", "\u0003"]]"#, &[], &program);
        assert_eq!(end, format!("{status} mode same"), "{out:?}");
        assert_eq!(
            out.contains("got SIGINT 2"),
            !listener.is_empty(),
            "{out:?}"
        );
    }
}

/// The system has no file for the way back to the first mode: the error comes as an event, and the terminal is not in raw
/// mode. (node needs no file there.) With a free one it works.
#[cfg(unix)]
#[test]
fn raw_mode_with_no_free_file() {
    let program = "const fs = require('fs'), i = process.stdin, all = []; i.on('error', (e) => console.log(e.message, i.isRaw === true));
         console.log('start'); try { for (;;) all.push(fs.openSync('/dev/null')); } catch (e) { console.log(e.code); }
         i.setRawMode(true); fs.closeSync(all.pop()); fs.closeSync(all.pop()); i.setRawMode(true); console.log(i.isRaw === true);
         process.kill(process.pid, 'SIGTERM')";
    let (out, end) = terminal(r#"[["files", 60]]"#, &[("NO_COLOR", "1")], program);
    let want = "start\nEMFILE\nsetRawMode EMFILE false\ntrue\n";
    assert_eq!((&*out, &*end), (want, "status -15 mode same"));
    // (nothing gives the mode back after a SIGKILL: so it was never another one)
    let program = "const fs = require('fs'), i = process.stdin, all = [];
         i.on('error', (e) => { console.log(e.message); process.kill(process.pid, 'SIGKILL'); });
         console.log('start'); try { for (;;) all.push(fs.openSync('/dev/null')); } catch {}
         i.setRawMode(true)";
    let (out, end) = terminal(r#"[["files", 60]]"#, &[("NO_COLOR", "1")], program);
    let want = "start\nsetRawMode EMFILE\n";
    assert_eq!((&*out, &*end), (want, "status -9 mode same"));
}

/// Windows: ctrl+break is SIGBREAK for a listener; else it ends the program.
#[cfg(windows)]
#[test]
fn ctrl_break_is_a_signal() {
    let program =
        "let i = 0; process.on('SIGBREAK', (s, n) => { console.log('ready', s, n); if (++i === 3) process.exit(4); });
        setInterval(() => {}, 1e6); console.log('ready')";
    let (out, end) = terminal(
        r#"[["break", 0], ["break", 0], ["break", 0]]"#,
        &[],
        program,
    );
    let want = format!("ready\n{}", "ready SIGBREAK 21\n".repeat(3));
    assert_eq!((&*out, &*end), (&*want, "status 4"));
    let program = "setInterval(() => {}, 1e6); console.log('ready')";
    let (out, end) = terminal(r#"[["break", 0]]"#, &[], program);
    // STATUS_CONTROL_C_EXIT
    assert_eq!((&*out, &*end), ("ready\n", "status 3221225786"));
}

/// Windows: a program in a console of its own (`start`), whose output no pipe can take: it writes a file.
#[cfg(windows)]
#[test]
fn a_console_is_a_terminal() {
    let (program, file) = (TempFile::new("console.js"), TempFile::new("console.txt"));
    let js = "const o = process.stdout, i = process.stdin; const tty = require('tty');
        const r = [o.constructor.name, o.isTTY, o.columns > 0, o.rows > 0, o.getColorDepth() >= 4, o._type,
            i.constructor.name, i.isTTY, i.setRawMode(true).isRaw, i.setRawMode(false).isRaw,
            tty.isatty(0), tty.isatty(2), process.stderr.constructor.name];
        console.log('é', { a: 1 }); o.write('x', () => {
            r.push('written'); require('fs').writeFileSync(process.argv[2], r.join(' ')); process.exit(); });";
    std::fs::write(&program.0, js).expect("a program");
    // (the first text in quotes is the title of the window)
    let [js, txt] = [&program.0, &file.0].map(|p| p.display().to_string());
    let line = format!(r#"/c start "ep9rt" /wait /min "{EP9RT}" "{js}" "{txt}""#);
    let r = std::os::windows::process::CommandExt::raw_arg(&mut Command::new("cmd"), line).status();
    assert!(r.expect("a run").success());
    let got = std::fs::read_to_string(&file.0).expect("the file");
    let want = "WriteStream true true true true tty ReadStream true true false true true WriteStream written";
    assert_eq!(got, want);
}

/// Windows: the mode of the console after the end, a character in parts, bytes that are no UTF-8, the
/// numbers of a console, a line that another program waits for, ctrl+c, and another size.
#[cfg(windows)]
#[test]
fn a_console_belongs_to_all_its_programs() {
    let folder = TempFile::new("console");
    std::fs::create_dir(&folder.0).expect("a folder");
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/console.py");
    let mut c = Command::new("python");
    let o = c
        .args([script, EP9RT])
        .arg(&folder.0)
        .env("PYTHONUTF8", "1")
        .output();
    let o = o.expect("python, which every machine of CI has");
    std::fs::remove_dir_all(&folder.0).expect("a folder");
    assert_eq!(
        text(&o.stdout).trim_end(),
        "raw, exit: status 3, mode same, raw
raw on and off: status 0, mode same, off
parts of a character: status 0, mode same, True ab False
bytes that are no text: status 0, mode same, 1 3 1, \u{fffd}a\u{fffd}b c
the numbers of a console: status 0, mode same, true EISDIR
a paused program: status 0, mode same, ready one paused, the other: ready two
ctrl+c, a listener: status 4, mode same, ready SIGINT2
ctrl+c, a listener that is gone: status 3221225786, mode same, ready
another size: status 0, mode same, ready 133",
        "{}",
        text(&o.stderr)
    );
}
