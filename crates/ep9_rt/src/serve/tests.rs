//! Tests S1 to S12 of `Ep9.serve` with the VM in the process (R40 W4-4): the lazy start, a round
//! trip, the keep-table rule (H40 rule 9), the options, their defaults and errors, one write for a
//! batch, a server that ended, the `Date` text, the ticks of a request, the `fetch` function, the
//! `Host` and the header lines of a request, the request token.
//! The end-to-end cases are in `tests/serve.rs`.
//!
//! A run is on its own thread (60 s); a guard terminates it after 30 s; each socket has a 10 s
//! limit.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use ep9_http::{FixDate, Limits, imf_fixdate};
use ep9_vm::Local;

use crate::net::http::{FIELD, ServerOptions};
use crate::options::{Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

const LIMIT: Duration = Duration::from_secs(30);
const SOCKET: Duration = Duration::from_secs(10);

type Output = Arc<Mutex<Vec<u8>>>;

fn text(buf: &Output) -> String {
    let b = buf.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8_lossy(&b).into_owned()
}

/// What a run gives.
struct Ran {
    status: u8,
    out: String,
    /// The writes of whole batches.
    flushes: usize,
    /// The handler promises that got reactions.
    reactions: usize,
    /// The ends of requests that the VM saw: 1 for each task or turn with an answer.
    ended: usize,
    /// The settings of each server that listened.
    listened: Vec<ServerOptions>,
    /// The IO runtime was made.
    io: bool,
    /// The sweep timer is there at the end.
    sweep: bool,
    /// The cells of more than a page (256 KiB) that a GC at the end leaves.
    large_cells: usize,
    /// The GCs of the run, and those of them that ran between two turns.
    gcs: (u64, u64),
    /// The idle trims that a request put off.
    held_trims: usize,
}

/// Runs the module code `code` on a thread with a 64 MiB stack. A client sees the output of the
/// run (it waits for "listening <port>").
fn run(code: &str, client: impl FnOnce(Output) + Send + 'static) -> Ran {
    let entry = Entry::Eval {
        code: code.to_string(),
        kind: EntryKind::Auto,
    };
    run_entry(entry, None, client)
}

/// [`run`] for any entry; `port`: the default-export rule.
fn run_entry(entry: Entry, port: Option<u16>, client: impl FnOnce(Output) + Send + 'static) -> Ran {
    run_entry_with(entry, port, |_| {}, client)
}

/// [`run`] with a setup hook invoked on the freshly created [`Runtime`] before `run_main`.
fn run_with_setup(
    code: &str,
    setup: impl FnOnce(&mut Runtime) + Send + 'static,
    client: impl FnOnce(Output) + Send + 'static,
) -> Ran {
    let entry = Entry::Eval {
        code: code.to_string(),
        kind: EntryKind::Auto,
    };
    run_entry_with(entry, None, setup, client)
}

fn run_entry_with(
    entry: Entry,
    port: Option<u16>,
    setup: impl FnOnce(&mut Runtime) + Send + 'static,
    client: impl FnOnce(Output) + Send + 'static,
) -> Ran {
    let buf = Output::default();
    let opts = RuntimeOptions {
        entry,
        port,
        stdio: Stdio::Capture(Arc::clone(&buf)),
        ..RuntimeOptions::default()
    };
    let (tx, rx) = mpsc::channel();
    let out = Arc::clone(&buf);
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(opts).expect("a runtime");
            setup(&mut rt);
            let term = rt.isolate().terminate_handle();
            let waker = rt.waker();
            let (end, life) = mpsc::channel::<()>();
            std::thread::spawn(move || {
                if life.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
                    eprintln!("time guard 30 s: terminate the runtime");
                    term.terminate();
                    waker.wake();
                }
            });
            let status = rt.run_main();
            drop(end);
            let s = rt.isolate().gc_stats();
            let gcs = (s.collections, s.quiet_collections);
            rt.isolate().collect_garbage();
            let large_cells = rt.isolate().gc_stats().large_cells;
            let shared = rt.shared();
            let _ = tx.send(Ran {
                status,
                out: text(&out),
                flushes: shared.serve.flushes.get(),
                reactions: shared.serve.reactions.get(),
                ended: shared.serve.ended.get(),
                listened: shared.serve.listened.take(),
                io: shared.lp.io_started(),
                sweep: shared.serve.sweep.get().is_some(),
                large_cells,
                gcs,
                held_trims: shared.serve.held_trims.get(),
            });
        })
        .expect("a thread");
    let client = std::thread::spawn(move || client(buf));
    let ran = rx.recv_timeout(2 * LIMIT).expect("the run ends in 60 s");
    client
        .join()
        .unwrap_or_else(|_| panic!("the client failed; the output:\n{}", ran.out));
    ran
}

fn test_sleep_ms<'s>(
    _cx: &mut ep9_vm::Cx<'s>,
    _this: Local<'s>,
    args: ep9_vm::Args<'s>,
    _new_target: Local<'s>,
) -> ep9_vm::JsResult<Local<'s>> {
    let ms = args.get(0).as_number().unwrap_or(0.0).max(0.0) as u64;
    std::thread::sleep(Duration::from_millis(ms));
    Ok(Local::undefined())
}

fn test_sleep_next_sec<'s>(
    _cx: &mut ep9_vm::Cx<'s>,
    _this: Local<'s>,
    _args: ep9_vm::Args<'s>,
    _new_target: Local<'s>,
) -> ep9_vm::JsResult<Local<'s>> {
    let start_sec = super::unix_duration().as_secs();
    loop {
        let d = super::unix_duration();
        if d.as_secs() > start_sec && d.subsec_millis() >= 25 {
            break;
        }
        let wait = if d.as_secs() <= start_sec {
            Duration::from_nanos(1_000_000_000u64.saturating_sub(u64::from(d.subsec_nanos())))
                + Duration::from_millis(25)
        } else {
            Duration::from_millis(5)
        };
        std::thread::sleep(wait);
    }
    Ok(Local::undefined())
}

/// `__testForged(src, list)`: a Response with the status 200 and a header list that nothing checked.
fn test_forged<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: Local<'s>,
    args: ep9_vm::Args<'s>,
    _new_target: Local<'s>,
) -> ep9_vm::JsResult<Local<'s>> {
    let lib = crate::web::fetch_lib(cx)?;
    crate::web::forged_response(cx, lib, args.get(0), args.get(1))
}

/// Registers CPU-yielding test-only sleep globals for JS handlers (avoiding busy-spin CPU
/// starvation on low-vCPU CI runners while keeping delays inside the JS handler turn).
fn register_sleep_helpers(rt: &mut Runtime) {
    rt.isolate()
        .register_host_function("__testSleepMs", 1, test_sleep_ms);
    rt.isolate()
        .register_host_function("__testSleepNextSec", 0, test_sleep_next_sec);
}

fn no_client(_: Output) {}

/// The port behind the `n`-th "listening " of the output (30 s limit).
fn port(buf: &Output, n: usize) -> u16 {
    let t0 = Instant::now();
    loop {
        let out = text(buf);
        if let Some(line) = out
            .lines()
            .filter_map(|l| l.split_once("listening ")?.1.rsplit(':').next())
            .nth(n)
            && out.ends_with('\n')
        {
            return line.parse().expect("a port");
        }
        assert!(t0.elapsed() < LIMIT, "no listening line\n{out}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Writes `data` to `port` and reads to EOF.
fn ask(port: u16, data: &str) -> io::Result<String> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, SOCKET)?;
    s.set_read_timeout(Some(SOCKET))?;
    s.set_write_timeout(Some(SOCKET))?;
    s.write_all(data.as_bytes())?;
    let mut got = String::new();
    s.read_to_string(&mut got)?;
    Ok(got)
}

fn get(port: u16, path: &str) -> String {
    ask(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n"),
    )
    .expect("an answer")
}

/// S1: a run that does not serve does no work for it: no lib, no IO runtime, no timer.
#[test]
fn s1_the_global_is_lazy() {
    let r = run(
        "const K = globalThis[Symbol.for('ep9.rt')];
         const d = Object.getOwnPropertyDescriptor(globalThis, 'Ep9');
         print(typeof d.get, d.enumerable, d.configurable, 'ep9:serve' in K.mods, 'ep9:fetch' in K.mods);
         print(typeof Ep9, typeof Ep9.serve, Ep9.serve.length, 'ep9:serve' in K.mods);
         const e = Object.getOwnPropertyDescriptor(globalThis, 'Ep9');
         print(e.value === Ep9, e.writable, e.enumerable, e.configurable);",
        no_client,
    );
    assert_eq!(
        (r.status, r.out.as_str()),
        (
            0,
            "function false true false false\nobject function 1 true\ntrue true false true\n"
        )
    );
    assert!(!r.io && !r.sweep, "no IO runtime and no timer");
    // A write first: the program's value (the lib does not run).
    let r = run(
        "Ep9 = 5; print(Ep9, 'ep9:serve' in globalThis[Symbol.for('ep9.rt')].mods);",
        no_client,
    );
    assert_eq!((r.status, r.out.as_str()), (0, "5 false\n"));
}

/// S2: a round trip; the run ends by itself after `stop()`, and its sweep timer does not hold it.
#[test]
fn s2_a_round_trip() {
    let r = run(
        "const opts = { port: 0, fetch(req) {
           print(req.method, new URL(req.url).pathname, this === opts, arguments.length);
           s.stop();
           return new Response('hello');
         } };
         const s = Ep9.serve(opts);
         print(s.hostname, typeof s.port, Object.keys(s).join());
         print('listening ' + s.port);",
        |buf| {
            let got = get(port(&buf, 0), "/a");
            assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "{got}");
            assert!(got.ends_with("\r\n\r\nhello"), "{got}");
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(
        r.out
            .starts_with("127.0.0.1 number port,hostname,stop\nlistening "),
        "{}",
        r.out
    );
    assert!(r.out.ends_with("GET /a true 1\n"), "{}", r.out);
    assert!(r.io);
    assert_eq!(r.flushes, 1);
}

