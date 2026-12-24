//! `Ep9.serve` end to end (R40 W4-4): the `ep9rt` binary serves a program of
//! `tests/hono/serve/` on a free loopback port, and the test is the client, with bytes it writes
//! itself.
//!
//! ```text
//!  Server::start(program)         spawns ep9rt; the port is in its line "listening <port>"
//!  Client                         one socket: send(bytes), answer() ─► status, headers, body
//!  Server::stop()                 GET /stop, then the exit status and both outputs
//! ```
//!
//! Limits, so no case waits for ever: 10 s for each socket read and write, 30 s for the
//! listening line and for the exit, 120 s for a server process (a watchdog kills the child of
//! the test). Under GC stress the socket and the process limits are 3 times longer; the 30 s are
//! the same.

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SOCKET: Duration = Duration::from_secs(10);
const START: Duration = Duration::from_secs(30);
const LIFE: Duration = Duration::from_secs(120);

fn programs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/hono/serve")
}

fn file(program: &str) -> String {
    programs().join(program).display().to_string()
}

/// How a case runs: plain, or with a collection before every n-th allocation.
#[derive(Clone, Copy, Default)]
struct Mode {
    gc_stress: Option<u32>,
}

impl Mode {
    fn scale(self) -> u32 {
        if self.gc_stress.is_some() { 3 } else { 1 }
    }
}

const PLAIN: Mode = Mode { gc_stress: None };

/// The text that a pipe gave so far.
type Text = Arc<Mutex<Vec<u8>>>;

fn collect(mut from: impl Read + Send + 'static) -> (Text, mpsc::Receiver<()>) {
    let text: Text = Arc::default();
    let out = Arc::clone(&text);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(&buf[..n]);
        }
        let _ = tx.send(());
    });
    (text, rx)
}

fn text_of(t: &Text) -> String {
    let b = t.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8_lossy(&b).into_owned()
}

/// The result of a server process.
struct Ended {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

struct Server {
    child: Arc<Mutex<Child>>,
    out: (Text, mpsc::Receiver<()>),
    err: (Text, mpsc::Receiver<()>),
    /// Dropping it ends the watchdog.
    _life: mpsc::Sender<()>,
    port: u16,
    mode: Mode,
}

impl Server {
    /// Starts `ep9rt <args>`.
    fn spawn(mode: Mode, args: &[&str]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
        if let Some(n) = mode.gc_stress {
            cmd.arg(format!("--gc-stress={n}"));
        }
        let mut child = cmd
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("ep9rt starts");
        let out = collect(child.stdout.take().expect("stdout"));
        let err = collect(child.stderr.take().expect("stderr"));
        let child = Arc::new(Mutex::new(child));
        let (life, end) = mpsc::channel::<()>();
        let kill = Arc::clone(&child);
        std::thread::spawn(move || {
            if end.recv_timeout(LIFE * mode.scale()) == Err(mpsc::RecvTimeoutError::Timeout) {
                eprintln!("time guard: the server process is killed");
                let _ = kill.lock().unwrap_or_else(PoisonError::into_inner).kill();
            }
        });
        Server {
            child,
            out,
            err,
            _life: life,
            port: 0,
            mode,
        }
    }

    /// Waits for the port: the number behind `mark` in one of the outputs.
    fn listening(mut self, mark: &str) -> Server {
        let t0 = Instant::now();
        self.port = loop {
            let both = format!("{}{}", text_of(&self.out.0), text_of(&self.err.0));
            if let Some((_, rest)) = both.split_once(mark)
                && let Some((port, _)) = rest.split_once('\n')
            {
                break port.trim().parse().expect("a port");
            }
            let ended = self.exited();
            assert!(
                ended.is_none() && t0.elapsed() < START,
                "no listening line: exit {ended:?}\n{both}"
            );
            std::thread::sleep(Duration::from_millis(2));
        };
        self
    }

    /// Starts the server program `program` of `tests/hono/serve/`.
    fn start(mode: Mode, program: &str) -> Server {
        // One request under GC stress can take longer than the 5 s of the idle timer.
        let options = match mode.gc_stress {
            Some(_) => "{\"idleTimeoutMs\":120000}",
            None => "{}",
        };
        Server::with_options(mode, program, options)
    }

    /// `options`: a JSON object of options of `Ep9.serve`.
    fn with_options(mode: Mode, program: &str, options: &str) -> Server {
        Server::spawn(mode, &[&file(program), options]).listening("listening ")
    }

    fn routes() -> Server {
        Server::start(PLAIN, "routes.mjs")
    }

    fn exited(&self) -> Option<Option<i32>> {
        self.child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_wait()
            .expect("the child state")
            .map(|s| s.code())
    }

