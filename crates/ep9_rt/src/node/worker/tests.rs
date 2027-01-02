//! The link of a worker and the end of a runtime with workers. What a program sees is in
//! `tests/e2e/workers`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use super::{Event, Link};
use crate::loop_::{Loop, ParkReactor, TestClock};
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

fn link() -> (Loop, Arc<Link>) {
    let lp = Loop::new(Box::new(TestClock::new()), Box::new(ParkReactor::new()));
    let (_, signal) = lp.open_handle().expect("a handle");
    (lp, Arc::new(Link::new(signal)))
}

#[test]
fn a_link_goes_to_another_thread() {
    fn both<T: Send + Sync>() {}
    both::<Link>();
    let (_lp, link) = link();
    let there = Arc::clone(&link);
    let soon = || Instant::now() + Duration::from_millis(20);
    assert!(!link.wait(soon()), "the worker has not ended");
    let t = std::thread::spawn(move || {
        there.push(Event::Online);
        there.push(Event::Exit {
            code: 300,
            failed: None,
        });
    });
    assert!(link.wait(Instant::now() + Duration::from_secs(20)));
    t.join().expect("the other thread");
    let events = std::mem::take(&mut super::lock(&link.state).events);
    assert!(matches!(
        events.as_slice(),
        [Event::Online, Event::Exit { code: 300, .. }]
    ));
}

#[test]
fn a_panic_on_the_thread_reaches_the_parent() {
    let (_lp, link) = link();
    let there = Arc::clone(&link);
    let t = std::thread::spawn(move || {
        let _panics = super::Panics(there);
        panic!("a test of the end of a worker");
    });
    assert!(link.wait(Instant::now() + Duration::from_secs(20)));
    assert!(t.join().is_err());
    let events = std::mem::take(&mut super::lock(&link.state).events);
    assert!(matches!(
        events.as_slice(),
        [Event::Exit {
            code: 1,
            failed: Some(_)
        }]
    ));
}

fn options(code: &str, buf: &Arc<Mutex<Vec<u8>>>) -> RuntimeOptions {
    RuntimeOptions {
        entry: Entry::Eval {
            code: format!("const {{ Worker }} = require('worker_threads');\n{code}"),
            kind: EntryKind::Auto,
        },
        stdio: Stdio::Capture(Arc::clone(buf)),
        clock: ClockKind::Monotonic,
        ..RuntimeOptions::default()
    }
}

/// Runs `code` in a runtime on a thread of its own, looks at it with `f` after the run, drops it.
fn run<T: Send + 'static>(
    code: &str,
    f: impl FnOnce(&Runtime) -> T + Send + 'static,
) -> (u8, String, T) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let (status, seen) = in_a_thread(options(code, &buf), f);
    let out = String::from_utf8(buf.lock().expect("the output").clone()).expect("text");
    (status, out, seen)
}

fn in_a_thread<T: Send + 'static>(
    o: RuntimeOptions,
    f: impl FnOnce(&Runtime) -> T + Send + 'static,
) -> (u8, T) {
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(o).expect("a runtime");
            // (a slow machine does not change the order of the events)
            rt.shared().lp.set_worker_busy(Duration::MAX);
            let status = rt.run_main();
            let seen = f(&rt);
            (status, seen)
        })
        .expect("a thread");
    t.join().expect("the runtime")
}

fn children(rt: &Runtime) -> usize {
    rt.shared().workers.children.borrow().len()
}

#[test]
fn a_run_leaves_no_worker() {
    let (status, out, left) = run(
        "let n = 0;\n\
         (function next() {\n\
           if (n++ < 40) new Worker('1', { eval: true }).on('exit', next);\n\
           else console.log('done');\n\
         })();\n",
        children,
    );
    assert_eq!((status, out.as_str(), left), (0, "done\n", 0));
}