/// `__testDispatch(token, server)`: the request turn of a GET for the server with this id.
fn test_dispatch<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: Local<'s>,
    args: ep9_vm::Args<'s>,
    _new_target: Local<'s>,
) -> ep9_vm::JsResult<Local<'s>> {
    let token = super::token_arg(cx, args.get(0))?;
    let rt = crate::node::shared(cx)?;
    let env = super::Env::of_runtime(cx)?;
    let turn = super::Turn {
        server: args.get(1),
        method: env.method(cx, 0)?,
        url: cx.new_string("http://a/")?.into(),
        body: Local::null(),
    };
    let wait = super::ep9::dispatch(cx, env, &rt, token, &turn)?;
    Ok(wait.map_or(Local::undefined(), Local::from))
}

/// `__testSettle(token, v)`: the value `v` of the promise of `fetch`.
fn test_settle<'s>(
    cx: &mut ep9_vm::Cx<'s>,
    _this: Local<'s>,
    args: ep9_vm::Args<'s>,
    _new_target: Local<'s>,
) -> ep9_vm::JsResult<Local<'s>> {
    let (id, seq) = super::token_arg(cx, args.get(0))?;
    let rt = crate::node::shared(cx)?;
    let env = super::Env::of_runtime(cx)?;
    super::ep9::settle(cx, env, &rt, id, seq, args.get(1))?;
    Ok(Local::undefined())
}

/// The 2 steps of a request turn as functions: no function of the runtime gives them to a program.
fn register_turn_helpers(rt: &mut Runtime) {
    let isolate = rt.isolate();
    isolate.register_host_function("__testDispatch", 2, test_dispatch);
    isolate.register_host_function("__testSettle", 2, test_settle);
}

/// S3: a value that is no token is a TypeError, a late token does nothing, and a server that is not there
/// is a TypeError; never a panic. H40 rule 9 for the export that the global `Ep9` reads.
#[test]
fn s3_broken_records_and_tokens() {
    let r = run_with_setup(
        "const K = globalThis[Symbol.for('ep9.rt')];
         const t = (f) => { try { print('no error', f()); } catch (e) { print(e.name + ': ' + e.message); } };
         K.mods['ep9:serve'] = 1;
         t(() => Ep9);
         delete K.mods['ep9:serve'];
         t(() => typeof Ep9.serve);
         for (const token of ['x', 1.5, 2 ** 52, 7]) t(() => __testSettle(token, new Response('a')));
         t(() => __testDispatch(undefined, 3));
         t(() => __testSettle(2 ** 26, 1));
         t(() => __testSettle(2 ** 26, new Response('a')));
         t(() => __testDispatch(2 ** 26, 3));",
        register_turn_helpers,
        no_client,
    );
    let token = "TypeError: ep9_rt: not a request token\n";
    let want = [
        "TypeError: ep9_rt: an internal record is not an object\n",
        "no error function\n",
        token,
        token,
        token,
        token,
        token,
        // A late error: the report, and no answer.
        "ep9rt: Ep9.serve: fetch gave no Response: 1\nno error undefined\n",
        "no error undefined\n",
        "TypeError: ep9_rt: Ep9.serve has no such server\n",
    ];
    assert_eq!((r.status, r.out), (0, want.concat()));
}

/// S3: what a program does to all that it can reach of the keep table changes nothing for a server: its
/// state is in the private record. Before the server is made, and in each request.
#[test]
fn s3_a_program_cannot_take_the_state_of_a_server() {
    let r = run(
        "const K = globalThis[Symbol.for('ep9.rt')];
         let ran = 0;
         const spoil = () => {
           for (const key of [0, 1])
             Object.defineProperty(K, key, { configurable: true, get() { ran++; }, set() { ran++; } });
           for (const name of ['ep9:serve', 'ep9:fetch', 'ep9:url']) K.mods[name] = { Request() { ran++; } };
           for (const name of ['ep9:serve', 'ep9:fetch', 'ep9:url']) delete K.mods[name];
         };
         const first = Request;
         spoil();
         let left = 3;
         const s = Ep9.serve({ port: 0, async fetch(req) {
           spoil();
           if (--left === 0) { s.stop(); print('getters and setters that ran:', ran); }
           if (!(req instanceof first)) return new Response('another class');
           await null;
           spoil();
           return new Response(new URLSearchParams({ a: req.url.slice(-1) }));
         } });
         // The classes and the servers are the same ones when their records are made again.
         spoil();
         const lazy = Object.getOwnPropertyDescriptor(globalThis, 'Response').get;
         print(typeof lazy, lazy() === Response, new Response(null, { headers: new Headers({ b: 'c' }) }).headers.get('b'));
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            for i in 0..3 {
                let got = get(p, &format!("/{i}"));
                assert!(got.ends_with(&format!("\r\n\r\na={i}")), "{got}");
            }
        },
    );
    let lines = r.out.lines().filter(|l| !l.starts_with("listening "));
    let want = ["function true c", "getters and setters that ran: 0"];
    assert_eq!((r.status, lines.collect::<Vec<&str>>()), (0, want.to_vec()));
}

/// S3: a number key of `Object.prototype` has no effect on the lists that the server keeps: a setter gets
/// nothing, and a value that is read-only refuses nothing.
#[test]
fn s3_a_number_key_on_the_object_prototype() {
    for odd in [
        "get() {}, set() { print('a setter ran'); }",
        "value: 1, writable: false",
    ] {
        let code = format!(
            "for (const key of [0, 1])
               Object.defineProperty(Object.prototype, key, {{ {odd}, configurable: true }});
             const s = Ep9.serve({{ port: 0, async fetch() {{
               s.stop();
               await null;
               return new Response(null);
             }} }});
             print('listening ' + s.port);"
        );
        let r = run(&code, |buf| {
            let got = get(port(&buf, 0), "/");
            assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "{got}");
        });
        assert_eq!(
            (r.status, r.out.lines().count()),
            (0, 1),
            "{odd}: {}",
            r.out
        );
    }
}

/// S3: a body with no end (`toString` of a URLSearchParams gives no text and no Uint8Array) is a 500 with a
/// report, and not an answer that never comes; the bytes of a Uint8Array are the body.
#[test]
fn s3_a_body_with_no_end() {
    let r = run(
        "const s = Ep9.serve({ port: 0, fetch(req) {
           const p = new URLSearchParams();
           p.toString = () => req.url.endsWith('/bytes') ? new Uint8Array([65, 66]) : 5;
           if (req.url.endsWith('/bytes')) s.stop();
           return new Response(p);
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            let got = get(p, "/number");
            assert!(got.starts_with("HTTP/1.1 500 "), "{got}");
            let got = get(p, "/bytes");
            assert!(
                got.starts_with("HTTP/1.1 200 ") && got.ends_with("\r\n\r\nAB"),
                "{got}"
            );
        },
    );
    let lines = r.out.lines().filter(|l| !l.starts_with("listening "));
    let want = ["ep9rt: Ep9.serve: TypeError: ep9_rt: not a body"];
    assert_eq!((r.status, lines.collect::<Vec<&str>>()), (0, want.to_vec()));
}

/// S3: code of a `node:vm` context calls the functions of the main realm, which find the state of the main
/// realm: the classes and the server are made by calls that come from the context, `fetch` is a function of
/// the context, and so is the one that stops the server.
#[test]
fn s3_a_server_of_a_vm_context() {
    let r = run(
        "const box = { main: globalThis, print, p: new URLSearchParams({ a: 'b' }) };
         require('vm').runInNewContext(`
           const { Ep9, Response, Request } = main;
           const s = Ep9.serve({ port: 0, async fetch(req) {
             if (req.url.endsWith('/stop')) s.stop();
             await null;
             const { headers } = new Request(req, { headers: { x: req.headers.get('host') } });
             return new Response(p, { headers });
           } });
           print('listening ' + s.port);
         `, box);
         // A server of the main realm beside it: one record for both.
         const b = Ep9.serve({ port: 0, fetch() { b.stop(); return new box.main.Response('main'); } });
         print('listening ' + b.port);",
        |buf| {
            for (server, path, end) in [(0, "/", "a=b"), (1, "/", "main"), (0, "/stop", "a=b")] {
                let got = get(port(&buf, server), path);
                assert!(got.starts_with("HTTP/1.1 200 "), "{got}");
                assert!(got.ends_with(&format!("\r\n\r\n{end}")), "{got}");
                assert_eq!(got.contains("x: h\r\n"), server == 0, "{got}");
            }
        },
    );
    assert_eq!((r.status, r.out.lines().count()), (0, 2), "{}", r.out);
}