    fn addr(&self) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], self.port))
    }

    fn connect(&self) -> Client {
        let s = TcpStream::connect_timeout(&self.addr(), SOCKET).expect("connect");
        let limit = Some(SOCKET * self.mode.scale());
        s.set_read_timeout(limit).expect("a read timeout");
        s.set_write_timeout(limit).expect("a write timeout");
        s.set_nodelay(true).expect("nodelay");
        Client { s, buf: Vec::new() }
    }

    /// One GET on a new connection that closes.
    fn get(&self, path: &str) -> Answer {
        let mut c = self.connect();
        c.send(format!(
            "GET {path} HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n"
        ));
        let a = c.answer();
        c.at_eof();
        a
    }

    /// Waits for the end of the process.
    fn end(self) -> Ended {
        let t0 = Instant::now();
        let code = loop {
            if let Some(code) = self.exited() {
                break code;
            }
            if t0.elapsed() > START {
                let _ = self
                    .child
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .kill();
                panic!(
                    "the server did not end\nstdout:\n{}\nstderr:\n{}",
                    text_of(&self.out.0),
                    text_of(&self.err.0)
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        // The pipes close with the process.
        let _ = self.out.1.recv_timeout(SOCKET);
        let _ = self.err.1.recv_timeout(SOCKET);
        Ended {
            code,
            stdout: text_of(&self.out.0),
            stderr: text_of(&self.err.0),
        }
    }

    /// GET /stop, then [`Server::end`]; the exit status must be 0.
    fn stop(self) -> Ended {
        let a = self.get("/stop");
        assert_eq!(a.text(), "stopping");
        let end = self.end();
        assert_eq!(
            end.code,
            Some(0),
            "stdout:\n{}\nstderr:\n{}",
            end.stdout,
            end.stderr
        );
        end
    }

    /// [`Server::stop`] with no report on stderr.
    fn stop_clean(self) {
        let end = self.stop();
        assert_eq!(end.stderr, "");
    }
}

impl Drop for Server {
    /// A failed test leaves no process.
    fn drop(&mut self) {
        let mut c = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(c.try_wait(), Ok(None)) {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[derive(Debug)]
struct Answer {
    status: u16,
    /// The names in lower case, in order.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect::<Vec<&str>>()
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.body).expect("a UTF-8 body")
    }
}

/// Latin-1 text.
fn latin1(b: &[u8]) -> String {
    b.iter().map(|&b| char::from(b)).collect()
}

struct Client {
    s: TcpStream,
    buf: Vec<u8>,
}

impl Client {
    fn send(&mut self, bytes: impl AsRef<[u8]>) {
        self.s.write_all(bytes.as_ref()).expect("a write");
    }

    /// GET `path` on the open connection.
    fn get(&mut self, path: &str) -> Answer {
        self.send(format!("GET {path} HTTP/1.1\r\nHost: h\r\n\r\n"));
        self.answer()
    }

    fn post(&mut self, path: &str, body: &[u8]) -> Answer {
        self.send(format!(
            "POST {path} HTTP/1.1\r\nHost: h\r\nContent-Length: {}\r\n\r\n",
            body.len()
        ));
        self.send(body);
        self.answer()
    }

    fn fill(&mut self) -> usize {
        let mut part = [0; 64 * 1024];
        let n = self.s.read(&mut part).expect("a read before the limit");
        self.buf.extend_from_slice(&part[..n]);
        n
    }

    fn head(&mut self) -> String {
        loop {
            if let Some(i) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = latin1(&self.buf[..i]);
                self.buf.drain(..i + 4);
                return head;
            }
            assert!(self.fill() > 0, "EOF in a head: {:?}", latin1(&self.buf));
        }
    }

    /// The next answer; `head_only`: to a HEAD request.
    fn read_answer(&mut self, head_only: bool) -> Answer {
        let head = self.head();
        let mut lines = head.split("\r\n");
        let status = lines.next().expect("a status line");
        let status = status
            .strip_prefix("HTTP/1.1 ")
            .and_then(|s| s.get(..3))
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("a bad status line {status:?}"));
        let headers = lines
            .map(|l| {
                let (n, v) = l.split_once(": ").expect("a header line");
                (n.to_ascii_lowercase(), v.to_string())
            })
            .collect::<Vec<(String, String)>>();
        let mut a = Answer {
            status,
            headers,
            body: Vec::new(),
        };
        assert_eq!(a.all("date").len(), 1, "one Date line: {a:?}");
        let len = match a.header("content-length") {
            Some(n) if !head_only => n.parse().expect("a length"),
            _ => 0,
        };
        while self.buf.len() < len {
            assert!(self.fill() > 0, "EOF in a body");
        }
        a.body = self.buf.drain(..len).collect::<Vec<u8>>();
        a
    }

    fn answer(&mut self) -> Answer {
        self.read_answer(false)
    }

    /// All bytes to the end of the connection. A reset counts as a close: the OS sends one when
    /// the server closes before it read all bytes.
    fn rest(&mut self) -> Vec<u8> {
        let mut part = [0; 4096];
        loop {
            match self.s.read(&mut part) {
                Ok(0) => break,
                Ok(n) => self.buf.extend_from_slice(&part[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    break;
                }
                Err(e) => panic!("no EOF: {e}"),
            }
        }
        std::mem::take(&mut self.buf)
    }

    fn at_eof(&mut self) {
        assert_eq!(latin1(&self.rest()), "", "no more bytes");
    }
}

// ---- connections (E1 to E7) --------------------------------------------------------------------

fn keep_alive(mode: Mode) {
    let s = Server::start(mode, "routes.mjs");
    let mut c = s.connect();
    for i in 0..3 {
        let a = c.get(&format!("/n?{i}"));
        assert_eq!((a.status, a.text()), (200, format!("n?{i}").as_str()));
        assert_eq!(a.header("connection"), None);
        assert_eq!(
            a.header("content-type"),
            Some("text/plain; charset=UTF-8"),
            "CT-NODE"
        );
    }
    drop(c);
    s.stop_clean();
}

#[test]
fn e1_keep_alive() {
    keep_alive(PLAIN);
}

/// 5 requests in 1 write; 40 (more than one task takes); sync and async handlers mixed, with
/// bodies. The answers are in order.
fn pipelining(mode: Mode) {
    let s = Server::start(mode, "routes.mjs");
    let mut c = s.connect();
    for count in [5, 40] {
        let all = (0..count)
            .map(|i| format!("GET /n?{i} HTTP/1.1\r\nHost: h\r\n\r\n"))
            .collect::<String>();
        c.send(all);
        for i in 0..count {
            assert_eq!(c.answer().text(), format!("n?{i}"));
        }
    }
    c.send(
        "GET /timer HTTP/1.1\r\nHost: h\r\n\r\n\
         POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\n\r\nabc\
         GET /throw HTTP/1.1\r\nHost: h\r\n\r\n\
         GET /hi HTTP/1.1\r\nHost: h\r\n\r\n\
         GET /micro HTTP/1.1\r\nHost: h\r\n\r\n\
         GET /n?x HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n\
         GET /hi HTTP/1.1\r\nHost: h\r\n\r\n",
    );
    for want in ["timer", "abc", "Internal Server Error", "Hi", "micro"] {
        assert_eq!(c.answer().text(), want);
    }
    let last = c.answer();
    assert_eq!(
        (last.text(), last.header("connection")),
        ("n?x", Some("close"))
    );
    c.at_eof();
    drop(c);
    let end = s.stop();
    assert!(end.stderr.contains("boom throw"), "{}", end.stderr);
}

#[test]
fn e2_pipelining() {
    pipelining(PLAIN);
}

/// Bytes of every value, so a text step in the path would change them.
fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + i / 251) as u8).collect()
}

fn body_by_length(mode: Mode) {
    let s = Server::start(mode, "routes.mjs");
    let mut c = s.connect();
    let big = if mode.gc_stress.is_some() {
        900
    } else {
        70_000
    };
    for n in [0, 1, 7, 8, 9, big] {
        let data = pattern(n);
        assert_eq!(c.post("/echo", &data).body, data, "{n} bytes");
    }
    assert_eq!(
        c.post("/json", b"{\"a\":[1,\"\xc3\xa9\"]}").text(),
        "{\"got\":{\"a\":[1,\"\u{e9}\"]}}"
    );
    // In parts.
    c.send("POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 6\r\n\r\n");
    c.send("ab");
    c.send("cd");
    c.send("ef");
    assert_eq!(c.answer().text(), "abcdef");
    drop(c);
    s.stop_clean();
}

#[test]
fn e3_a_body_with_content_length() {
    body_by_length(PLAIN);
}

fn chunked_body(mode: Mode) {
    let s = Server::start(mode, "routes.mjs");
    let mut c = s.connect();
    c.send("POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r");
    c.send("\n1;x=y\r\n \r\n");
    c.send("5\r\nwor");
    c.send("ld\r\n0\r\n");
    c.send("\r\n");
    assert_eq!(c.answer().text(), "hello world");
    assert_eq!(c.get("/hi").text(), "Hi");
    drop(c);
    s.stop_clean();
}

