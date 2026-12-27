//! Tests H1 to H3 of the HTTP handler (R40 W4-4): the handler flow on loopback sockets (the
//! harness and the time guard of `net/tests.rs`), and the request slots and the timers of
//! [`Http`] with given bytes and times (no socket, no sleep). H4: a refused connection. H5: the
//! bytes that did not leave yet. H6: a sweep behind JS work.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use super::super::ListenOptions;
use super::super::tests::{Host, connect, guard, lo, new_loop, report};
use super::*;
use crate::loop_::{Loop, RunMode, Stop};

const HEADER: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_secs(5);

fn options(limits: Limits) -> ServerOptions {
    ServerOptions {
        host: "127.0.0.1".to_string(),
        limits,
        header_timeout: HEADER,
        idle_timeout: IDLE,
    }
}

/// The request (`id`, `seq`) as text: method, target, host, body.
fn text_of(http: &Http, id: u32, seq: u32) -> String {
    let v = http.view(id, seq).expect("a request that runs");
    format!(
        "{} {} {} [{}]",
        String::from_utf8_lossy(v.method_text),
        String::from_utf8_lossy(v.target),
        String::from_utf8_lossy(v.host),
        String::from_utf8_lossy(v.body)
    )
}

/// What [`flow`] saw: the bytes that the client got, the requests, and the tasks that the
/// handler pushed.
struct Seen {
    got: Vec<u8>,
    requests: Vec<String>,
    tasks: usize,
}

/// Serves with [`HttpHandler`] while `client` runs on its own thread. The turn answers each
/// request with `<n>;` (n from 1) and goes on as `serve.rs` does. The server stops when the
/// client reports.
fn flow(
    what: &'static str,
    limits: Limits,
    client: impl FnOnce(SocketAddr) -> io::Result<Vec<u8>> + Send + 'static,
) -> Seen {
    let lp = new_loop();
    let g = guard(&lp, what);
    let mut h = Host::new(&lp, &g);
    let http: Rc<RefCell<Http>> = Rc::default();
    let sid = http.borrow_mut().add_server(options(limits));
    let listener = lp
        .listen(
            ListenOptions::new(lo()),
            Box::new(HttpHandler::new(Rc::clone(&http), sid)),
        )
        .expect("listen");
    http.borrow_mut().listening(sid, listener);
    let addr = lp.local_addr(listener).expect("an address");

    let requests: Rc<RefCell<Vec<String>>> = Rc::default();
    let tasks = Rc::new(RefCell::new(0usize));
    let (seen, count, shared) = (Rc::clone(&requests), Rc::clone(&tasks), Rc::clone(&http));
    h.on_io = Some(Box::new(move |lp: &Loop, id: u32, token: u32| {
        *count.borrow_mut() += 1;
        let mut seq = token;
        let mut out = Vec::new();
        loop {
            let mut http = shared.borrow_mut();
            assert!(http.begin(id, seq), "a new request");
            assert!(!http.begin(id, seq), "a request runs once");
            seen.borrow_mut().push(text_of(&http, id, seq));
            let keep = http.asked(id, seq).expect("waits").keep_alive;
            out.extend_from_slice(format!("{};", seen.borrow().len()).as_bytes());
            http.answered(id, !keep);
            let next = http.after_answer(id, Instant::now, &mut out);
            drop(http);
            match next.expect("it has its answer") {
                Next::Ready(s) => {
                    seq = s;
                    continue;
                }
                Next::Resume => {
                    lp.net_write(id, &out);
                    lp.net_resume(id);
                }
                Next::Refused => {
                    lp.net_write(id, &out);
                    lp.net_finish(id);
                }
            }
            return;
        }
    }));

    let done = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let flag = Arc::clone(&done);
    std::thread::spawn(move || {
        let r = client(addr);
        flag.store(true, Ordering::SeqCst);
        let _ = tx.send(r);
    });
    let tick = lp.next_id();
    lp.add_timer(tick, 2, true);
    let shared = Rc::clone(&http);
    h.actions.insert(
        tick,
        Box::new(move |lp: &Loop| {
            if done.load(Ordering::SeqCst) {
                lp.clear_timer(tick);
                shared.borrow_mut().stop_server(sid, &mut |id| {
                    lp.net_close(id);
                });
            }
        }),
    );
    assert_eq!(h.run(RunMode::Default), Stop::Done, "time guard 30 s");
    assert!(http.borrow().least_timeout().is_none(), "the server left");
    Seen {
        got: report(&rx),
        requests: requests.borrow().clone(),
        tasks: *tasks.borrow(),
    }
}