/// S4: the options and their errors.
#[test]
fn s4_the_options() {
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    let used = taken.local_addr().expect("an address").port();
    let code = format!(
        "const t = (o) => {{ try {{ Ep9.serve(o).stop(); print('ok'); }} catch (e) {{ print(e.name, e.code, e.message); }} }};
         const fetch = () => new Response('x');
         t(); t(1); t({{}}); t({{ fetch: 1 }});
         for (const port of [-1, 1.5, 65536, '80', null, NaN]) t({{ fetch, port }});
         t({{ fetch, port: 0, hostname: 'a.example' }});
         t({{ fetch, port: 0, hostname: 1 }});
         t({{ fetch, port: 0, hostname: 'localhost' }});
         for (const v of [-1, 2 ** 30 + 1, 'x']) t({{ fetch, port: 0, maxBodyBytes: v }});
         t({{ fetch, port: 0, headerTimeoutMs: 0 }});
         t({{ fetch, port: 0, idleTimeoutMs: 2 ** 31 }});
         t({{ fetch, port: {used} }});
         // Each option is read once, in this order.
         const order = [];
         const o = new Proxy({{ fetch, port: 0 }}, {{ get(a, k) {{ order.push(k); return a[k]; }} }});
         const s = Ep9.serve(o);
         s.stop(); s.stop();
         print(order.join());"
    );
    let r = run(&code, no_client);
    drop(taken);
    let want = format!(
        "TypeError undefined Ep9.serve: the options must be an object\n\
         TypeError undefined Ep9.serve: the options must be an object\n\
         TypeError undefined Ep9.serve: fetch must be a function\n\
         TypeError undefined Ep9.serve: fetch must be a function\n\
         {}\
         TypeError undefined Ep9.serve: hostname must be an IP address or \"localhost\", not \"a.example\"\n\
         TypeError undefined Ep9.serve: hostname must be a string\n\
         ok\n\
         {}\
         TypeError undefined Ep9.serve: headerTimeoutMs must be an integer from 1 to 2147483647\n\
         TypeError undefined Ep9.serve: idleTimeoutMs must be an integer from 1 to 2147483647\n\
         Error EADDRINUSE listen EADDRINUSE: address already in use 127.0.0.1:{used}\n\
         fetch,port,hostname,maxBodyBytes,headerTimeoutMs,idleTimeoutMs\n",
        "TypeError undefined Ep9.serve: port must be an integer from 0 to 65535\n".repeat(6),
        "TypeError undefined Ep9.serve: maxBodyBytes must be an integer from 0 to 1073741824\n"
            .repeat(3),
    );
    assert_eq!((r.status, r.out.as_str()), (0, want.as_str()));
}

/// S4: the URL of a request with no `Host` (HTTP/1.0) has the host of the server: for an IPv6 address
/// the text that the URL parser gives, in each form that `hostname` can have. The settings are made
/// before the listen, which fails on a machine with no IPv6.
#[test]
fn s4_the_host_of_an_ipv6_server() {
    for (hostname, host) in [
        ("::1", "[::1]"),
        ("0:0:0:0:0:0:0:1", "[::1]"),
        ("::ffff:127.0.0.1", "[::ffff:7f00:1]"),
    ] {
        let r = run(
            &format!(
                "try {{ Ep9.serve({{ port: 0, hostname: '{hostname}', fetch() {{}} }}).stop(); }} catch {{}}"
            ),
            no_client,
        );
        assert_eq!(r.status, 0, "{}", r.out);
        let [o] = &r.listened[..] else {
            panic!("1 server: {:?}", r.listened);
        };
        let mut url = super::target::Href::default();
        let ok = super::target::url_of(o.host.as_bytes(), b"/x", &mut url).is_ok();
        assert_eq!(
            (o.host.as_str(), ok, url.as_str()),
            (host, true, format!("http://{host}/x").as_str()),
            "{hostname}"
        );
    }
}

/// S4: the limits are on by default, the same ones for `Ep9.serve` and for the default-export rule
/// (R40 3.2, 3.6).
#[test]
fn s4_the_defaults() {
    fn check(r: &Ran) {
        assert_eq!(r.status, 0, "{}", r.out);
        let [o] = &r.listened[..] else {
            panic!("1 server: {:?}", r.listened);
        };
        assert_eq!(o.host, "127.0.0.1");
        assert_eq!(o.header_timeout, Duration::from_secs(60));
        assert_eq!(o.idle_timeout, Duration::from_secs(5));
        assert_eq!(o.limits, Limits::default());
        let l = o.limits;
        assert_eq!(
            (l.max_head, l.max_headers, l.max_body, l.require_host),
            (16 << 10, 100, 1 << 20, true)
        );
    }
    check(&run(
        "Ep9.serve({ port: 0, fetch() {} }).stop();",
        no_client,
    ));
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/hono/serve/default-object.mjs");
    check(&run_entry(Entry::File(file), Some(0), |buf| {
        get(port(&buf, 0), "/stop");
    }));
    // The default port is 3000. Another program can have it: then the error names it.
    let r = run(
        "try {
           const s = Ep9.serve({ fetch() {} });
           s.stop();
           print(s.port);
         } catch (e) {
           print(e.message.startsWith('listen ') ? e.message.split(':').pop() : e);
         }",
        no_client,
    );
    assert_eq!((r.status, r.out.as_str()), (0, "3000\n"));
}