#[test]
fn e4_a_chunked_body() {
    chunked_body(PLAIN);
}

#[test]
fn e5_head_and_e6_not_found() {
    let s = Server::routes();
    let mut c = s.connect();
    c.send("HEAD /hi HTTP/1.1\r\nHost: h\r\n\r\n");
    let head = c.read_answer(true);
    let get = c.get("/hi");
    let no_date = |a: &Answer| {
        a.headers
            .iter()
            .filter(|(n, _)| n != "date")
            .cloned()
            .collect::<Vec<(String, String)>>()
    };
    assert_eq!(
        (head.status, no_date(&head)),
        (get.status, no_date(&get)),
        "the head of GET"
    );
    assert_eq!(head.header("content-length"), Some("2"));
    let a = c.get("/nope");
    assert_eq!((a.status, a.text()), (404, "no route"));
    drop(c);
    s.stop_clean();
}

/// A HEAD request to a route that gives a null body (hono answers each GET route so): the length of
/// the GET answer is not known, so there is no length line (RFC 9110 8.6); a length that the handler
/// sets goes out.
#[test]
fn e5_head_of_a_null_body() {
    let s = Server::routes();
    let mut c = s.connect();
    for (path, head, get) in [
        ("/null", None, Some("0")),
        ("/null-length?123", Some("123"), Some("0")),
        ("/null-length?1x", None, Some("0")),
        ("/empty", Some("0"), Some("0")),
        ("/204", None, None),
        ("/304", None, None),
    ] {
        c.send(format!("HEAD {path} HTTP/1.1\r\nHost: h\r\n\r\n"));
        let a = c.read_answer(true);
        assert_eq!(a.header("content-length"), head, "HEAD {path}: {a:?}");
        assert_eq!(a.header("connection"), None, "HEAD {path}");
        let a = c.get(path);
        assert_eq!(a.header("content-length"), get, "GET {path}");
    }
    drop(c);
    s.stop_clean();
}

fn async_handlers(mode: Mode) {
    let s = Server::start(mode, "routes.mjs");
    let mut c = s.connect();
    for name in ["timer", "ready", "micro", "tick", "thenable"] {
        let a = c.get(&format!("/{name}"));
        assert_eq!((a.status, a.text()), (200, name));
    }
    // The server answers others while one waits.
    c.send("GET /hold HTTP/1.1\r\nHost: h\r\n\r\n");
    let mut d = s.connect();
    while d.get("/held").text() != "1" {}
    assert_eq!(d.get("/release").text(), "1");
    assert_eq!(c.answer().text(), "released");
    drop((c, d));
    s.stop_clean();
}

#[test]
fn e7_async_handlers() {
    async_handlers(PLAIN);
}

// ---- errors (E8 to E10) ------------------------------------------------------------------------

/// Each error path gives a 500 with a fixed body and one report, and the connection goes on.
fn errors(mode: Mode) {
    let cases = [
        (
            "/reject",
            "the promise of fetch rejected: Error: boom reject",
        ),
        (
            "/reject-late",
            "the promise of fetch rejected: RangeError: boom late",
        ),
        ("/throw", "fetch threw: TypeError: boom throw"),
        ("/throw-odd", "fetch threw: a value with no text"),
        ("/throw-text", "fetch threw: boom text"),
        (
            "/bad-then",
            "the promise of fetch rejected: Error: boom then",
        ),
        ("/undefined", "fetch gave no Response: undefined"),
        ("/string", "fetch gave no Response: a string"),
        ("/p42", "fetch gave no Response: 42"),
        ("/object", "fetch gave no Response: a value of type object"),
        ("/fake", "fetch gave no Response: a value of type object"),
        (
            "/used",
            "the Response cannot be sent: TypeError: Response body object should not be disturbed or locked",
        ),
    ];
    let s = Server::start(mode, "routes.mjs");
    let mut c = s.connect();
    for (path, _) in cases {
        let a = c.get(path);
        assert_eq!(
            (a.status, a.text(), a.header("content-type")),
            (
                500,
                "Internal Server Error",
                Some("text/plain; charset=UTF-8")
            ),
            "{path}"
        );
        assert_eq!(c.get("/hi").status, 200, "after {path}");
    }
    drop(c);
    let end = s.stop();
    let mut rest = end.stderr.as_str();
    for (path, line) in cases {
        let line = format!("ep9rt: Ep9.serve: {line}");
        match rest.split_once(&line) {
            Some((_, after)) => rest = after,
            None => panic!("{path}: no {line:?} in\n{}", end.stderr),
        }
    }
    assert_eq!(
        end.stderr.matches("ep9rt: Ep9.serve: ").count(),
        cases.len()
    );
    assert!(!end.stderr.contains("Uncaught"), "{}", end.stderr);
}

#[test]
fn e8_to_e10_errors_are_a_500_and_a_report() {
    errors(PLAIN);
}

/// `process.exit(n)` in a handler ends the run with n; the answers before it are sent.
#[test]
fn e8_process_exit_in_a_handler() {
    let s = Server::routes();
    let mut c = s.connect();
    c.send(
        "GET /hi HTTP/1.1\r\nHost: h\r\n\r\n\
         GET /exit HTTP/1.1\r\nHost: h\r\n\r\n",
    );
    assert_eq!(c.answer().text(), "Hi");
    c.at_eof();
    let end = s.end();
    assert_eq!((end.code, end.stderr.as_str()), (Some(3), ""));
}

/// A Response object is sent once: its body is used then.
#[test]
fn e10_a_response_object_is_sent_once() {
    let s = Server::routes();
    let mut c = s.connect();
    assert_eq!(c.get("/kept").text(), "once");
    assert_eq!(c.get("/kept").status, 500);
    drop(c);
    let end = s.stop();
    assert!(
        end.stderr.contains("the Response cannot be sent"),
        "{}",
        end.stderr
    );
}

// ---- clients (E11, E12) ------------------------------------------------------------------------

#[test]
fn e11_a_client_that_closes_early() {
    let s = Server::routes();
    // In a head; after a request; while the handler waits.
    let mut c = s.connect();
    c.send("GET /hi HT");
    drop(c);
    let mut c = s.connect();
    c.send("GET /timer HTTP/1.1\r\nHost: h\r\n\r\n");
    drop(c);
    let mut c = s.connect();
    c.send("GET /hold HTTP/1.1\r\nHost: h\r\n\r\n");
    let mut d = s.connect();
    while d.get("/held").text() != "1" {}
    drop(c);
    assert_eq!(d.get("/release").text(), "1", "the late answer is dropped");
    // A client that shuts its write side gets an answer that is ready at once. While the handler
    // waits, its EOF is the end of the connection, as in node.
    let mut c = s.connect();
    c.send("GET /hi HTTP/1.1\r\nHost: h\r\n\r\n");
    c.s.shutdown(Shutdown::Write).expect("a shutdown");
    assert_eq!(c.answer().text(), "Hi");
    c.at_eof();
    let mut c = s.connect();
    c.send("GET /hold HTTP/1.1\r\nHost: h\r\n\r\n");
    c.s.shutdown(Shutdown::Write).expect("a shutdown");
    c.at_eof();
    assert_eq!(d.get("/hi").text(), "Hi");
    drop(d);
    s.stop_clean();
}