/// Writes each part, reading `want` bytes after it, then reads to EOF with the read side only.
fn parts(
    list: &'static [(&'static [u8], usize)],
) -> impl FnOnce(SocketAddr) -> io::Result<Vec<u8>> {
    move |addr| {
        let mut s = connect(addr)?;
        let mut got = Vec::new();
        for (bytes, want) in list {
            s.write_all(bytes)?;
            let mut buf = vec![0; *want];
            s.read_exact(&mut buf)?;
            got.extend_from_slice(&buf);
        }
        Ok(got)
    }
}

/// H1: one read; a head in 2 reads; a body by Content-Length in parts; a chunked body; the
/// connection stays open.
#[test]
fn the_handler_gives_whole_requests() {
    let s = flow(
        "the_handler_gives_whole_requests",
        Limits::default(),
        parts(&[
            (b"GET /a HTTP/1.1\r\nHost: h\r\n\r\n", 2),
            (b"GET /b HT", 0),
            (b"TP/1.1\r\nHost: h\r\n\r\n", 2),
            (
                b"POST /c HTTP/1.1\r\nHost: h\r\nContent-Length: 6\r\n\r\nab",
                0,
            ),
            (b"cd", 0),
            (b"ef", 2),
            (
                b"PUT /d HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
                0,
            ),
            (b"2\r\nde\r\n0\r\n\r\n", 2),
        ]),
    );
    assert_eq!(s.got, b"1;2;3;4;");
    assert_eq!(
        s.requests,
        [
            "GET /a h []",
            "GET /b h []",
            "POST /c h [abcdef]",
            "PUT /d h [abcde]"
        ]
    );
    assert_eq!(s.tasks, 4);
}

/// H1: `Expect: 100-continue` gets its interim answer before the body comes.
#[test]
fn a_request_that_expects_100_continue() {
    let mut want = Vec::new();
    ep9_http::write_continue(&mut want);
    assert_eq!(CONTINUE, want, "the bytes of ep9_http");
    assert_eq!(CONTINUE.len(), 25);
    let s = flow(
        "a_request_that_expects_100_continue",
        Limits::default(),
        parts(&[
            (
                b"POST / HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\n",
                25,
            ),
            (b"ok", 2),
        ]),
    );
    want.extend_from_slice(b"1;");
    assert_eq!(s.got, want);
    assert_eq!(s.requests, ["POST / h [ok]"]);
}