/// S4: 2 servers at once, each with its own handler and `this`; one stops, the other goes on;
/// the id of the stopped one is given again. User code cannot clear the sweep timer.
#[test]
fn s4_two_servers() {
    let r = run(
        "const make = (name) => {
           const o = { name, port: 0, fetch(req) {
             if (req.url.endsWith('/next')) { servers.b.stop(); servers.c = make('c'); }
             if (req.url.endsWith('/stop')) servers[this.name].stop();
             return new Response(this.name);
           } };
           const s = Ep9.serve(o);
           print('listening ' + s.port);
           return s;
         };
         const servers = {};
         servers.a = make('a');
         servers.b = make('b');
         for (let id = 0; id < 1000; id++) clearTimeout(id);",
        |buf| {
            let (a, b) = (port(&buf, 0), port(&buf, 1));
            assert!(get(a, "/").ends_with("\na"));
            assert!(get(b, "/").ends_with("\nb"));
            assert!(get(a, "/next").ends_with("\na"));
            let c = port(&buf, 2);
            assert!(get(c, "/").ends_with("\nc"));
            assert!(ask(b, "x").is_err(), "b is closed");
            assert!(get(c, "/stop").ends_with("\nc"));
            assert!(get(a, "/stop").ends_with("\na"));
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(r.sweep, "the servers have their timer: {}", r.out);
}

/// S5, F8: 5 pipelined requests of 1 read give 1 write; the last one stops the server. F4: the
/// promise of `/2` is ready after the drain, so it gets no reaction.
#[test]
fn s5_one_write_for_a_batch() {
    let r = run(
        "const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/4') s.stop();
           return path === '/2' ? Promise.resolve(new Response(path)) : new Response(path);
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            let five = (0..5)
                .map(|i| format!("GET /{i} HTTP/1.1\r\nHost: h\r\n\r\n"))
                .collect::<String>();
            let got = ask(p, &five).expect("5 answers");
            let bodies = got
                .split("\r\n\r\n")
                .skip(1)
                .map(|s| &s[..2])
                .collect::<Vec<&str>>();
            assert_eq!(bodies, ["/0", "/1", "/2", "/3", "/4"]);
            assert_eq!(got.matches("Connection: close").count(), 1, "{got}");
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
    assert_eq!((r.flushes, r.reactions, r.ended), (1, 0, 1));
}

/// S5: a task runs at most 16 pipelined requests, then the timers and the other connections get
/// their turn: 40 requests of 1 read are 3 tasks. A task with 64 KiB of answers ends too. A promise
/// that waits gets its 2 reactions.
#[test]
fn s5_the_end_of_a_batch() {
    let serve = |body: &str, count: usize| {
        let code = format!(
            "let n = 0;
             const s = Ep9.serve({{ port: 0, async fetch(req) {{
               if (++n === {count}) {{ s.stop(); await new Promise((r) => setTimeout(r, 1)); }}
               return new Response({body});
             }} }});
             print('listening ' + s.port);"
        );
        run(&code, move |buf| {
            let all = "GET / HTTP/1.1\r\nHost: h\r\n\r\n".repeat(count);
            let got = ask(port(&buf, 0), &all).expect("the answers");
            assert_eq!(got.matches("HTTP/1.1 200 OK").count(), count);
        })
    };
    let r = serve("'x'", 40);
    assert_eq!((r.status, r.out.lines().count()), (0, 1), "{}", r.out);
    // The last answer is outside a task: in the turn of the timer.
    assert_eq!((r.flushes, r.reactions, r.ended), (3, 1, 4));
    // 3 answers of 30,000 bytes pass the mark. The last request has a task with no answer.
    let r = serve("'x'.repeat(30_000)", 10);
    assert_eq!((r.flushes, r.reactions, r.ended), (3, 1, 4));
}

/// S5: for the VM a request ends with its answer, also with a late one (the client left in the middle).
/// The turns of a handler that waits end nothing, nor does a request that never gets an answer, and a
/// program that serves nothing never ends one.
#[test]
fn s5_only_an_answer_ends_a_request() {
    let r = run(
        "const later = (f, ms) => { setTimeout(f, ms); }; let late, bad;
         const s = Ep9.serve({ port: 0, async fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/never') return new Promise(() => {});
           if (path === '/late') return new Promise((r) => { late = r; });
           if (path === '/bad') return new Promise((_, r) => { bad = r; });
           for (let i = 0; i < 20; i++) await new Promise((r) => later(r, 1));
           if (path === '/go') { later(() => late(new Response('x')), 1); later(() => bad(1), 2); }
           if (path === '/end') s.stop();
           return new Response('x');
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            // 1 end.
            assert!(get(p, "/").starts_with("HTTP/1.1 200"));
            // The clients leave, and the server knows it. No end.
            for path in ["/never", "/late", "/bad"] {
                let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).expect("connect");
                s.set_read_timeout(Some(SOCKET)).expect("read timeout");
                s.write_all(format!("GET {path} HTTP/1.1\r\nHost: h\r\n\r\n").as_bytes())
                    .expect("a request");
                s.shutdown(Shutdown::Write).expect("a shutdown");
                let mut got = String::new();
                s.read_to_string(&mut got).expect("the end");
                assert_eq!(got, "");
            }
            // 1 end, and 1 for each of the 2 late answers. Then 1.
            assert!(get(p, "/go").starts_with("HTTP/1.1 200"));
            assert!(get(p, "/end").starts_with("HTTP/1.1 200"));
        },
    );
    assert_eq!((r.status, r.reactions, r.ended), (0, 6, 5), "{}", r.out);
    let code = "let n = 0;
        const go = () => { if (++n < 50) setImmediate(go); else setTimeout(() => print('done'), 1); };
        go();";
    let r = run(code, |_| {});
    assert_eq!((r.status, r.ended), (0, 0), "{}", r.out);
}

/// S6: a stopped server lets go of its options object (and so of its `fetch` function) at the sweep
/// after its last connection, while the run goes on. A server that still listens keeps it.
/// 1 of the 10 may stay: a stale word on the native stack can hold it (the conservative scan). A
/// debug build for x86-64 does so for any number of servers. A server that is not let go keeps all.
#[test]
fn s6_a_stopped_server_is_garbage() {
    let r = run(
        "const make = () => {
           const o = { port: 0, idleTimeoutMs: 40, fetch: () => new Response('x') };
           return [Ep9.serve(o), new WeakRef(o)];
         };
         // The values leave with the frame of this function.
         const stopped = (n) => {
           const all = Array.from({ length: n }, make);
           all.forEach(([s]) => s.stop());
           return all.map(([, ref]) => ref);
         };
         const [live, liveRef] = make();
         const refs = stopped(10);
         const alive = () => refs.filter((r) => r.deref() !== undefined).length;
         let left = 10;
         for (let i = 0; i < 100 && left > 1; i++) {
           await new Promise((resolve) => setTimeout(resolve, 10));
           gc();
           left = alive();
         }
         print(left <= 1 || left, liveRef.deref() !== undefined);
         live.stop();",
        no_client,
    );
    assert_eq!((r.status, r.out.as_str()), (0, "true true\n"));
}

/// S6: a new server gets the id of one that is gone, and keeps its `fetch`: also a server that a getter of
/// the program starts while the runtime forgets the old one, at each place of `K` that a program can write.
#[test]
fn s6_a_new_server_with_the_id_of_an_old_one() {
    let r = run(
        "const K = globalThis[Symbol.for('ep9.rt')];
         const old = [1, 2].map(() => Ep9.serve({ port: 0, idleTimeoutMs: 40, fetch: () => new Response('old') }));
         let s;
         const start = () => {
           if (s) return;
           s = Ep9.serve({ port: 0, fetch() { s.stop(); return new Response('new'); } });
         };
         for (const [o, key] of [[K, 0], [K, 1], [K, 'mods'], [K.mods, 'ep9:serve'], [K.mods, 'ep9:fetch']]) {
           const value = o[key];
           Object.defineProperty(o, key, { configurable: true, get() { start(); return value; }, set() {} });
         }
         const { mods } = Object.getOwnPropertyDescriptors(K);
         for (const o of old) o.stop();
         // The sweep of the servers comes in each 10 ms.
         setTimeout(() => {
           Object.defineProperty(K, 'mods', mods);
           start();
           setTimeout(() => print('listening ' + s.port), 100);
         }, 300);",
        |buf| {
            let got = get(port(&buf, 0), "/");
            assert!(got.ends_with("\r\n\r\nnew"), "{got}");
        },
    );
    assert_eq!((r.status, r.out.lines().count()), (0, 1), "{}", r.out);
}

/// S6: after the sweep the lib does not know a stopped server, also when it got the last request.
#[test]
fn s6_a_stopped_server_gets_no_request() {
    let r = run_with_setup(
        "let left = 500;
         const check = () => {
           try {
             __testDispatch(2 ** 26, 0);
           } catch (e) {
             print(e.message);
             return;
           }
           if (--left > 0) setTimeout(check, 10);
           else print('the server is still there');
         };
         const s = Ep9.serve({ port: 0, idleTimeoutMs: 400, fetch(req) {
           if (req.url.endsWith('/stop')) { s.stop(); check(); }
           return new Response('x');
         } });
         print('listening ' + s.port);",
        register_turn_helpers,
        |buf| assert!(get(port(&buf, 0), "/stop").ends_with("\nx")),
    );
    let (_, out) = r.out.split_once('\n').expect("the listening line");
    let want = "ep9_rt: Ep9.serve has no such server\n";
    assert_eq!((r.status, out), (0, want));
}

/// S7, F5: the `Date` text is made once for a second, and it is the text of that second.
#[test]
fn s7_the_date_text() {
    let st = super::State::default();
    let t = 1_797_500_000;
    assert_eq!(st.date(t).as_bytes(), b"Thu, 17 Dec 2026 09:33:20 GMT");
    assert_eq!(st.date(t).as_bytes(), &imf_fixdate(t));
    let kept = FixDate::try_from_bytes([b'-'; 29]).expect("valid ASCII");
    st.date.set(Some((t, kept)));
    assert_eq!(st.date(t), kept, "the same second: not made again");
    assert_eq!(st.date(t + 1).as_bytes(), &imf_fixdate(t + 1));
    assert_eq!(
        st.date(t).as_bytes(),
        &imf_fixdate(t),
        "a clock that goes back"
    );
}

/// S8, H40 rule 2: the ticks that a request pushes run before its promise jobs: from the handler,
/// from a tick, from a job. An answer can wait for a tick.
#[test]
fn s8_the_ticks_of_a_request() {
    let r = run(
        "const routes = {
           '/none': () => new Response('none'),
           '/sync'() {
             process.nextTick(() => { print('tick'); process.nextTick(print, 'tick of a tick'); });
             queueMicrotask(() => { print('job'); process.nextTick(print, 'tick of a job'); });
             return new Response('sync');
           },
           async '/async'() {
             process.nextTick(print, 'tick');
             await null;
             print('job');
             process.nextTick(print, 'tick of a job');
             await null;
             print('next job');
             return new Response('async');
           },
           '/tick': () => new Promise((r) => process.nextTick(r, new Response('tick'))),
           '/job': () => Promise.resolve().then(routes['/tick']),
           '/timer': () => new Promise((r) => setTimeout(() => routes['/tick']().then(r), 1)),
           '/stop'() { s.stop(); return new Response('stop'); },
         };
         const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           print(path);
           return routes[path]();
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            for (path, end) in [
                ("/none", "none"),
                ("/sync", "sync"),
                ("/none", "none"),
                ("/async", "async"),
                ("/tick", "tick"),
                ("/none", "none"),
                ("/job", "tick"),
                ("/timer", "tick"),
                ("/sync", "sync"),
                ("/stop", "stop"),
            ] {
                let got = get(p, path);
                assert!(got.ends_with(&format!("\r\n\r\n{end}")), "{path}: {got}");
            }
        },
    );
    let (_, out) = r.out.split_once('\n').expect("the listening line");
    let want = "/none\n\
                /sync\ntick\ntick of a tick\njob\ntick of a job\n\
                /none\n\
                /async\ntick\njob\nnext job\ntick of a job\n\
                /tick\n/none\n/job\n/timer\n\
                /sync\ntick\ntick of a tick\njob\ntick of a job\n\
                /stop\n";
    assert_eq!((r.status, out), (0, want));
}

/// S8: a tick of a request throws. With a listener the ticks and the jobs behind it run, and the
/// request gets its answer; with no listener the run ends.
#[test]
fn s8_a_tick_that_throws() {
    let serve = |listener: &str, client: fn(u16)| {
        let code = format!(
            "{listener}
             const ticks = () => {{
               process.nextTick(() => {{ throw new Error('boom'); }});
               process.nextTick(print, 'tick behind');
               queueMicrotask(() => print('job behind'));
             }};
             const s = Ep9.serve({{ port: 0, fetch(req) {{
               if (req.url.endsWith('/stop')) s.stop();
               else ticks();
               const r = new Response('sent');
               return req.url.endsWith('/async') ? Promise.resolve(r) : r;
             }} }});
             print('listening ' + s.port);"
        );
        let r = run(&code, move |buf| client(port(&buf, 0)));
        let (_, out) = r.out.split_once('\n').expect("the listening line");
        (r.status, out.to_string())
    };
    let (status, out) = serve(
        "process.on('uncaughtException', (e, origin) => print(e.message, origin));",
        |p| {
            for path in ["/sync", "/async", "/stop"] {
                let got = get(p, path);
                assert!(got.ends_with("\r\n\r\nsent"), "{path}: {got}");
            }
        },
    );
    let once = "boom uncaughtException\ntick behind\njob behind\n";
    assert_eq!((status, out), (0, once.repeat(2)));
    for client in [
        // The answer was made before the drain.
        (|p| assert!(get(p, "/sync").ends_with("\r\n\r\nsent"))) as fn(u16),
        |p| {
            let ask = ask(p, "GET /async HTTP/1.1\r\nHost: h\r\n\r\n");
            assert!(ask.is_err() || ask.is_ok_and(|got| got.is_empty()));
        },
    ] {
        let (status, out) = serve("", client);
        assert_eq!(status, 1, "{out}");
        assert!(out.contains(": Uncaught Error: boom\n"), "{out}");
        assert!(!out.contains("behind"), "{out}");
    }
}