/// Clients that leave while their handler waits for ever: the server sees it, so nothing of them is
/// left and the process ends after `stop()`.
#[test]
fn e11_clients_that_leave_while_their_handler_waits() {
    let s = Server::routes();
    let gone = (0..20)
        .map(|_| {
            let mut c = s.connect();
            c.send("GET /hold HTTP/1.1\r\nHost: h\r\n\r\n");
            c
        })
        .collect::<Vec<Client>>();
    let mut d = s.connect();
    while d.get("/held").text() != "20" {}
    drop((gone, d));
    s.stop_clean();
}

/// An error of a handler whose client left: no answer, and the one report on stderr.
#[test]
fn e11_an_error_after_the_client_left() {
    let s = Server::routes();
    let mut c = s.connect();
    c.send("GET /hold-throw HTTP/1.1\r\nHost: h\r\n\r\n");
    let mut d = s.connect();
    while d.get("/held").text() != "1" {}
    drop(c);
    assert_eq!(d.get("/release").text(), "1");
    drop(d);
    let end = s.stop();
    let line = "ep9rt: Ep9.serve: the promise of fetch rejected: Error: boom gone";
    assert!(end.stderr.starts_with(line), "{:?}", end.stderr);
    assert_eq!(end.stderr.matches("ep9rt: ").count(), 1, "{}", end.stderr);
}

#[test]
fn e12_a_slow_client() {
    let s = Server::routes();
    let mut c = s.connect();
    for b in b"GET /n?slow HTTP/1.1\r\nHost: h\r\n\r\n" {
        c.send([*b]);
    }
    assert_eq!(c.answer().text(), "n?slow");
    // A reader of small parts: 4 MiB is more than the socket buffers hold.
    c.send("GET /big HTTP/1.1\r\nHost: h\r\n\r\n");
    let mut d = s.connect();
    assert_eq!(d.get("/hi").text(), "Hi", "the server does not wait for it");
    let a = c.answer();
    assert_eq!(a.body.len(), 4 << 20);
    assert!(
        a.body
            .chunks(16)
            .all(|part| part == b"abcdefghijklmnop".as_slice())
    );
    assert_eq!(c.get("/hi").text(), "Hi");
    drop((c, d));
    s.stop_clean();
}

/// The idle timer does not run while an answer is sent: a client that reads late gets all bytes, and
/// the answer of the request that it sent in the meantime.
#[test]
fn e12_the_idle_timer_starts_after_the_last_byte() {
    let s = Server::with_options(PLAIN, "routes.mjs", "{\"idleTimeoutMs\":400}");
    let mut c = s.connect();
    c.send("GET /big?2 HTTP/1.1\r\nHost: h\r\n\r\n");
    while s.get("/bigs").text() != "1" {}
    // The server does not read this one yet: it has bytes to send.
    c.send("GET /hi HTTP/1.1\r\nHost: h\r\n\r\n");
    // 3 times the idle timeout with no read.
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(c.answer().body.len(), 8 << 20);
    assert_eq!(c.answer().text(), "Hi");
    // Then it does run.
    c.at_eof();
    s.stop_clean();
}

/// A pipelined request waits until the answers before it left: a client that does not read cannot
/// fill the memory of the server.
#[test]
fn e12_pipelined_requests_wait_for_the_reader() {
    const COUNT: usize = 24;
    let s = Server::routes();
    let mut c = s.connect();
    c.send("GET /big HTTP/1.1\r\nHost: h\r\n\r\n".repeat(COUNT));
    let mut d = s.connect();
    while d.get("/bigs").text() == "0" {}
    // Time for many more turns.
    for _ in 0..200 {
        d.get("/hi");
    }
    let ran = d.get("/bigs").text().parse::<usize>().expect("a number");
    assert!(
        ran <= 8,
        "{ran} of {COUNT} handlers of 4 MiB ran with no read"
    );
    for i in 0..COUNT {
        assert_eq!(c.answer().body.len(), 4 << 20, "answer {i}");
    }
    assert_eq!(d.get("/bigs").text(), COUNT.to_string());
    assert_eq!(c.get("/hi").text(), "Hi");
    drop((c, d));
    s.stop_clean();
}

/// 2 pipelined requests of a client that ends its write side while the first answer, the one of a
/// promise, is on its way: both are complete, so both get their answer.
#[test]
fn e12_a_request_behind_a_late_answer() {
    let s = Server::routes();
    let mut c = s.connect();
    c.send(
        "GET /big-late?2 HTTP/1.1\r\nHost: h\r\n\r\n\
         GET /hi HTTP/1.1\r\nHost: h\r\n\r\n",
    );
    // The first answer is made, and it is more than the socket buffers hold.
    while s.get("/bigs").text() != "1" {}
    c.s.shutdown(Shutdown::Write).expect("a shutdown");
    assert_eq!(c.answer().body.len(), 8 << 20);
    assert_eq!(c.answer().text(), "Hi");
    c.at_eof();
    s.stop_clean();
}

// ---- request data (E18) ------------------------------------------------------------------------