/// A termination of the parent from another thread ends the workers too, although they never return to
/// their loops.
#[test]
fn a_termination_of_the_parent_ends_its_workers() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let o = options(
        "for (let i = 0; i < 3; i++) new Worker('for (;;) {}', { eval: true })\n\
           .on('online', () => console.log('online'));\n",
        &buf,
    );
    let (htx, hrx) = std::sync::mpsc::channel();
    let t = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(o).expect("a runtime");
            let handles = (rt.isolate().terminate_handle(), rt.waker());
            htx.send(handles).expect("the test waits");
            let status = rt.run_main();
            (status, children(&rt))
        })
        .expect("a thread");
    let (terminate, waker) = hrx.recv().expect("the handles");
    let until = Instant::now() + Duration::from_secs(60);
    while *buf.lock().expect("the output") != b"online\nonline\nonline\n" {
        assert!(Instant::now() < until, "the workers did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    let asked = Instant::now();
    terminate.terminate();
    waker.wake();
    assert_eq!(t.join().expect("the runtime"), (1, 0));
    // (the limit of `stop_all` is 2 s; a worker that it leaves would run for ever)
    assert!(asked.elapsed() < super::END_LIMIT, "{:?}", asked.elapsed());
}

/// A worker that speaks and ends at once: the parent gets each event in a callback of its own, although all of them
/// wait when its loop looks (`end.js`).
#[test]
fn the_end_comes_in_a_callback_of_its_own() {
    let (status, out, left) = run(include_str!("end.js"), children);
    let want = "\
messages: online ^online ~online a ^a ~a b ^b ~b c ^c ~c exit 0 ^exit 0 ~exit 0
nothing: online ^online ~online exit 0 ^exit 0 ~exit 0
an error: online ^online ~online a ^a ~a b ^b ~b c ^c ~c E ^E ~E exit 1 ^exit 1 ~exit 1
process.exit: online ^online ~online a ^a ~a b ^b ~b c ^c ~c exit 5 ^exit 5 ~exit 5
a listener that throws: online ^online ~online a ^a caught T ^caught T ~a ~caught T b ^b ~b c ^c ~c exit 0 ^exit 0 ~exit 0
each listener throws: online ^online ~online a ^a caught Ta ^caught Ta ~a ~caught Ta b ^b caught Tb ^caught Tb ~b ~caught Tb c ^c caught Tc ^caught Tc ~c ~caught Tc E ^E ~E exit 1 ^exit 1 ~exit 1
terminate: online ^online ~online a ^a ~a b ^b ~b c ^c ~c exit 1 ^exit 1 ~exit 1 ended ~ended ^ended
another port: online ^online ~online 1 ^1 ~1 2 ^2 ~2 a ^a ~a b ^b ~b c ^c ~c close ^close ~close exit 0 ^exit 0 ~exit 0
no end is lost
";
    assert_eq!((status, out.as_str(), left), (0, want, 0));
}

/// The links of the workers have ended with the runtime: nothing of them stays.
#[test]
fn the_end_of_a_runtime_frees_the_links() {
    let (status, _, links) = run(
        "new Worker('setInterval(() => {}, 1)', { eval: true })\n\
           .on('online', () => process.exit(5));\n",
        |rt| {
            let children = rt.shared().workers.children.borrow();
            let links = children.values().map(|c| Arc::downgrade(&c.link));
            links.collect::<Vec<Weak<Link>>>()
        },
    );
    assert_eq!(status, 5);
    assert!(links.iter().all(|l| l.upgrade().is_none()));
}

/// Each option and method that is not built says so; nothing is ignored in silence.
#[test]
fn what_is_not_built_has_an_error_with_its_name() {
    let (status, out, _) = run(
        "const { SHARE_ENV } = require('worker_threads');\n\
         const show = (f) => { try { f(); console.log('no error'); } catch (e) { console.log(e.code, e.message); } };\n\
         for (const o of [{ stdin: true }, { stdout: true }, { stderr: true }, { env: SHARE_ENV }, { trackUnmanagedFds: false }])\n\
           show(() => new Worker('1', { eval: true, ...o }));\n\
         const w = new Worker('1', { eval: true });\n\
         show(() => w.stdout);\n\
         show(() => w.stderr);\n\
         Promise.all(['getHeapSnapshot', 'getHeapStatistics', 'cpuUsage', 'startCpuProfile', 'startHeapProfile'].map(\n\
           async (name) => { try { await w[name](); return 'no error'; } catch (e) { return `${e.code} ${e.message}`; } },\n\
         )).then((all) => console.log(all.join('\\n')));\n",
        children,
    );
    let names = [
        "The option stdin of `new Worker()`",
        "The option stdout of `new Worker()`",
        "The option stderr of `new Worker()`",
        "The option env: SHARE_ENV of `new Worker()`",
        "The option trackUnmanagedFds: false of `new Worker()`",
        "The worker.stdout method",
        "The worker.stderr method",
        "The worker.getHeapSnapshot() method",
        "The worker.getHeapStatistics() method",
        "The worker.cpuUsage() method",
        "The worker.startCpuProfile() method",
        "The worker.startHeapProfile() method",
    ];
    let line = |n: &&str| format!("ERR_METHOD_NOT_IMPLEMENTED {n} is not implemented\n");
    let want = names.iter().map(line).collect::<String>();
    assert_eq!((status, out), (0, want));
}

/// Unbuilt exports of `node:worker_threads` (`locks.request`, `locks.query`,
/// `moveMessagePortToContext` on valid open port + vm context, `postMessageToThread` with another
/// live worker) report `ERR_METHOD_NOT_IMPLEMENTED` naming themselves.
#[test]
fn worker_threads_unbuilt_exports_name_themselves() {
    let (status, out, _) = run(
        "const wt = require('worker_threads'), vm = require('vm');\n\
         try { new wt.locks.constructor(); console.log('no error'); }\n\
         catch (e) { console.log(e.code, e.message); }\n\
         const ch = new MessageChannel(), ctx = vm.createContext({});\n\
         try { wt.moveMessagePortToContext(ch.port1, ctx); console.log('no error'); }\n\
         catch (e) { console.log(e.code, e.message); }\n\
         ch.port1.close(); ch.port2.close();\n\
         const w = new Worker('setInterval(() => {}, 1000)', { eval: true });\n\
         (async () => {\n\
           for (const p of [wt.locks.request('a', () => {}), wt.locks.query(), wt.postMessageToThread(w.threadId, 1)]) {\n\
             try { await p; console.log('no error'); }\n\
             catch (e) { console.log(e.code, e.message); }\n\
           }\n\
           await w.terminate();\n\
         })();\n",
        children,
    );
    let names = [
        "The moveMessagePortToContext() method",
        "The locks.request() method",
        "The locks.query() method",
        "The postMessageToThread() method",
    ];
    let mut want = String::from("ERR_ILLEGAL_CONSTRUCTOR Illegal constructor\n");
    for n in names {
        want.push_str(&format!(
            "ERR_METHOD_NOT_IMPLEMENTED {n} is not implemented\n"
        ));
    }
    assert_eq!((status, out), (0, want));
}

/// A file number of the parent is good for a write in a worker, as in node, and never names a file that the worker
/// opened itself. The worker cannot close it. (Windows: the numbers are those of a thread, so it names no file.)
#[test]
fn a_file_number_of_another_thread_is_no_file_to_close() {
    let dir = std::env::temp_dir().join(format!("ep9-worker-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let mut o = options(
        "const fs = require('fs');\n\
         const fd = fs.openSync('a.txt', 'w');\n\
         fs.writeSync(fd, 'parent');\n\
         new Worker(`const fs = require('fs'), { workerData: fd } = require('worker_threads');\n\
           const own = fs.openSync('b.txt', 'w');\n\
           console.log(own === fd);\n\
           for (const f of [() => fs.writeSync(fd, 'x'), () => fs.closeSync(fd)])\n\
             try { f(); console.log('no error'); } catch (e) { console.log(e.code); }\n\
           fs.writeSync(own, 'worker');`, { eval: true, workerData: fd }).on('exit', () => {\n\
           fs.writeSync(fd, ' end');\n\
           console.log(fs.readFileSync('a.txt', 'utf8'), fs.readFileSync('b.txt', 'utf8'));\n\
           const next = fs.openSync('c.txt', 'w');\n\
           console.log(next !== fd);\n\
         });\n",
        &Arc::default(),
    );
    let buf = Arc::new(Mutex::new(Vec::new()));
    o.stdio = Stdio::Capture(Arc::clone(&buf));
    o.cwd = Some(dir.clone());
    let (status, ()) = in_a_thread(o, |_| ());
    let _ = std::fs::remove_dir_all(&dir);
    let out = String::from_utf8(buf.lock().expect("the output").clone()).expect("text");
    let want = match cfg!(unix) {
        true => "false\nno error\nEBADF\nparentx end worker\ntrue\n",
        false => "false\nEBADF\nEBADF\nparent end worker\ntrue\n",
    };
    assert_eq!((status, out.as_str()), (0, want));
}