/// S9: each form of `fetch` gets the options as `this` and 1 argument: a Proxy, with or without
/// traps that throw, and a function whose `name` or `length` cannot be read. The servers answer in
/// turns.
#[test]
fn s9_the_fetch_function() {
    const FORMS: usize = 7;
    let r = run(
        "const serve = (form) => {
           const o = { port: 0, fetch: form(function (...args) {
             if (args[0].url.endsWith('/stop')) s.stop();
             return new Response(`${this === o} ${args.length} ${new.target}`);
           }) };
           const s = Ep9.serve(o);
           print('listening ' + s.port);
         };
         const no = () => { throw new Error('a read'); };
         serve((f) => f);
         serve((f) => new Proxy(f, {}));
         serve((f) => new Proxy(f, { apply: (f, self, args) => Reflect.apply(f, self, args) }));
         serve((f) => new Proxy(f, { get: no }));
         serve((f) => new Proxy(f, { getOwnPropertyDescriptor: no }));
         serve((f) => Object.defineProperty(f, 'name', { get: no }));
         serve((f) => Object.defineProperty(f, 'length', { get: no }));",
        |buf| {
            for path in ["/", "/", "/stop"] {
                for n in 0..FORMS {
                    let got = get(port(&buf, n), path);
                    assert!(got.ends_with("\r\n\r\ntrue 1 undefined"), "{n}: {got}");
                }
            }
        },
    );
    assert_eq!((r.status, r.out.lines().count()), (0, FORMS), "{}", r.out);
}

/// S9: a server that stops in its own handler, and a new one that gets its id or the one before it.
#[test]
fn s9_a_server_after_a_server() {
    let r = run(
        "let s;
         const serve = (name) => {
           const o = { name, port: 0, fetch(req) {
             const text = name + this.name;
             if (!req.url.endsWith('/')) s.stop();
             if (req.url.endsWith('/next')) serve(name + 1);
             return new Response(text);
           } };
           s = Ep9.serve(o);
           print('listening ' + s.port);
         };
         serve(1);",
        |buf| {
            for n in 0..6 {
                let last = if n == 5 { "/stop" } else { "/next" };
                for path in ["/", "/", last] {
                    let got = get(port(&buf, n), path);
                    let want = format!("\r\n\r\n{}", 2 * (n + 1));
                    assert!(got.ends_with(&want), "{n} {path}: {got}");
                }
            }
        },
    );
    assert_eq!((r.status, r.out.lines().count()), (0, 6), "{}", r.out);
}