#[test]
fn e18_request_data() {
    let s = Server::routes();
    let mut c = s.connect();
    c.send(
        b"POST /info?a=%20b HTTP/1.1\r\nHost: LocalHost:8080\r\nX-One: 1\r\nCookie: a=1\r\n\
          x-one:  2 \r\nX-Latin: caf\xe9\r\nContent-Length: 3\r\nContent-Type: text/x\r\n\r\nabc",
    );
    assert_eq!(
        c.answer().text(),
        "{\"method\":\"POST\",\"url\":\"http://localhost:8080/info?a=%20b\",\
         \"headers\":[[\"content-length\",\"3\"],[\"content-type\",\"text/x\"],[\"cookie\",\"a=1\"],\
         [\"host\",\"LocalHost:8080\"],[\"x-latin\",\"caf\u{e9}\"],[\"x-one\",\"1, 2\"]],\
         \"before\":false,\"after\":true,\"body\":\"abc\"}"
    );
    c.send(
        b"GET /get HTTP/1.1\r\nHost: h\r\nx-one: a\r\nX-One: b\r\nX-Two:\r\nx-latin: \xe9\r\n\r\n",
    );
    assert_eq!(c.answer().text(), "a, b||false|\u{e9}|true|true");
    c.send("POST /clone HTTP/1.1\r\nHost: h\r\nx-one: a\r\nContent-Length: 2\r\n\r\nhi");
    assert_eq!(c.answer().text(), "a|a|PUT|true|true|hi|hi");
    assert_eq!(c.post("/twice", b"x").text(), "TypeError");
    c.send("GET /early-headers HTTP/1.1\r\nHost: h\r\nx-one: kept\r\n\r\n");
    assert_eq!(c.answer().text(), "kept");
    // DV-9: a first read of the headers after the answer.
    assert_eq!(c.get("/late-headers").text(), "now");
    assert_eq!(
        c.get("/late").text(),
        "TypeError: ep9: the request is closed"
    );
    // Other methods, and GET with a body (its body is null, as with @hono/node-server).
    c.send("OPTIONS /info HTTP/1.1\r\nHost: h\r\n\r\n");
    assert!(c.answer().text().starts_with("{\"method\":\"OPTIONS\""));
    c.send("PROPFIND /info HTTP/1.1\r\nHost: h\r\n\r\n");
    assert!(c.answer().text().starts_with("{\"method\":\"PROPFIND\""));
    c.send("GET /info HTTP/1.1\r\nHost: h\r\nContent-Length: 1\r\n\r\nx");
    assert!(c.answer().text().ends_with("\"body\":\"\"}"));
    drop(c);
    s.stop_clean();
}

#[test]
fn e18_the_url_of_a_request() {
    let s = Server::routes();
    let mut c = s.connect();
    let mut url = |target: &str| {
        c.send(format!(
            "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:3000\r\n\r\n"
        ));
        let a = c.answer();
        let text = a.text().to_string();
        match text.split_once("\"url\":\"") {
            Some((_, rest)) => rest.split('"').next().unwrap_or_default().to_string(),
            None => format!("{} {text}", a.status),
        }
    };
    assert_eq!(url("/info"), "http://127.0.0.1:3000/info");
    assert_eq!(url("/a/../info"), "http://127.0.0.1:3000/info");
    assert_eq!(url("/info?x=%zz"), "http://127.0.0.1:3000/info?x=%zz");
    assert_eq!(url("http://other/info"), "http://other/info");
    // Refused targets: 400 with no body; the connection stays.
    assert_eq!(url("/%2e%2e/info"), "400 ");
    assert_eq!(url("*"), "400 ");
    assert_eq!(url("/info"), "http://127.0.0.1:3000/info");
    drop(c);
    s.stop_clean();
}

// ---- answers (E19) -----------------------------------------------------------------------------

#[test]
fn e19_response_bodies() {
    let s = Server::routes();
    let mut c = s.connect();
    let bytes: [(&str, &[u8], Option<&str>); 7] = [
        ("/null", b"", None),
        ("/empty", b"", Some("text/plain; charset=UTF-8")),
        (
            "/utf8",
            "h\u{e9} \u{20ac} \u{1f600} \u{fffd}".as_bytes(),
            Some("text/plain; charset=UTF-8"),
        ),
        (
            "/latin1-body",
            "caf\u{e9}".as_bytes(),
            Some("text/plain; charset=UTF-8"),
        ),
        ("/bytes", &[255, 1, 2, 3, 4, 5, 6, 7, 8, 9], None),
        ("/buffer", b"hi", None),
        ("/plain", b"plain", Some("text/plain")),
    ];
    for (path, body, kind) in bytes {
        let a = c.get(path);
        assert_eq!((a.status, a.body.as_slice()), (200, body), "{path}");
        assert_eq!(a.header("content-type"), kind, "{path}");
        assert_eq!(
            a.header("content-length"),
            Some(body.len().to_string().as_str()),
            "{path}: the length is in bytes"
        );
    }
    for (path, status) in [("/204", 204), ("/304", 304)] {
        let a = c.get(path);
        assert_eq!((a.status, a.header("content-length")), (status, None));
    }
    let a = c.get("/418");
    assert_eq!((a.status, a.text()), (418, "teapot"));
    drop(c);
    s.stop_clean();
}

#[test]
fn e19_response_headers() {
    let s = Server::routes();
    let mut c = s.connect();
    let a = c.get("/cookies");
    assert_eq!(a.all("set-cookie"), ["a=1", "b=2"]);
    assert_eq!(a.all("x-join").join(", "), "1, 2");
    assert_eq!(a.header("x-latin"), Some("caf\u{e9}"));
    let a = c.get("/owned");
    assert_eq!(a.text(), "owned");
    assert_eq!(a.all("content-length"), ["5"]);
    assert_eq!(a.all("transfer-encoding").len(), 0);
    assert_eq!(a.all("keep-alive").len(), 0);
    assert_eq!(a.all("connection").len(), 0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    let date = a.header("date").expect("a Date line");
    assert!(
        (now - 5..=now + 5).any(|t| ep9_http::imf_fixdate(t) == date.as_bytes()),
        "{date:?} is not within 5 s of the clock of the test"
    );
    assert_eq!(a.header("x-mine"), Some("yes"));
    // More lines than the stack array holds.
    let a = c.get("/many");
    for i in 0..40 {
        assert_eq!(a.header(&format!("x-h{i}")), Some(format!("v{i}").as_str()));
    }
    let a = c.get("/close");
    assert_eq!((a.text(), a.header("connection")), ("close", Some("close")));
    c.at_eof();
    drop(c);
    s.stop_clean();
}

#[test]
fn e19_protocol_forms() {
    let s = Server::routes();
    // HTTP/1.0: no Host needed (the host of the server), and the connection closes.
    let mut c = s.connect();
    c.send("GET /info HTTP/1.0\r\n\r\n");
    let a = c.answer();
    assert!(a.text().contains("\"url\":\"http://127.0.0.1/info\""));
    assert_eq!(a.header("connection"), Some("close"));
    c.at_eof();
    drop(c);
    // Connection: close of the client.
    let mut c = s.connect();
    c.send("GET /hi HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n");
    assert_eq!(c.answer().header("connection"), Some("close"));
    c.at_eof();
    drop(c);
    // Expect: 100-continue.
    let mut c = s.connect();
    c.send("POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\n");
    assert_eq!(c.head(), "HTTP/1.1 100 Continue");
    c.send("ok");
    assert_eq!(c.answer().text(), "ok");
    drop(c);
    s.stop_clean();
}

/// The last answer of a connection reaches a client that goes on sending: all its bytes, then a
/// clean end and no reset.
#[test]
fn e19_the_last_answer_reaches_a_client_that_goes_on_sending() {
    let s = Server::routes();
    for i in 0..5 {
        // Bytes that come with the request (the server does not read all of them before its answer),
        // and bytes that come after the answer.
        for (path, size, with, after) in [("/big", 4 << 20, 128 << 10, 0), ("/hi", 2, 0, 3 << 20)] {
            let mut c = s.connect();
            let get = format!("GET {path} HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n");
            c.send([get.as_bytes(), vec![b'x'; with].as_slice()].concat());
            let a = c.answer();
            assert_eq!(a.header("connection"), Some("close"));
            assert_eq!(a.body.len(), size, "{path}");
            c.send(vec![b'x'; after]);
            c.s.read_to_end(&mut c.buf)
                .unwrap_or_else(|e| panic!("{i} {path}: no clean end: {e}"));
            assert_eq!(latin1(&c.buf), "", "{path}");
        }
    }
    s.stop_clean();
}

// ---- refusals, timers, stop (E13 to E16) -------------------------------------------------------

/// Sends `bytes` on a new connection: the status of the refusal, which closes the connection and
/// has no body.
fn refused(s: &Server, bytes: impl AsRef<[u8]>) -> u16 {
    let mut c = s.connect();
    c.send(bytes);
    refusal(&mut c)
}

/// Reads one refusal and the end of the connection.
fn refusal(c: &mut Client) -> u16 {
    let got = latin1(&c.rest());
    let (head, body) = got.split_once("\r\n\r\n").expect("a head");
    assert!(head.contains("\r\nConnection: close"), "{got}");
    assert_eq!(body, "");
    head.strip_prefix("HTTP/1.1 ")
        .and_then(|s| s.get(..3))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("a bad status line: {got}"))
}