/// H1: each refusal writes the bytes of `ep9_http`, then closes; no request runs.
#[test]
fn refusals_write_their_bytes_and_close() {
    fn send(data: &'static [u8]) -> impl FnOnce(SocketAddr) -> io::Result<Vec<u8>> {
        move |addr| {
            let mut s = connect(addr)?;
            s.write_all(data)?;
            let mut got = Vec::new();
            s.read_to_end(&mut got)?;
            Ok(got)
        }
    }
    let small = Limits {
        max_head: 64,
        max_body: 4,
        ..Limits::default()
    };
    let cases: [(&'static [u8], ep9_http::Reject); 4] = [
        (b"GET / HTTP/1.1\r\n\r\n", ep9_http::Reject::BadRequest),
        (
            b"POST / HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\n\r\n",
            ep9_http::Reject::PayloadTooLarge,
        ),
        (
            b"GET /0123456789012345678901234567890123456789012345678901234567890123456789",
            ep9_http::Reject::HeaderTooLarge,
        ),
        (
            b"GET / HTTP/2.0\r\nHost: h\r\n\r\n",
            ep9_http::Reject::VersionNotSupported,
        ),
    ];
    for (data, reject) in cases {
        let s = flow("refusals_write_their_bytes_and_close", small, send(data));
        assert_eq!(s.got, reject_bytes(reject), "{reject:?}");
        assert!(s.requests.is_empty(), "{:?}", s.requests);
    }
}

/// H1: 3 requests in 1 write are 1 task; each answer gives the next one with no new byte. The
/// last one has `Connection: close`.
#[test]
fn pipelined_requests_need_one_task() {
    let s = flow(
        "pipelined_requests_need_one_task",
        Limits::default(),
        |addr| {
            let mut s = connect(addr)?;
            s.write_all(
                b"GET /1 HTTP/1.1\r\nHost: h\r\n\r\nGET /2 HTTP/1.1\r\nHost: h\r\n\r\n\
                  GET /3 HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
            )?;
            let mut got = Vec::new();
            s.read_to_end(&mut got)?;
            Ok(got)
        },
    );
    assert_eq!(s.got, b"1;2;3;");
    assert_eq!(s.requests, ["GET /1 h []", "GET /2 h []", "GET /3 h []"]);
    // The 3 requests are in 1 segment on loopback; a split write gives more tasks, never more
    // than one for each request.
    assert!((1..=3).contains(&s.tasks), "{}", s.tasks);
}

// ---- no socket --------------------------------------------------------------------------------

const GET: &[u8] = b"GET /x HTTP/1.1\r\nHost: h\r\n\r\n";

struct Bare {
    http: Http,
    sid: u32,
    t0: Instant,
    wrote: Vec<u8>,
}

impl Bare {
    fn new() -> Bare {
        let mut http = Http::default();
        let sid = http.add_server(options(Limits::default()));
        Bare {
            http,
            sid,
            t0: Instant::now(),
            wrote: Vec::new(),
        }
    }

    fn at(&self, ms: u64) -> Instant {
        self.t0 + Duration::from_millis(ms)
    }

    fn accept(&mut self, id: u32, ms: u64) -> bool {
        let t = self.at(ms);
        self.http.accept(id, self.sid, t)
    }

    fn feed(&mut self, id: u32, bytes: &[u8], ms: u64) -> Fed {
        let t = self.at(ms);
        let wrote = &mut self.wrote;
        self.http
            .feed(id, bytes, || t, &mut |b| wrote.extend_from_slice(b))
    }

    /// Runs and answers the request (`id`, `seq`).
    fn answer(&mut self, id: u32, seq: u32, ms: u64) -> Next {
        assert!(self.http.begin(id, seq));
        self.http.answered(id, false);
        let t = self.at(ms);
        self.http
            .after_answer(id, || t, &mut self.wrote)
            .expect("an answer")
    }

    /// The connections that the sweep at `ms` ends, each with its bytes. The sockets were looked at
    /// just before it.
    fn sweep(&mut self, ms: u64) -> Vec<(u32, &'static [u8])> {
        self.sweep_late(ms, 0)
    }

    /// [`Bare::sweep`] with the last look at the sockets `age` ms before it.
    fn sweep_late(&mut self, ms: u64, age: u64) -> Vec<(u32, &'static [u8])> {
        let t = self.at(ms);
        let mut out = Vec::new();
        self.http
            .sweep(t, Duration::from_millis(age), &mut |id, b| {
                out.push((id, b))
            });
        out
    }
}

/// H1 without a socket: 3 requests in 1 `feed` give 1 Ready; `after_answer` gives the next 2.
#[test]
fn after_answer_gives_the_next_pipelined_request() {
    let mut b = Bare::new();
    assert!(b.accept(1, 0));
    let three = [GET, GET, GET].concat();
    assert_eq!(b.feed(1, &three, 0), Fed::Ready(0));
    assert_eq!(b.answer(1, 0, 0), Next::Ready(1));
    assert_eq!(b.answer(1, 1, 0), Next::Ready(2));
    assert_eq!(b.answer(1, 2, 0), Next::Resume);
    assert_eq!(b.feed(1, GET, 0), Fed::Ready(3));
    assert!(b.wrote.is_empty());
}

/// H1: `waits` is true from the first byte of a request to its answer, or to the end of its connection.
#[test]
fn a_request_waits_from_its_first_byte_to_its_answer() {
    let mut b = Bare::new();
    assert!(!b.http.waits(), "no connection");
    assert!(b.accept(1, 0) && b.accept(2, 0));
    assert!(!b.http.waits(), "no byte yet");
    assert_eq!(b.feed(2, &GET[..9], 0), Fed::More);
    assert!(b.http.waits(), "a part of the head");
    assert_eq!(b.feed(2, &GET[9..], 0), Fed::Ready(0));
    assert!(b.http.waits(), "its task is on the way");
    assert!(b.http.begin(2, 0));
    assert!(b.http.waits(), "it runs");
    b.http.answered(2, false);
    let t = b.at(0);
    assert_eq!(
        b.http.after_answer(2, || t, &mut Vec::new()),
        Some(Next::Resume)
    );
    assert!(!b.http.waits(), "answered");
    // The peer closes while the request runs.
    assert_eq!(b.feed(1, GET, 0), Fed::Ready(0));
    assert!(b.http.begin(1, 0) && b.http.waits());
    b.http.closed(1);
    assert!(!b.http.waits(), "closed");
}

/// H2: a request name is stale after its answer, after the close, and for the next connection
/// with the same id; the functions give nothing for it.
#[test]
fn a_stale_request_name_gives_nothing() {
    let mut b = Bare::new();
    assert!(b.accept(1, 0));
    assert!(!b.http.begin(1, 0), "no complete request");
    assert_eq!(b.feed(1, GET, 0), Fed::Ready(0));
    assert_eq!(b.http.header(1, 0, 0), Err(Gone), "it does not run yet");
    assert!(b.http.begin(1, 0));
    assert_eq!(
        b.http.header(1, 0, 0),
        Ok(Some((b"Host".as_slice(), b"h".as_slice())))
    );
    assert_eq!(b.http.header(1, 0, 1), Ok(None));
    assert!(b.http.asked(1, 0).is_some());
    // The peer closes while the request runs.
    b.http.closed(1);
    assert!(b.http.asked(1, 0).is_none());
    assert!(b.http.view(1, 0).is_none());
    assert_eq!(b.http.header(1, 0, 0), Err(Gone));
    b.http.answered(1, false);
    let t = b.at(0);
    assert_eq!(b.http.after_answer(1, || t, &mut Vec::new()), None);
    // The id comes again: the old name does not fit the new request.
    assert!(b.accept(1, 0));
    assert_eq!(b.feed(1, GET, 0), Fed::Ready(1));
    assert!(!b.http.begin(1, 0));
    assert!(b.http.begin(1, 1));
    assert!(b.http.asked(1, 0).is_none());
    // Ids with no slot, and ids that do not fit a token.
    assert!(!b.http.begin(9, 0));
    assert!(!b.http.begin(0, 0));
    assert!(!b.accept(0, 0));
    assert!(!b.accept(FIELD, 0));
    b.http.closed(9);
}

/// H2: `stop_server` closes the idle connections; a request in flight, and one that is half read, is
/// the last one of its connection; a stopping server takes no new connection and leaves with its
/// last connection; then its id is free, and `take_gone` gives it once, unless a new server has it.
#[test]
fn a_stopping_server_drains() {
    let mut b = Bare::new();
    for id in 1..=3 {
        assert!(b.accept(id, 0));
    }
    assert_eq!(b.feed(2, &[GET, GET].concat(), 0), Fed::Ready(0));
    assert!(b.http.begin(2, 0));
    assert_eq!(b.feed(3, b"GET / HT", 0), Fed::More);
    assert!(b.http.asked(2, 0).expect("waits").keep_alive);
    b.http.listening(b.sid, 9);
    let mut closed = Vec::new();
    b.http.stop_server(b.sid, &mut |id| closed.push(id));
    assert_eq!(closed, [9, 1], "the listener first");
    b.http
        .stop_server(b.sid, &mut |id| panic!("a second stop closes {id}"));
    assert!(!b.accept(4, 0), "no new connection");
    assert!(!b.http.asked(2, 0).expect("waits").keep_alive);
    b.http.answered(2, true);
    let t = b.at(0);
    assert_eq!(
        b.http.after_answer(2, || t, &mut b.wrote),
        Some(Next::Refused),
        "the second pipelined request does not run"
    );
    // The half of a request comes to its end after the stop.
    assert_eq!(b.feed(3, b"TP/1.1\r\nHost: h\r\n\r\n", 0), Fed::Ready(0));
    assert!(b.http.begin(3, 0));
    assert!(!b.http.asked(3, 0).expect("waits").keep_alive);
    b.http.answered(3, true);
    assert_eq!(
        b.http.after_answer(3, || t, &mut b.wrote),
        Some(Next::Refused)
    );
    assert!(b.http.least_timeout().is_some(), "connections are open");
    for id in 1..=3 {
        b.http.closed(id);
    }
    assert!(b.http.least_timeout().is_none(), "the server left");
    assert!(b.http.has_gone());
    assert_eq!(b.http.take_gone(), [b.sid]);
    assert!(!b.http.has_gone() && b.http.take_gone().is_empty());
    assert_eq!(b.http.add_server(options(Limits::default())), b.sid);
    b.http.stop_server(b.sid, &mut |_| {});
    assert!(b.http.has_gone());
    assert_eq!(b.http.add_server(options(Limits::default())), b.sid);
    assert!(!b.http.has_gone(), "a new server has the id");
    assert!(b.http.take_gone().is_empty(), "a new server has the id");
}

/// H3: the idle timer closes with no bytes; the header timer runs from the first byte of a head
/// to the complete request (the body too) and gives 408; a request in flight is not closed; the
/// idle timer starts again at the answer. A connection ends once.
#[test]
fn the_sweep_ends_slow_and_idle_connections() {
    let mut b = Bare::new();
    for id in 1..=4 {
        assert!(b.accept(id, 0));
    }
    // 1 stays idle; 2 sends a part of a head at 4 s; 3 a head and a part of its body; 4 has a
    // request in flight.
    assert_eq!(b.feed(2, b"GET / ", 4_000), Fed::More);
    let post = b"POST / HTTP/1.1\r\nHost: h\r\nContent-Length: 9\r\n\r\nab";
    assert_eq!(b.feed(3, post, 4_500), Fed::More);
    assert_eq!(b.feed(4, GET, 4_500), Fed::Ready(0));
    assert_eq!(b.sweep(4_999), []);
    assert_eq!(b.sweep(5_000), [(1, b"".as_slice())]);
    assert_eq!(b.sweep(5_000), [], "once");
    // More bytes of the same head do not start the timer again.
    assert_eq!(b.feed(2, b"HTTP/1.1\r\n", 60_000), Fed::More);
    assert_eq!(b.sweep(63_999), []);
    assert_eq!(b.sweep(64_000), [(2, timeout_bytes())]);
    assert_eq!(b.sweep(64_500), [(3, timeout_bytes())]);
    // Both are refused now, and they close 2 s later (H4).
    assert_eq!(b.sweep(65_999), []);
    assert_eq!(b.sweep(66_000), [(2, b"".as_slice())]);
    assert_eq!(b.sweep(66_500), [(3, b"".as_slice())]);
    assert_eq!(b.sweep(1_000_000), [], "the request of 4 is in flight");
    assert_eq!(b.answer(4, 0, 1_000_000), Next::Resume);
    assert_eq!(b.sweep(1_004_999), []);
    assert_eq!(b.sweep(1_005_000), [(4, b"".as_slice())]);
    assert_eq!(b.http.least_timeout(), Some(IDLE));
}

/// The refusal of a pipelined request goes out behind the answer before it.
#[test]
fn a_refusal_behind_an_answer() {
    let mut b = Bare::new();
    assert!(b.accept(1, 0));
    let two = [GET, b"BAD\r\n\r\n".as_slice()].concat();
    assert_eq!(b.feed(1, &two, 0), Fed::Ready(0));
    assert_eq!(b.answer(1, 0, 0), Next::Refused);
    assert_eq!(b.wrote, reject_bytes(ep9_http::Reject::BadRequest));
}

/// H4: a refused connection drops its input until no byte came for 2 s, until the header timeout
/// passed since the refusal, or until 16 MiB; nothing of it is a request.
#[test]
fn a_refused_connection_drops_its_input() {
    let mut b = Bare::new();
    for id in 1..=3 {
        assert!(b.accept(id, 0));
        assert_eq!(b.feed(id, b"BAD\r\n\r\n", 0), Fed::Refused);
    }
    assert_eq!(
        b.wrote,
        reject_bytes(ep9_http::Reject::BadRequest).repeat(3)
    );
    // `stop_server` leaves them their time.
    b.http.stop_server(b.sid, &mut |id| panic!("closes {id}"));
    // 1 sends for ever; 2 is silent after 1 s; 3 sends too much.
    assert_eq!(b.feed(2, GET, 1_000), Fed::More);
    assert_eq!(b.sweep(1_999), []);
    for s in 0..59 {
        assert_eq!(b.feed(1, GET, s * 1_000 + 999), Fed::More);
        let want: &[(u32, &[u8])] = if s == 3 { &[(2, b"")] } else { &[] };
        assert_eq!(b.sweep(s * 1_000), want, "{s} s");
        if s < 3 {
            let part = vec![0; 5 << 20];
            assert_eq!(b.feed(3, &part, s * 1_000), Fed::More);
        } else if s == 3 {
            let part = vec![0; 1 << 20];
            assert_eq!(b.feed(3, &part, 3_000), Fed::Close);
        }
    }
    assert_eq!(b.feed(1, GET, 59_999), Fed::More);
    assert_eq!(b.sweep(59_999), []);
    assert_eq!(b.sweep(60_000), [(1, b"".as_slice())]);
    assert!(!b.http.begin(1, 0), "no request");
}

/// H5: while the bytes of an answer did not leave, no timer runs, and the next pipelined request
/// waits: `sent` gives it, once. The timers start at `sent`.
#[test]
fn bytes_that_did_not_leave_stop_the_timers_and_the_next_request() {
    let mut b = Bare::new();
    for id in 1..=2 {
        assert!(b.accept(id, 0));
    }
    let t = b.at(0);
    assert_eq!(b.http.sent(1, t), None, "nothing was on its way");
    // 1: a second request waits. 2: idle, then refused.
    assert_eq!(b.feed(1, &[GET, GET].concat(), 0), Fed::Ready(0));
    assert_eq!(b.answer(1, 0, 0), Next::Ready(1));
    b.http.sending(1);
    assert_eq!(b.feed(2, GET, 0), Fed::Ready(0));
    assert_eq!(b.answer(2, 0, 0), Next::Resume);
    b.http.sending(2);
    assert_eq!(b.sweep(100_000), []);
    let t = b.at(100_000);
    assert_eq!(b.http.sent(1, t), Some(1));
    assert_eq!(b.http.sent(1, t), None, "once");
    assert_eq!(b.http.sent(2, t), None, "no request waits");
    assert_eq!(b.answer(1, 1, 100_000), Next::Resume);
    assert_eq!(b.sweep(104_999), []);
    assert_eq!(b.sweep(105_000), [(1, b"".as_slice()), (2, b"".as_slice())]);
    // A refusal behind an answer: its time starts when both left.
    assert!(b.accept(3, 0));
    let two = [GET, b"BAD\r\n\r\n".as_slice()].concat();
    assert_eq!(b.feed(3, &two, 0), Fed::Ready(0));
    assert_eq!(b.answer(3, 0, 0), Next::Refused);
    b.http.sending(3);
    assert_eq!(b.sweep(200_000), []);
    let t = b.at(200_000);
    assert_eq!(b.http.sent(3, t), None);
    assert_eq!(b.sweep(201_999), []);
    assert_eq!(b.sweep(202_000), [(3, b"".as_slice())]);
}

/// H6: a timer counts to the last look at the sockets: bytes that came after it are not read yet. The
/// time of a refusal starts at the sweep that makes it.
#[test]
fn the_timers_count_to_the_last_look_at_the_sockets() {
    let mut b = Bare::new();
    for id in 1..=2 {
        assert!(b.accept(id, 0));
    }
    assert_eq!(b.feed(2, b"GET / ", 0), Fed::More);
    // 1 is idle, and 2 waits for the rest of a head; each sweep is behind 3 s of JS work.
    assert_eq!(b.sweep_late(7_999, 3_000), []);
    assert_eq!(b.sweep_late(8_000, 3_000), [(1, b"".as_slice())]);
    assert_eq!(b.sweep_late(62_999, 3_000), []);
    assert_eq!(b.sweep_late(63_000, 3_000), [(2, timeout_bytes())]);
    assert_eq!(b.sweep(64_999), []);
    assert_eq!(b.sweep(65_000), [(2, b"".as_slice())]);
}

/// A request with no Host (HTTP/1.0) gets the host of the server; HTTP/1.0 closes.
#[test]
fn http_1_0_uses_the_host_of_the_server() {
    let mut b = Bare::new();
    assert!(b.accept(1, 0));
    assert_eq!(b.feed(1, b"HEAD /y HTTP/1.0\r\n\r\n", 0), Fed::Ready(0));
    assert!(b.http.begin(1, 0));
    assert_eq!(text_of(&b.http, 1, 0), "HEAD /y 127.0.0.1 []");
    let view = b.http.view(1, 0).expect("it runs");
    assert_eq!((view.server, view.method), (b.sid, Method::Head));
    assert_eq!(
        b.http.asked(1, 0),
        Some(Asked {
            head_only: true,
            keep_alive: false
        })
    );
}

/// Deterministic, zero-sleep verification that `Http::after_answer` stamps `open.since` from its
/// completion-time `now` closure (both for sub-50 ms and longer idle timeouts) and skips calling
/// `now` when the request is unanswered or a pipelined request is immediately ready.
#[test]
fn after_answer_stamps_idle_timer_at_completion_time() {
    let t0 = Instant::now();
    let mut http = Http::default();
    let sid_short = http.add_server(ServerOptions {
        host: "127.0.0.1".into(),
        limits: Limits::default(),
        header_timeout: Duration::from_secs(60),
        idle_timeout: Duration::from_millis(35),
    });
    let sid_med = http.add_server(ServerOptions {
        host: "127.0.0.1".into(),
        limits: Limits::default(),
        header_timeout: Duration::from_secs(60),
        idle_timeout: Duration::from_millis(150),
    });
    let mut out = Vec::new();

    // 1. Sub-50 ms idleTimeout (35 ms) with a 42 ms handler: entry-time deadline (35 ms) has
    //    passed, but completion-time deadline (42 + 35 = 77 ms) keeps the connection open at 50 ms
    //    and closes at 77 ms.
    assert!(http.accept(1, sid_short, t0));
    assert_eq!(
        http.feed(1, GET, || t0, &mut |b| out.extend_from_slice(b)),
        Fed::Ready(0)
    );
    assert!(http.begin(1, 0));
    // Unanswered request: `after_answer` returns None without invoking `now`.
    assert_eq!(
        http.after_answer(
            1,
            || panic!("must not read clock while unanswered"),
            &mut out
        ),
        None
    );
    http.answered(1, false);
    let t_after_short = t0 + Duration::from_millis(42);
    assert_eq!(
        http.after_answer(1, || t_after_short, &mut out),
        Some(Next::Resume)
    );
    let mut ended = Vec::new();
    http.sweep(
        t0 + Duration::from_millis(50),
        Duration::ZERO,
        &mut |id, b| {
            ended.push((id, b));
        },
    );
    assert_eq!(ended, [], "must stay open past entry-time deadline");
    http.sweep(
        t0 + Duration::from_millis(76),
        Duration::ZERO,
        &mut |id, b| {
            ended.push((id, b));
        },
    );
    assert_eq!(
        ended,
        [],
        "must stay open until full 35 ms after completion"
    );
    http.sweep(
        t0 + Duration::from_millis(77),
        Duration::ZERO,
        &mut |id, b| {
            ended.push((id, b));
        },
    );
    assert_eq!(ended, [(1, b"".as_slice())]);

    // 2. 150 ms idleTimeout with a 200 ms handler: stays open at 250 ms, closes at 360 ms.
    assert!(http.accept(2, sid_med, t0));
    assert_eq!(
        http.feed(2, GET, || t0, &mut |b| out.extend_from_slice(b)),
        Fed::Ready(0)
    );
    assert!(http.begin(2, 0));
    http.answered(2, false);
    let t_after_med = t0 + Duration::from_millis(200);
    assert_eq!(
        http.after_answer(2, || t_after_med, &mut out),
        Some(Next::Resume)
    );
    ended.clear();
    http.sweep(
        t0 + Duration::from_millis(250),
        Duration::ZERO,
        &mut |id, b| {
            ended.push((id, b));
        },
    );
    assert_eq!(ended, []);
    http.sweep(
        t0 + Duration::from_millis(360),
        Duration::ZERO,
        &mut |id, b| {
            ended.push((id, b));
        },
    );
    assert_eq!(ended, [(2, b"".as_slice())]);

    // 3. Pipelined request already buffered: `after_answer` returns Next::Ready without invoking `now`.
    assert!(http.accept(3, sid_short, t0));
    let two = [GET, GET].concat();
    assert_eq!(
        http.feed(3, &two, || t0, &mut |b| out.extend_from_slice(b)),
        Fed::Ready(0)
    );
    assert!(http.begin(3, 0));
    http.answered(3, false);
    assert_eq!(
        http.after_answer(
            3,
            || panic!("must not read clock for pipelined Ready"),
            &mut out
        ),
        Some(Next::Ready(1))
    );
}