/// S10: the URL of each request of a connection has the `Host` of that request.
#[test]
fn s10_the_host_of_each_request() {
    let r = run(
        "const s = Ep9.serve({ port: 0, fetch(req) {
           if (req.url.endsWith('/stop')) s.stop();
           return new Response(req.url);
         } });
         print('listening ' + s.port);",
        |buf| {
            let a = "a.example:3000";
            let cases = [
                (a, "/1", "http://a.example:3000/1"),
                (a, "/", "http://a.example:3000/"),
                (a, "/long/path?q=1", "http://a.example:3000/long/path?q=1"),
                ("b.example:3000", "/2", "http://b.example:3000/2"),
                ("b.example:300", "/3", "http://b.example:300/3"),
                ("b.example:3000", "/4", "http://b.example:3000/4"),
                ("b.example:80", "/5", "http://b.example/5"),
                (a, "/x/../6", "http://a.example:3000/6"),
                (a, "/7", "http://a.example:3000/7"),
                (a, "*", ""),
                (a, "/8", "http://a.example:3000/8"),
                ("A.example:3000", "/9", "http://a.example:3000/9"),
                (a, "http://other/10", "http://other/10"),
                (a, "/stop", "http://a.example:3000/stop"),
            ];
            let all = cases
                .iter()
                .map(|(host, target, _)| format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n"))
                .collect::<String>();
            let got = ask(port(&buf, 0), &all).expect("the answers");
            let got = got
                .split("HTTP/1.1 ")
                .skip(1)
                .filter_map(|answer| Some(answer.split_once("\r\n\r\n")?.1))
                .collect::<Vec<&str>>();
            assert_eq!(got, cases.map(|(_, _, url)| url));
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
}

/// The pairs of a header list that `ListBuilder` keeps on the Rust stack.
const PAIRS: usize = 16;

/// S11: `req.headers` has each line of the head, for a head with fewer lines than `PAIRS`, with
/// `PAIRS` lines, with more, and with the most that a request can have.
#[test]
fn s11_the_header_lines_of_a_request() {
    let r = run(
        "const s = Ep9.serve({ port: 0, fetch(req) {
           if (req.url.endsWith('/stop')) s.stop();
           return new Response([...req.headers].map(([name, value]) => `${name}=${value};`).join(''));
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            let most = Limits::default().max_headers - 1;
            for (lines, path) in [
                (1, "/"),
                (PAIRS - 1, "/"),
                (PAIRS, "/"),
                (PAIRS + 1, "/"),
                (most, "/"),
                (2, "/stop"),
            ] {
                let mut head = format!("GET {path} HTTP/1.1\r\nconnection: close\r\n");
                let mut want = "connection=close;".to_string();
                for i in 1..lines {
                    head += &format!("X-Line-{i:02}: Text {i}\r\n");
                    want += &format!("x-line-{i:02}=Text {i};");
                }
                let got = ask(p, &format!("{head}Host: h\r\n\r\n")).expect("an answer");
                let (_, got) = got.split_once("\r\n\r\n").expect("a head");
                // The names are sorted.
                let want = want.replacen(';', ";host=h;", 1);
                assert_eq!(got, want, "{lines} lines and the host");
            }
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
}

/// S11: a header line that comes twice, and an empty one, in each order of the reads: the Headers of the
/// request first (`r`: then only it has the list), or a copy first; the copy is a clone (`c`) or a new
/// Request. A change of the copy does not reach the request. (`show` gives the same in node for the same pairs.)
#[test]
fn s11_the_header_list_of_a_request_and_of_its_copies() {
    let r = run(
        "const show = (h) => [h.get('x-dup'), h.get('X-Two'), h.has('x-none'), [...h.keys()].length].join('|');
         const s = Ep9.serve({ port: 0, fetch(req) {
           const way = req.url.split('/').pop();
           const out = way.includes('r') ? [show(req.headers), show(new Headers(req.headers))] : [];
           const copy = way.includes('c') ? req.clone() : new Request(req);
           out.push(show(copy.headers));
           copy.headers.append('x-dup', '3');
           copy.headers.set('x-two', 'b');
           out.push(show(copy.headers), show(req.headers), show(new Headers(req.headers)));
           if (way === 'stop') s.stop();
           return new Response(out.join('\\n'));
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            // (`new Headers` of a list with an empty value joins the values of a name, then trims them)
            let (own, joined) = ("1, 2|a, |false|4", "1, 2|a,|false|4");
            for way in ["r", "rc", "x", "c", "stop"] {
                let head = format!(
                    "GET /{way} HTTP/1.1\r\nconnection: close\r\nX-Dup: 1\r\nX-Two: a\r\nHost: h\r\n\
                     x-dup: 2\r\nx-two:\r\n\r\n"
                );
                let got = ask(p, &head).expect("an answer");
                let (_, got) = got.split_once("\r\n\r\n").expect("a head");
                let got = got.lines().collect::<Vec<&str>>();
                let mut want = vec![own, "1, 2, 3|b|false|4", own, joined];
                if way.contains('r') {
                    want.splice(0..0, [own, joined]);
                }
                assert_eq!(got, want, "{way}");
            }
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
}

/// S12: a token gives its connection id and `seq` back, with no bit lost, and no other value is a
/// token (an id is at least 1).
#[test]
fn s12_the_request_token() {
    let mut rt = Runtime::new(RuntimeOptions::default()).expect("a runtime");
    rt.isolate()
        .with_cx(|cx| {
            let ends = [1, 0x155_5555, FIELD - 1];
            for id in ends {
                for seq in [0, ends[0], ends[1], ends[2]] {
                    let got = super::token_arg(cx, super::token_of(id, seq))?;
                    assert_eq!(got, (id, seq));
                }
            }
            let first = f64::from(FIELD);
            let text = cx.new_string("67108864")?.into();
            for v in [
                Local::number(0.0),
                Local::number(1.5),
                Local::number(first - 1.0),
                Local::number(first + 0.5),
                Local::number(first * first),
                Local::number(-first),
                Local::number(f64::INFINITY),
                Local::number(f64::NAN),
                Local::undefined(),
                text,
            ] {
                let Err(t) = super::token_arg(cx, v) else {
                    panic!("a token: {:?}", v.as_number());
                };
                let e = cx.catch_exception(t)?;
                let e = cx.to_rust_string(e)?;
                assert_eq!(e, "TypeError: ep9_rt: not a request token");
            }
            Ok(())
        })
        .expect("no throw");
}

/// S7: `State::date_at` caches the wall-clock second for its remaining monotonic sub-second
/// window minus [`super::DATE_SKEW_GUARD`], refreshes within the trailing 5 ms guard band, and
/// refreshes safely if `now` moves before the window.
#[test]
fn s7_the_date_window_caches_system_time_and_rolls_over() {
    use std::cell::Cell;

    let st = super::State::default();
    let t0 = Instant::now();
    let calls = Cell::new(0usize);
    let wall_secs = Cell::new(1_797_500_000u64);
    let wall_nanos = Cell::new(400_000_000u32);
    let wall = || {
        calls.set(calls.get() + 1);
        Duration::new(wall_secs.get(), wall_nanos.get())
    };

    // First call anchors `[t0, t0 + 595ms)` (600 ms remaining minus 5 ms skew guard).
    let d0 = st.date_at(t0, wall);
    assert_eq!(calls.get(), 1);
    assert_eq!(d0.as_bytes(), b"Thu, 17 Dec 2026 09:33:20 GMT");

    // Within the guarded window: zero additional wall-clock reads.
    assert_eq!(st.date_at(t0 + Duration::from_millis(100), wall), d0);
    assert_eq!(st.date_at(t0 + Duration::from_nanos(594_999_999), wall), d0);
    assert_eq!(calls.get(), 1);

    // Entering the trailing 5 ms skew guard (`t0 + 595ms`) with < 5 ms remaining refreshes
    // immediately and stores `None` so every subsequent call until rollover also reads `wall`.
    wall_nanos.set(997_000_000);
    assert_eq!(st.date_at(t0 + Duration::from_millis(595), wall), d0);
    assert_eq!(calls.get(), 2);
    assert_eq!(st.date_at(t0 + Duration::from_millis(596), wall), d0);
    assert_eq!(calls.get(), 3);

    // Crossing the second boundary (`t0 + 600ms`): formats next second and anchors 995 ms window.
    wall_secs.set(1_797_500_001);
    wall_nanos.set(0);
    let d1 = st.date_at(t0 + Duration::from_millis(600), wall);
    assert_eq!(calls.get(), 4);
    assert_eq!(d1.as_bytes(), b"Thu, 17 Dec 2026 09:33:21 GMT");

    // Guarded window `[t0 + 600ms, t0 + 1595ms)` hits cache, then refreshes at `t0 + 1595ms`.
    assert_eq!(
        st.date_at(t0 + Duration::from_nanos(1_594_999_999), wall),
        d1
    );
    assert_eq!(calls.get(), 4);
    wall_nanos.set(995_000_000);
    assert_eq!(st.date_at(t0 + Duration::from_millis(1_595), wall), d1);
    assert_eq!(calls.get(), 5);

    // Monotonic instant earlier than window start refreshes safely.
    wall_secs.set(1_797_500_002);
    wall_nanos.set(250_000_000);
    let d2 = st.date_at(t0, wall);
    assert_eq!(calls.get(), 6);
    assert_eq!(d2.as_bytes(), b"Thu, 17 Dec 2026 09:33:22 GMT");
}

/// S13: multi-connection batched turns with interleaved sync, microtask-async, timer-async,
/// throwing, and rejected handlers keep full per-request error/rejection/microtask isolation.
#[test]
fn s13_batched_multi_connection_sync_async_error_isolation() {
    let r = run(
        "let done = 0;
         const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/stop') { s.stop(); return new Response('stop'); }
           if (path === '/sync') {
             queueMicrotask(() => { done++; });
             return new Response('sync:' + done);
           }
           if (path === '/micro') {
             return Promise.resolve().then(() => new Response('micro:' + done));
           }
           if (path === '/timer') {
             return new Promise((r) => setTimeout(() => r(new Response('timer')), 5));
           }
           if (path === '/throw') {
             throw new Error('sync boom');
           }
           if (path === '/reject') {
             return Promise.reject(new Error('async boom'));
           }
           return new Response('other:' + path);
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            let paths = [
                ("/sync", 200u16, "sync:"),
                ("/throw", 500, "Internal Server Error"),
                ("/micro", 200, "micro:"),
                ("/reject", 500, "Internal Server Error"),
                ("/timer", 200, "timer"),
                ("/sync", 200, "sync:"),
                ("/micro", 200, "micro:"),
                ("/sync", 200, "sync:"),
            ];
            let mut conns = Vec::with_capacity(paths.len());
            for (path, _, _) in paths {
                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, p));
                let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
                s.set_read_timeout(Some(SOCKET)).expect("read timeout");
                s.set_write_timeout(Some(SOCKET)).expect("write timeout");
                s.set_nodelay(true).expect("nodelay");
                s.write_all(
                    format!("GET {path} HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .expect("write");
                conns.push(s);
            }
            for ((path, status, prefix), mut s) in paths.into_iter().zip(conns) {
                let mut got = String::new();
                s.read_to_string(&mut got).expect("read");
                assert!(
                    got.starts_with(&format!("HTTP/1.1 {status} ")),
                    "{path}: {got}"
                );
                let (_, body) = got.split_once("\r\n\r\n").expect("head");
                assert!(body.starts_with(prefix), "{path}: {body}");
            }
            assert!(get(p, "/stop").ends_with("\r\n\r\nstop"));
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(r.out.contains("sync boom"), "{}", r.out);
    assert!(r.out.contains("async boom"), "{}", r.out);
    assert!(!r.out.contains("Uncaught"), "{}", r.out);
}

/// S13: a `process.exit(n)` or uncaught `nextTick` throw mid-batch flushes answers already
/// produced on that connection and stops subsequent requests in the same batch from running.
#[test]
fn s13_batch_stops_immediately_on_exit_or_uncaught_tick() {
    // 1. Pipelined `/ok` then `/exit` then `/after`: `/ok` is flushed, `/after` never runs.
    let r = run(
        "const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/exit') process.exit(7);
           if (path === '/after') print('AFTER_RAN');
           return new Response(path);
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            let req = "GET /ok HTTP/1.1\r\nHost: h\r\n\r\n\
                       GET /exit HTTP/1.1\r\nHost: h\r\n\r\n\
                       GET /after HTTP/1.1\r\nHost: h\r\n\r\n";
            let got = ask(p, req).expect("read");
            assert!(got.contains("\r\n\r\n/ok"), "{got}");
            assert!(!got.contains("/after"), "{got}");
        },
    );
    assert_eq!(r.status, 7, "{}", r.out);
    assert!(!r.out.contains("AFTER_RAN"), "{}", r.out);

    // 2. Pipelined `/tick-boom` then `/after`: `/tick-boom` response flushes, `/after` never runs.
    let r = run(
        "const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/tick-boom') {
             process.nextTick(() => { throw new Error('tick-fail'); });
             return new Response('before-boom');
           }
           print('AFTER_RAN');
           return new Response(path);
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            let req = "GET /tick-boom HTTP/1.1\r\nHost: h\r\n\r\n\
                       GET /after HTTP/1.1\r\nHost: h\r\n\r\n";
            let got = ask(p, req).expect("read");
            assert!(got.contains("\r\n\r\nbefore-boom"), "{got}");
            assert!(!got.contains("/after"), "{got}");
        },
    );
    assert_eq!(r.status, 1, "{}", r.out);
    assert!(r.out.contains("Uncaught Error: tick-fail"), "{}", r.out);
    assert!(!r.out.contains("AFTER_RAN"), "{}", r.out);
}

/// S13b: an unhandled promise rejection in one request stops the batch immediately before any
/// subsequent pipelined request or another ready connection in the same POLL batch can run
/// (or suppress the rejection by attaching a `.catch`), while still flushing the completed
/// response of the failing turn.
#[test]
fn s13_unhandled_rejection_stops_batch_before_next_request() {
    // 1. Pipelined requests on one connection: request 1 leaves an unhandled rejection and
    //    returns 200; request 2 tries to `.catch` it. Request 2 must never run.
    let r = run(
        "let saved;
         const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/reject') {
             saved = Promise.reject(new Error('pipe-unhandled'));
             return new Response('rej-ok');
           }
           saved.catch(() => {});
           print('CATCH_RAN');
           return new Response('caught');
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            let req = "GET /reject HTTP/1.1\r\nHost: h\r\n\r\n\
                       GET /catch HTTP/1.1\r\nHost: h\r\n\r\n";
            let got = ask(p, req).expect("read");
            assert!(got.contains("\r\n\r\nrej-ok"), "{got}");
            assert!(!got.contains("caught"), "{got}");
        },
    );
    assert_eq!(r.status, 1, "{}", r.out);
    assert!(
        r.out.contains("Uncaught Error: pipe-unhandled"),
        "{}",
        r.out
    );
    assert!(!r.out.contains("CATCH_RAN"), "{}", r.out);

    // 2. Two ready connections in the same POLL batch (queued behind a blocking gate request):
    //    whichever runs first creates an unhandled rejection and returns 200; the other must
    //    never run or attach a `.catch`.
    let r = run_with_setup(
        "let saved;
         const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/gate') {
             __testSleepMs(100);
             return new Response('gate');
           }
           if (!saved) {
             saved = Promise.reject(new Error('conn-unhandled'));
             return new Response('first-ok');
           }
           saved.catch(() => {});
           print('SECOND_RAN');
           return new Response('second-ok');
         } });
         print('listening ' + s.port);",
        register_sleep_helpers,
        |buf| {
            let p = port(&buf, 0);
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, p));
            let connect = || {
                let s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
                s.set_read_timeout(Some(SOCKET)).expect("read timeout");
                s.set_write_timeout(Some(SOCKET)).expect("write timeout");
                s.set_nodelay(true).expect("nodelay");
                s
            };
            let mut gate = connect();
            let mut c1 = connect();
            let mut c2 = connect();
            gate.write_all(b"GET /gate HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write gate");
            // Wait briefly so `/gate` is running while c1 and c2 arrive for the next POLL batch.
            std::thread::sleep(Duration::from_millis(20));
            c1.write_all(b"GET /a HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write c1");
            c2.write_all(b"GET /b HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write c2");
            let mut out_gate = String::new();
            let _ = gate.read_to_string(&mut out_gate);
            assert!(out_gate.ends_with("\r\n\r\ngate"), "{out_gate}");
            let mut out1 = String::new();
            let mut out2 = String::new();
            let _ = c1.read_to_string(&mut out1);
            let _ = c2.read_to_string(&mut out2);
            let first_count = usize::from(out1.contains("\r\n\r\nfirst-ok"))
                + usize::from(out2.contains("\r\n\r\nfirst-ok"));
            assert_eq!(first_count, 1, "c1={out1:?} c2={out2:?}");
            assert!(!out1.contains("second-ok") && !out2.contains("second-ok"));
        },
    );
    assert_eq!(r.status, 1, "{}", r.out);
    assert!(
        r.out.contains("Uncaught Error: conn-unhandled"),
        "{}",
        r.out
    );
    assert!(!r.out.contains("SECOND_RAN"), "{}", r.out);
}