#[test]
fn e13_limits() {
    let s = Server::routes();
    // 1 byte too many and no more (a client that sends more: the next test).
    let start = "GET /hi HTTP/1.1\r\nHost: h\r\nx: ";
    let long = "a".repeat((16 << 10) + 1 - start.len());
    assert_eq!(
        refused(&s, format!("{start}{long}")),
        431,
        "a head above 16 KiB"
    );
    let mut c = s.connect();
    let fits = "a".repeat((16 << 10) - 4 - start.len());
    c.send(format!("{start}{fits}\r\n\r\n"));
    assert_eq!(c.answer().text(), "Hi", "a head of 16 KiB");
    let lines = |n: usize| (0..n).map(|i| format!("x{i}: 1\r\n")).collect::<String>();
    let head = |n| format!("GET /hi HTTP/1.1\r\nHost: h\r\n{}\r\n", lines(n));
    assert_eq!(refused(&s, head(100)), 431, "101 headers");
    let mut c = s.connect();
    c.send(head(99));
    assert_eq!(c.answer().text(), "Hi", "100 headers");
    // The default body cap is 1 MiB. The refusal comes with the head, or with the chunk size.
    let over = (1 << 20) + 1;
    assert_eq!(
        refused(
            &s,
            format!("POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: {over}\r\n\r\n")
        ),
        413
    );
    assert_eq!(
        refused(
            &s,
            format!(
                "POST /text HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n{over:x}\r\n"
            )
        ),
        413
    );
    let full = vec![b'x'; 1 << 20];
    assert_eq!(c.post("/text", &full).body.len(), 1 << 20, "1 MiB");
    drop(c);
    s.stop_clean();
}

/// A client that writes its whole body, and only then reads, gets the refusal and a clean end: the
/// server does not reset the connection. The same behind the answer of a pipelined request.
#[test]
fn e13_a_refusal_reaches_a_client_that_sends_its_body() {
    let s = Server::routes();
    let body = vec![b'x'; 3 << 20];
    let length = format!("Content-Length: {}\r\n\r\n", body.len());
    let chunk = format!("Transfer-Encoding: chunked\r\n\r\n{:x}\r\n", body.len());
    for i in 0..5 {
        for (first, framing) in [(false, &length), (false, &chunk), (true, &length)] {
            let mut c = s.connect();
            let get = "GET /hi HTTP/1.1\r\nHost: h\r\n\r\n";
            c.send(format!(
                "{}POST /text HTTP/1.1\r\nHost: h\r\n{framing}",
                if first { get } else { "" }
            ));
            c.send(&body);
            if first {
                assert_eq!(c.answer().text(), "Hi");
            }
            c.s.read_to_end(&mut c.buf)
                .unwrap_or_else(|e| panic!("{i} {first} {framing:?}: no clean end: {e}"));
            assert_eq!(
                latin1(&c.buf),
                "HTTP/1.1 413 Payload Too Large\r\nConnection: close\r\n\r\n"
            );
        }
    }
    s.stop_clean();
}

#[test]
fn e13_the_body_cap_option() {
    let s = Server::with_options(PLAIN, "routes.mjs", "{\"maxBodyBytes\":10}");
    let mut c = s.connect();
    assert_eq!(c.post("/text", b"0123456789").text(), "0123456789");
    drop(c);
    let post = "POST /text HTTP/1.1\r\nHost: h\r\n";
    assert_eq!(
        refused(&s, format!("{post}Content-Length: 11\r\n\r\n")),
        413
    );
    assert_eq!(
        refused(
            &s,
            format!(
                "{post}Transfer-Encoding: chunked\r\n\r\n6\r\n012345\r\n5\r\n67890\r\n0\r\n\r\n"
            )
        ),
        413
    );
    s.stop_clean();
}

#[test]
fn e14_bad_requests() {
    let s = Server::routes();
    let cases = [
        ("no Host", "GET /hi HTTP/1.1\r\n\r\n", 400),
        (
            "both lengths",
            "POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            400,
        ),
        (
            "2 lengths",
            "POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\nContent-Length: 4\r\n\r\nabcd",
            400,
        ),
        (
            "a bad chunk size",
            "POST /text HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            400,
        ),
        (
            "a space before the colon",
            "GET /hi HTTP/1.1\r\nHost: h\r\nx : 1\r\n\r\n",
            400,
        ),
        (
            "a line fold",
            "GET /hi HTTP/1.1\r\nHost: h\r\nx: 1\r\n 2\r\n\r\n",
            400,
        ),
        (
            "another version",
            "GET /hi HTTP/3.0\r\nHost: h\r\n\r\n",
            505,
        ),
    ];
    for (what, bytes, status) in cases {
        assert_eq!(refused(&s, bytes), status, "{what}");
    }
    // Behind a good request: the answer, then the refusal.
    let mut c = s.connect();
    c.send("GET /hi HTTP/1.1\r\nHost: h\r\n\r\nGET /hi HTTP/1.1\r\n\r\n");
    assert_eq!(c.answer().text(), "Hi");
    assert_eq!(refusal(&mut c), 400);
    s.stop_clean();
}

#[test]
fn e15_the_header_and_idle_timers() {
    // The header timer: a head, and a body, that does not come in time.
    let s = Server::with_options(PLAIN, "routes.mjs", "{\"headerTimeoutMs\":300}");
    for part in [
        "GET /hi HTTP/1.1\r\nHo",
        "POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\n\r\na",
    ] {
        let t0 = Instant::now();
        assert_eq!(refused(&s, part), 408);
        let t = t0.elapsed();
        assert!(
            t >= Duration::from_millis(290) && t < Duration::from_secs(5),
            "{t:?}"
        );
    }
    s.stop_clean();
    // The idle timer closes with no bytes: before the first request and after an answer. A
    // request in flight has no timer.
    let options = "{\"idleTimeoutMs\":300,\"headerTimeoutMs\":300}";
    let s = Server::with_options(PLAIN, "routes.mjs", options);
    let t0 = Instant::now();
    let mut c = s.connect();
    c.at_eof();
    let mut c = s.connect();
    assert_eq!(c.get("/sleep?700").text(), "slept");
    c.at_eof();
    let t = t0.elapsed();
    assert!(
        t >= Duration::from_millis(1290) && t < Duration::from_secs(10),
        "{t:?}"
    );
    s.stop_clean();
}

/// The answer to a request on a connection that sends `first`, and then `rest` while the JS of
/// another request runs for 2 s.
fn behind_js_work(options: &str, first: &str, rest: &str) -> Answer {
    let s = Server::with_options(PLAIN, "routes.mjs", options);
    let mut c = s.connect();
    c.send(first);
    if first.ends_with("\r\n\r\n") {
        assert_eq!(c.answer().text(), "Hi");
    }
    // The server read `first` before it answers this one.
    let mut d = s.connect();
    assert_eq!(d.get("/hi").text(), "Hi");
    d.send("GET /block?2000 HTTP/1.1\r\nHost: h\r\n\r\n");
    std::thread::sleep(Duration::from_millis(300));
    c.send(rest);
    assert_eq!(d.answer().text(), "blocked");
    let a = c.answer();
    drop((c, d));
    s.stop_clean();
    a
}

/// JS work that is longer than the idle timeout: the next request of another connection waits in its
/// socket for that time, and then it gets its answer.
#[test]
fn e15_js_work_longer_than_the_idle_timeout() {
    let get = "GET /hi HTTP/1.1\r\nHost: h\r\n\r\n";
    let a = behind_js_work("{\"idleTimeoutMs\":1000}", get, get);
    assert_eq!((a.status, a.text()), (200, "Hi"));
}

/// The same with the header timeout: the rest of a body came in time, so there is no 408.
#[test]
fn e15_js_work_longer_than_the_header_timeout() {
    let a = behind_js_work(
        "{\"headerTimeoutMs\":1000}",
        "POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 10\r\n\r\nhello",
        "world",
    );
    assert_eq!((a.status, a.text()), (200, "helloworld"));
}

/// `stop()`: no new connection; an idle one closes; a request in flight gets its answer, which
/// says `Connection: close`; then the process ends.
fn clean_stop(mode: Mode) {
    let s = Server::start(mode, "routes.mjs");
    let mut idle = s.connect();
    assert_eq!(idle.get("/hi").text(), "Hi");
    let mut waits = s.connect();
    waits.send("GET /hold HTTP/1.1\r\nHost: h\r\n\r\nGET /hi HTTP/1.1\r\nHost: h\r\n\r\n");
    let mut c = s.connect();
    while c.get("/held").text() != "1" {}
    let a = c.get("/stop-then-release");
    assert_eq!(
        (a.text(), a.header("connection")),
        ("stopping", Some("close"))
    );
    c.at_eof();
    idle.at_eof();
    assert!(
        TcpStream::connect_timeout(&s.addr(), SOCKET).is_err(),
        "the listener is closed"
    );
    let a = waits.answer();
    assert_eq!(
        (a.text(), a.header("connection")),
        ("released", Some("close"))
    );
    waits.at_eof();
    // Behind its last answer the server waits for the client to close (2 s with no byte).
    drop((idle, waits, c));
    let end = s.end();
    assert_eq!((end.code, end.stderr.as_str()), (Some(0), ""));
}

#[test]
fn e16_a_clean_stop() {
    clean_stop(PLAIN);
}

/// `stop()` lets a request that is half read come to its end: its answer says `Connection: close`.
#[test]
fn e16_a_half_read_request_is_answered_after_stop() {
    let s = Server::routes();
    let mut body = s.connect();
    body.send("POST /text HTTP/1.1\r\nHost: h\r\nContent-Length: 10\r\n\r\nhello");
    let mut head = s.connect();
    head.send("GET /hi HT");
    let mut d = s.connect();
    assert_eq!(d.get("/hi").text(), "Hi");
    assert_eq!(d.get("/stop").text(), "stopping");
    d.at_eof();
    drop(d);
    body.send("world");
    head.send("TP/1.1\r\nHost: h\r\n\r\n");
    for (mut c, want) in [(body, "helloworld"), (head, "Hi")] {
        let a = c.answer();
        assert_eq!((a.text(), a.header("connection")), (want, Some("close")));
        c.at_eof();
    }
    let end = s.end();
    assert_eq!((end.code, end.stderr.as_str()), (Some(0), ""));
}

// ---- the default-export rule (E17) -------------------------------------------------------------

#[test]
fn e17_the_default_export_rule() {
    for (program, flags, want, printed) in [
        ("default-hono.mjs", &["--port", "0"][..], "from hono", ""),
        (
            "default-object.mjs",
            &["--port=0"][..],
            "the object 1",
            "the entry ran\n",
        ),
        (
            "default-function.mjs",
            &["--port", "0", "--module"][..],
            "stopping",
            "",
        ),
    ] {
        let file = file(program);
        let mut args = flags.to_vec();
        args.push(&file);
        let s = Server::spawn(PLAIN, &args).listening("listening on http://127.0.0.1:");
        assert_eq!(s.get("/").text(), want, "{program}");
        // The limits are on: the body cap of 1 MiB.
        let over = (1 << 20) + 1;
        assert_eq!(
            refused(
                &s,
                format!("POST / HTTP/1.1\r\nHost: h\r\nContent-Length: {over}\r\n\r\n")
            ),
            413,
            "{program}"
        );
        let line = format!("ep9rt: listening on http://127.0.0.1:{}\n", s.port);
        let end = s.stop();
        assert_eq!(
            (end.stdout.as_str(), end.stderr),
            (printed, line),
            "{program}"
        );
    }
}

/// A program or a command line with no rule is a plain run.
#[test]
fn e17_plain_runs() {
    let cases = [
        // No --port.
        (vec![file("default-hono.mjs")], ""),
        // No default export with a fetch function; a CommonJS file; -e code.
        (
            vec!["--port=0".into(), file("default-none.mjs")],
            "a plain run\n",
        ),
        (
            vec!["--port=0".into(), file("default-common.cjs")],
            "a plain run\n",
        ),
        (
            vec![
                "--port=0".into(),
                "--module".into(),
                "-e".into(),
                "export default { fetch() {} }; print('a plain run');".into(),
            ],
            "a plain run\n",
        ),
        // Behind the file, --port is the program's.
        (
            vec![file("default-none.mjs"), "--port=0".into()],
            "a plain run\n",
        ),
    ];
    for (args, out) in cases {
        let args = args.iter().map(String::as_str).collect::<Vec<&str>>();
        let end = Server::spawn(PLAIN, &args).end();
        assert_eq!(
            (end.code, end.stdout.as_str(), end.stderr.as_str()),
            (Some(0), out, ""),
            "{args:?}"
        );
    }
}