/// S14: single-pass `HeaderBlock` validation and dense `hlist` reading reject CRLF injection,
/// CTL/DEL bytes allowed by WHATWG Fetch, mixed-case reserved headers, invalid tokens, and
/// wide/non-string items, while handling UTF-16 <= 0xFF strings, odd lists, and >128 headers. No
/// program can make such a list: `__testForged(src, list)` is a Response with it.
#[test]
fn s14_single_pass_header_validation_and_dense_hlist() {
    let r = run_with_setup(
        "const utf16 = (s) => ('\\u0100' + s).slice(1);
         const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/stop') { s.stop(); return new Response('stop'); }
           if (path === '/ctl') return new Response('ok', { headers: { 'x-ctl': 'a\\x01b' } });
           if (path === '/del') return new Response('ok', { headers: { 'x-del': 'a\\x7fb' } });
           if (path === '/crlf') return __testForged('ok', ['x-a', '1\\r\\nEvil: 1']);
           if (path === '/bad-name') return __testForged('ok', ['Bad Name', '1']);
           if (path === '/reserved-cl') return __testForged('ok', ['Content-Length', '999']);
           if (path === '/reserved-date') return __testForged('ok', ['DATE', 'fake']);
           if (path === '/reserved-te') return __testForged('ok', ['Transfer-Encoding', 'chunked']);
           if (path === '/reserved-conn') return __testForged('ok', ['Connection', 'close']);
           if (path === '/wide') return __testForged('ok', ['x-w', '\\u0100']);
           if (path === '/non-str') return __testForged('ok', ['x-n', 123]);
           if (path === '/odd') return __testForged('odd', ['x-a', '1', 'orphan']);
           if (path === '/utf16') return __testForged('u16', [utf16('x-u'), utf16('caf\\u00e9')]);
           if (path === '/huge') {
             const headers = Array.from({ length: 140 }, (_, i) => [`x-h${i}`, `v${i}`]);
             return new Response('huge', { headers });
           }
           return new Response('ok');
         } });
         print('listening ' + s.port);",
        |rt| {
            rt.isolate()
                .register_host_function("__testForged", 2, test_forged);
        },
        |buf| {
            let p = port(&buf, 0);
            for path in [
                "/ctl",
                "/del",
                "/crlf",
                "/bad-name",
                "/reserved-cl",
                "/reserved-date",
                "/reserved-te",
                "/reserved-conn",
                "/wide",
                "/non-str",
            ] {
                let got = get(p, path);
                assert!(
                    got.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
                    "{path}: {got}"
                );
                assert!(!got.contains("Evil:"), "{path}: {got}");
            }
            let odd = get(p, "/odd");
            assert!(odd.starts_with("HTTP/1.1 200 OK\r\n"), "{odd}");
            assert!(odd.contains("x-a: 1\r\n"), "{odd}");
            assert!(odd.ends_with("\r\n\r\nodd"), "{odd}");

            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, p));
            let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
            s.set_read_timeout(Some(SOCKET)).expect("read timeout");
            s.set_write_timeout(Some(SOCKET)).expect("write timeout");
            s.write_all(b"GET /utf16 HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write");
            let mut raw = Vec::new();
            s.read_to_end(&mut raw).expect("read");
            assert!(
                raw.windows(12)
                    .any(|w| w == b"x-u: caf\xe9\r\n\r" || w.starts_with(b"x-u: caf\xe9\r\n"))
            );
            assert!(raw.ends_with(b"\r\n\r\nu16"));

            let huge = get(p, "/huge");
            assert!(huge.starts_with("HTTP/1.1 200 OK\r\n"), "{huge}");
            assert!(huge.contains("x-h0: v0\r\n"), "{huge}");
            assert!(huge.contains("x-h139: v139\r\n"), "{huge}");
            assert!(huge.ends_with("\r\n\r\nhuge"), "{huge}");

            assert!(get(p, "/stop").ends_with("\r\n\r\nstop"));
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
    assert!(!r.out.contains("Uncaught"), "{}", r.out);
}

/// S15: a synchronous handler that blocks longer than `idleTimeoutMs` stamps its connection's
/// idle timer after answering so the keep-alive connection stays alive for its full idle timeout.
#[test]
fn s15_blocking_sync_handler_preserves_idle_timeout() {
    let r = run_with_setup(
        "const s = Ep9.serve({ port: 0, idleTimeoutMs: 500, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/block') {
             __testSleepMs(600);
             return new Response('blocked');
           }
           if (path === '/after') {
             s.stop();
             return new Response('after');
           }
           return new Response('ok');
         } });
         print('listening ' + s.port);",
        register_sleep_helpers,
        |buf| {
            let p = port(&buf, 0);
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, p));
            let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
            s.set_read_timeout(Some(SOCKET)).expect("read timeout");
            s.set_write_timeout(Some(SOCKET)).expect("write timeout");
            s.set_nodelay(true).expect("nodelay");
            s.write_all(b"GET /block HTTP/1.1\r\nHost: h\r\n\r\n")
                .expect("write 1");
            let mut buf1 = [0u8; 512];
            let mut n = 0;
            loop {
                let k = s.read(&mut buf1[n..]).expect("read 1");
                assert!(k > 0, "closed after /block");
                n += k;
                if buf1[..n].ends_with(b"\r\n\r\nblocked") {
                    break;
                }
            }
            // Wait 150 ms so the 125 ms sweep timer fires once while leaving ~350 ms margin below
            // idleTimeoutMs (500 ms).
            std::thread::sleep(Duration::from_millis(150));
            s.write_all(b"GET /after HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write 2");
            let mut rest = String::new();
            s.read_to_string(&mut rest).expect("read 2");
            assert!(rest.ends_with("\r\n\r\nafter"), "closed early: {rest:?}");
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
}

/// S16: two responses generated inside the same POLL batch across a wall-clock second boundary
/// emit distinct, up-to-date `Date` headers (never reusing a stale pre-handler POLL timestamp).
#[test]
fn s16_date_header_rolls_over_within_single_batch() {
    let r = run_with_setup(
        "let firstDone = false;
         const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/gate') {
             __testSleepMs(100);
             return new Response('gate');
           }
           if (path === '/stop') {
             s.stop();
             return new Response('stop');
           }
           if (!firstDone) {
             firstDone = true;
             return new Response('first');
           }
           __testSleepNextSec();
           return new Response('second');
         } });
         print('listening ' + s.port);",
        register_sleep_helpers,
        |buf| {
            let p = port(&buf, 0);
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, p));
            let connect = || {
                let s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
                s.set_read_timeout(Some(SOCKET)).expect("read timeout");
                s.set_write_timeout(Some(SOCKET)).expect("write timeout");
                s.set_nodelay(true).expect("nodelay");
                s
            };
            let mut gate = connect();
            let mut c1 = connect();
            let mut c2 = connect();
            gate.write_all(b"GET /gate HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write gate");
            std::thread::sleep(Duration::from_millis(20));
            c1.write_all(b"GET /one HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write c1");
            c2.write_all(b"GET /two HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write c2");
            let mut out_gate = String::new();
            gate.read_to_string(&mut out_gate).expect("read gate");
            assert!(out_gate.ends_with("\r\n\r\ngate"), "{out_gate}");
            let mut out1 = String::new();
            let mut out2 = String::new();
            c1.read_to_string(&mut out1).expect("read c1");
            c2.read_to_string(&mut out2).expect("read c2");
            let date_of = |resp: &str| {
                resp.lines()
                    .find_map(|l| l.strip_prefix("Date: "))
                    .map(|s| s.trim_end_matches('\r').to_string())
                    .unwrap_or_else(|| panic!("missing Date header: {resp:?}"))
            };
            let d1 = date_of(&out1);
            let d2 = date_of(&out2);
            assert_ne!(
                d1, d2,
                "expected distinct Date headers across second rollover: c1={out1:?} c2={out2:?}"
            );
            assert!(get(p, "/stop").ends_with("\r\n\r\nstop"));
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
}

/// S13c: termination requested during `serve::flush` of one connection in a POLL batch stops
/// immediately before the next ready connection in the batch can enter JavaScript, and
/// termination requested after `serve::after_turn` before a pipelined request flushes the first
/// reply and never starts the second request.
#[test]
fn s13_termination_stops_batch_and_pipelined_next_request() {
    // 1. Two ready connections in one POLL batch behind `/gate`; terminate during flush #2
    //    (the first batched connection). The second ready connection must never enter JS.
    let r = run_with_setup(
        "let seen = 0;
         const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/gate') {
             __testSleepMs(100);
             return new Response('gate');
           }
           seen += 1;
           if (seen === 1) return new Response('first');
           print('SECOND_RAN');
           return new Response('second');
         } });
         print('listening ' + s.port);",
        |rt| {
            register_sleep_helpers(rt);
            let term = rt.isolate().terminate_handle();
            let shared = rt.shared();
            *shared.serve.on_flush.borrow_mut() = Some(Box::new(move |count| {
                if count == 2 {
                    term.terminate();
                }
            }));
        },
        |buf| {
            let p = port(&buf, 0);
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, p));
            let connect = || {
                let s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
                s.set_read_timeout(Some(SOCKET)).expect("read timeout");
                s.set_write_timeout(Some(SOCKET)).expect("write timeout");
                s.set_nodelay(true).expect("nodelay");
                s
            };
            let mut gate = connect();
            let mut c1 = connect();
            let mut c2 = connect();
            gate.write_all(b"GET /gate HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write gate");
            std::thread::sleep(Duration::from_millis(20));
            c1.write_all(b"GET /a HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write c1");
            c2.write_all(b"GET /b HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write c2");
            let mut out_gate = String::new();
            let _ = gate.read_to_string(&mut out_gate);
            assert!(out_gate.ends_with("\r\n\r\ngate"), "{out_gate}");
            let mut out1 = String::new();
            let mut out2 = String::new();
            let _ = c1.read_to_string(&mut out1);
            let _ = c2.read_to_string(&mut out2);
            let first_count = usize::from(out1.ends_with("\r\n\r\nfirst"))
                + usize::from(out2.ends_with("\r\n\r\nfirst"));
            assert_eq!(first_count, 1, "c1={out1:?} c2={out2:?}");
            assert!(!out1.contains("second") && !out2.contains("second"));
        },
    );
    assert_eq!(r.status, 1, "{}", r.out);
    assert!(!r.out.contains("SECOND_RAN"), "{}", r.out);

    // 2. Two pipelined requests on one connection; terminate right after `after_turn` of request
    //    1. Request 1's buffered reply must flush and request 2 must never enter JS.
    let r = run_with_setup(
        "const s = Ep9.serve({ port: 0, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/one') return new Response('pipe-one');
           print('PIPE_TWO_RAN');
           return new Response('pipe-two');
         } });
         print('listening ' + s.port);",
        |rt| {
            let term = rt.isolate().terminate_handle();
            let shared = rt.shared();
            *shared.serve.on_after_turn.borrow_mut() = Some(Box::new(move || {
                term.terminate();
            }));
        },
        |buf| {
            let p = port(&buf, 0);
            let req = "GET /one HTTP/1.1\r\nHost: h\r\n\r\n\
                       GET /two HTTP/1.1\r\nHost: h\r\n\r\n";
            let got = ask(p, req).expect("read");
            assert!(got.contains("\r\n\r\npipe-one"), "{got}");
            assert!(!got.contains("pipe-two"), "{got}");
        },
    );
    assert_eq!(r.status, 1, "{}", r.out);
    assert!(!r.out.contains("PIPE_TWO_RAN"), "{}", r.out);
}