#[test]
fn e17_a_bad_port() {
    let app = file("default-hono.mjs");
    for args in [
        vec!["--port"],
        vec!["--port", "x", &app],
        vec!["--port=", &app],
        vec!["--port=65536", &app],
        vec!["--port=+1", &app],
        vec!["--port", "-1", &app],
    ] {
        let end = Server::spawn(PLAIN, &args).end();
        assert_eq!(end.code, Some(2), "{args:?}\n{}", end.stderr);
        assert!(end.stderr.contains("--port"), "{}", end.stderr);
    }
    // A port in use is an error of the program.
    let taken = TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let port = taken.local_addr().expect("an address").port().to_string();
    let end = Server::spawn(PLAIN, &["--port", &port, &app]).end();
    assert_eq!(end.code, Some(1), "{}", end.stderr);
    assert!(
        end.stderr
            .contains("Uncaught Error: listen EADDRINUSE: address already in use 127.0.0.1:"),
        "{}",
        end.stderr
    );
}

// ---- GC stress (E22) ---------------------------------------------------------------------------

/// A collection before every n-th allocation, with the heap verifier (the constants of
/// `tests/e2e.rs`: a debug build is slow).
const STRESS: Mode = Mode {
    gc_stress: Some(if cfg!(debug_assertions) { 4 } else { 1 }),
};

/// [`STRESS`] for long requests. The first request of the bench app builds hono's router: with
/// n = 4 in a debug build it takes 21 to 25 s on an idle Mac, and on a busy VM it passed the 30 s
/// limit of a read. So a debug build has the next n of the rule of `tests/e2e.rs` (4, 16, 64); a
/// release build has n = 1.
const STRESS_LONG: Mode = Mode {
    gc_stress: Some(if cfg!(debug_assertions) { 16 } else { 1 }),
};

#[test]
fn e22_gc_stress_keep_alive_and_pipelining() {
    keep_alive(STRESS);
    pipelining(STRESS);
}

#[test]
fn e22_gc_stress_bodies() {
    body_by_length(STRESS);
    chunked_body(STRESS);
}

/// `req.headers` has the text of each line, for a head with more lines than the 16 that go to its
/// array at once (`web/fetch/list.rs` `FEW`).
#[test]
fn e22_gc_stress_header_lines() {
    let s = Server::start(STRESS_LONG, "routes.mjs");
    let mut c = s.connect();
    for lines in [8, 40] {
        let mut head = String::from("GET /info HTTP/1.1\r\nHost: h\r\n");
        let mut want = String::from("[\"host\",\"h\"]");
        for i in 0..lines {
            head += &format!("X-Line-{i:02}: Text {i} of {lines}\r\n");
            want += &format!(",[\"x-line-{i:02}\",\"Text {i} of {lines}\"]");
        }
        c.send(head + "\r\n");
        assert_eq!(
            c.answer().text(),
            format!(
                "{{\"method\":\"GET\",\"url\":\"http://h/info\",\"headers\":[{want}],\
                 \"before\":false,\"after\":false,\"body\":\"\"}}"
            ),
            "{lines} lines"
        );
    }
    drop(c);
    s.stop_clean();
}

#[test]
fn e22_gc_stress_async_handlers() {
    async_handlers(STRESS);
}

#[test]
fn e22_gc_stress_errors() {
    errors(STRESS);
}

#[test]
fn e22_gc_stress_a_clean_stop() {
    clean_stop(STRESS);
}

#[test]
fn e22_gc_stress_the_bench_app() {
    bench_app(STRESS_LONG);
}

// ---- the bench app (E20, E21) ------------------------------------------------------------------

/// `JSON.stringify` of a string of Latin-1 chars.
fn json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `checkValue` of `tools/bench/http/n0.mjs`.
fn check_value(a: &Answer) -> String {
    let skip = [
        "date",
        "connection",
        "keep-alive",
        "content-length",
        "transfer-encoding",
    ];
    let mut names = a
        .headers
        .iter()
        .map(|(n, _)| n.as_str())
        .filter(|n| !skip.contains(n))
        .collect::<Vec<&str>>();
    names.sort_unstable();
    names.dedup();
    format!(
        "status {}; content-type {}; headers {}; body {}",
        a.status,
        a.header("content-type").unwrap_or("null"),
        names.join(","),
        json(&latin1(&a.body))
    )
}

/// Done line (a): every route of the bench app gives the answer of node v24.22.1 with
/// `@hono/node-server` 2.1.13 (`bench-app.expect`), with a connection for each request and on
/// one connection.
fn bench_app(mode: Mode) {
    let expect = std::fs::read_to_string(programs().join("bench-app.expect")).expect("the file");
    let lines = expect
        .lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<&str>>();
    assert_eq!(lines.len(), 26, "/health, 20 routes, HR1 to HR5");
    let s = Server::start(mode, "bench-serve.mjs");
    let mut kept = s.connect();
    for line in lines {
        let f = line.split('\t').collect::<Vec<&str>>();
        let [name, method, path, body, want] = f[..] else {
            panic!("a bad line {line:?}");
        };
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n", s.port);
        let mut data = "";
        if body != "-" {
            data = body;
            head += &format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            );
        }
        let mut c = s.connect();
        c.send(format!("{head}Connection: close\r\n\r\n{data}"));
        assert_eq!(check_value(&c.answer()), want, "{name}");
        c.at_eof();
        kept.send(format!("{head}\r\n{data}"));
        assert_eq!(check_value(&kept.answer()), want, "{name}, keep-alive");
    }
    kept.send("DELETE /stop HTTP/1.1\r\nHost: h\r\n\r\n");
    assert_eq!(kept.answer().text(), "stopping");
    kept.at_eof();
    drop(kept);
    let end = s.end();
    assert_eq!((end.code, end.stderr.as_str()), (Some(0), ""));
}

#[test]
fn e20_the_bench_app_answers_as_node() {
    bench_app(PLAIN);
}

#[test]
fn e21_the_bench_app_is_the_app_of_the_kit() {
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/bench/http/app.mjs");
    assert!(
        std::fs::read(programs().join("bench-app.mjs")).expect("the copy")
            == std::fs::read(kit).expect("the kit's app"),
        "copy tools/bench/http/app.mjs to tests/hono/serve/bench-app.mjs"
    );
}