/// S15b: an out-of-batch async reply stamps its post-response idle timer AFTER serialization
/// completes, so a delay during response writing does not shorten the keep-alive window.
#[test]
fn s15_async_reply_idle_timer_starts_after_serialization() {
    let r = run_with_setup(
        "const s = Ep9.serve({ port: 0, idleTimeoutMs: 500, fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/async') {
             return new Promise((resolve) => {
               setTimeout(() => resolve(new Response('async-ok')), 10);
             });
           }
           if (path === '/after') {
             s.stop();
             return new Response('after');
           }
           return new Response('ok');
         } });
         print('listening ' + s.port);",
        |rt| {
            let shared = rt.shared();
            *shared.serve.on_async_write.borrow_mut() = Some(Box::new(|| {
                std::thread::sleep(Duration::from_millis(600));
            }));
        },
        |buf| {
            let p = port(&buf, 0);
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, p));
            let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("connect");
            s.set_read_timeout(Some(SOCKET)).expect("read timeout");
            s.set_write_timeout(Some(SOCKET)).expect("write timeout");
            s.set_nodelay(true).expect("nodelay");
            s.write_all(b"GET /async HTTP/1.1\r\nHost: h\r\n\r\n")
                .expect("write 1");
            let mut buf1 = [0u8; 512];
            let mut n = 0;
            loop {
                let k = s.read(&mut buf1[n..]).expect("read 1");
                assert!(k > 0, "closed after /async");
                n += k;
                if buf1[..n].ends_with(b"\r\n\r\nasync-ok") {
                    break;
                }
            }
            // Wait 150 ms so the 125 ms sweep timer fires once while leaving ~350 ms margin below
            // idleTimeoutMs (500 ms).
            std::thread::sleep(Duration::from_millis(150));
            s.write_all(b"GET /after HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("write 2");
            let mut rest = String::new();
            s.read_to_string(&mut rest).expect("read 2");
            assert!(rest.ends_with("\r\n\r\nafter"), "closed early: {rest:?}");
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
}

/// S17: a Response that was sent holds no body any more, with a body handle and without one, also
/// after a promise. It is used, as a body that was read, and an answer of any size follows it.
#[test]
fn s17_a_sent_response_lets_go_of_its_body() {
    const EACH: usize = 8;
    const BODY: usize = 16 * 20_000;
    let r = run(
        "globalThis.kept = [];
         const body = () => '0123456789abcdef'.repeat(20000);
         const make = {
           '/plain': () => new Response(body()),
           '/handle': () => { const r = new Response(body()); r.body; return r; },
           '/copy': () => { const r = new Response(body()); return new Response(r.body, r); },
           '/later': async () => { await null; return new Response(body()); },
         };
         const code = async (f) => { try { return typeof (await f()); } catch (e) { return e.name; } };
         const s = Ep9.serve({ port: 0, async fetch(req) {
           const path = new URL(req.url).pathname;
           if (path === '/small') return new Response('small');
           if (path !== '/end') { const r = await make[path](); kept.push(r); return r; }
           const seen = new Set();
           for (const r of kept) {
             seen.add([r.bodyUsed, r.body.locked, await code(() => r.text()), await code(() => r.clone()),
               await code(() => new Response(r.body))].join());
           }
           s.stop();
           print(kept.length, [...seen].join(' '));
           return new Response('end');
         } });
         print('listening ' + s.port);",
        |buf| {
            let p = port(&buf, 0);
            for _ in 0..EACH {
                for path in ["/plain", "/handle", "/copy", "/later"] {
                    let got = get(p, path);
                    let sent = got.split_once("\r\n\r\n").map_or(0, |(_, body)| body.len());
                    assert_eq!(sent, BODY, "{path}");
                    assert!(get(p, "/small").ends_with("\r\n\r\nsmall"), "{path}");
                }
            }
            assert!(get(p, "/end").ends_with("\r\n\r\nend"));
        },
    );
    assert_eq!(r.status, 0, "{}", r.out);
    let want = format!("{} true,true,TypeError,TypeError,TypeError\n", 4 * EACH);
    assert!(r.out.ends_with(&want), "{}", r.out);
    // An old word on the native stack can hold a few (the conservative scan).
    assert!(r.large_cells <= EACH, "{} large cells", r.large_cells);
}

/// S18, TURN-GC: the GCs of a server run between two requests, where no request is alive. 400 requests on
/// one connection, each with about 100 KB of garbage; also 4 of them in one write, which one task can run.
/// (A GC that is due waits for 512 KB more, so each such task ends before it must run.) The handler makes
/// no promise: between two jobs a GC can run without this hook (`Heap::quiet_point`).
/// One GC may run in a request: at a poll of the loop that comes by chance right behind the allocation that
/// spends the budget (3 of 240 runs with other counts of steps before the first request).
#[test]
fn s18_the_gcs_of_a_server_run_between_its_requests() {
    const N: usize = 400;
    for at_once in [1, 4] {
        let code = format!(
            "let n = 0;
             const s = Ep9.serve({{ port: 0, fetch() {{
               for (let i = 0; i < 60; i++) 'x'.repeat(1600 + i);
               if (++n === {N}) s.stop();
               return new Response('[answer]');
             }} }});
             print('listening ' + s.port);"
        );
        let r = run(&code, move |buf| {
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port(&buf, 0)));
            let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("a connection");
            s.set_read_timeout(Some(SOCKET)).expect("a limit");
            let ask = "GET / HTTP/1.1\r\nHost: h\r\n\r\n".repeat(at_once);
            let mut part = [0; 4096];
            for _ in 0..N / at_once {
                s.write_all(ask.as_bytes()).expect("requests");
                let mut got = String::new();
                while got.matches("[answer]").count() < at_once {
                    let n = s.read(&mut part).expect("answers");
                    assert!(n > 0, "the connection ended: {got}");
                    got.push_str(&String::from_utf8_lossy(&part[..n]));
                }
            }
        });
        assert_eq!(r.status, 0, "{}", r.out);
        let (all, between) = r.gcs;
        assert!(all >= 3, "{at_once} at once: {all} GCs");
        assert!(
            between + 1 >= all,
            "{at_once} at once: {all} GCs, only {between} of them between two requests"
        );
    }
}

/// S19: no idle trim while a request waits for its answer. The handler makes much garbage and answers after
/// 1.4 s: nothing else is there to do, so the loop would trim after 1 s, if the heap says that it is worth it
/// (it depends on the last GC: 4 sizes, 4 servers at once). With the answer after 0.5 s nobody asks for a trim.
#[test]
fn s19_no_idle_trim_while_a_request_waits() {
    let held = |ms: u32, n: u32| {
        let code = format!(
            "const s = Ep9.serve({{ port: 0, fetch() {{
               let k = [];
               for (let r = 0; r < 9; r++) {{ k = []; for (let i = 0; i < {n}; i++) k.push('x'.repeat(1600 + (i & 7))); }}
               k = null;
               return new Promise((ok) => setTimeout(() => {{ s.stop(); ok(new Response('[answer]')); }}, {ms}));
             }} }});
             print('listening ' + s.port);"
        );
        let r = run(&code, move |buf| {
            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port(&buf, 0)));
            let mut s = TcpStream::connect_timeout(&addr, SOCKET).expect("a connection");
            s.set_read_timeout(Some(SOCKET)).expect("a limit");
            s.write_all(b"GET / HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
                .expect("a request");
            let mut got = String::new();
            s.read_to_string(&mut got).expect("the answer");
            assert!(got.ends_with("[answer]"), "{got}");
        });
        assert_eq!(r.status, 0, "{}", r.out);
        r.held_trims
    };
    let all = |ms: u32| {
        std::thread::scope(|t| {
            let runs = [2_000, 3_000, 4_000, 5_000].map(|n| t.spawn(move || held(ms, n)));
            runs.map(|r| r.join().expect("a run"))
        })
    };
    let (long, short) = (all(1400), all(500));
    assert!(long.contains(&1), "{long:?}");
    assert_eq!(short, [0; 4]);
}
