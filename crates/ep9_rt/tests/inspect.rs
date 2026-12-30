//! The debugger endpoint of `ep9rt --inspect` (`src/inspect`): the HTTP answers, the security rules
//! on a real socket, a session, and what happens when a client goes away. Each test runs the built
//! binary on a free port of 127.0.0.1.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ep9_inspector::json::{self, Json};

/// No step of a test takes so long, also in a debug build under GC stress.
const LIMIT: Duration = Duration::from_secs(60);

/// A running program with its endpoint.
struct Target {
    child: Child,
    /// `127.0.0.1:port`
    address: String,
    path: String,
    stderr: Receiver<String>,
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn command(args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ep9rt"));
    c.args(args).env_remove("EP9_RT_TRACE");
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

impl Target {
    fn start(args: &[&str]) -> Target {
        let mut child = command(args).spawn().expect("run ep9rt");
        let lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let (to, stderr) = channel::<String>();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                let _ = to.send(line);
            }
        });
        let first = stderr.recv_timeout(LIMIT).expect("a line on stderr");
        let url = first
            .strip_prefix("Debugger listening on ws://")
            .unwrap_or_else(|| panic!("{first}"));
        let (address, id) = url.split_once('/').unwrap();
        assert!(address.starts_with("127.0.0.1:"), "{address}");
        Target {
            child,
            address: address.to_owned(),
            path: format!("/{id}"),
            stderr,
        }
    }

    fn line(&self) -> String {
        self.stderr.recv_timeout(LIMIT).expect("a line on stderr")
    }

    /// The bytes that the endpoint sends for `request`, up to its close.
    fn http(&self, request: &str) -> String {
        let mut s = TcpStream::connect(&self.address).unwrap();
        s.set_read_timeout(Some(LIMIT)).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut answer = Vec::new();
        // (a close with unread bytes can come as an error on Windows)
        let _ = s.read_to_end(&mut answer);
        String::from_utf8(answer).unwrap()
    }

    fn get(&self, path: &str, headers: &str) -> String {
        let host = &self.address;
        self.http(&format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\n{headers}\r\n"
        ))
    }

    fn upgrade(&self, headers: &str) -> String {
        format!(
            "GET {} HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             {headers}\r\n",
            self.path
        )
    }

    /// A session, once the client before it is gone.
    fn connect(&self) -> Client {
        let limit = Instant::now() + LIMIT;
        loop {
            match self.try_connect() {
                Ok(client) => return client,
                Err(status) => assert_eq!(status, "409"),
            }
            assert!(Instant::now() < limit, "the endpoint stays busy");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A session, or the status of the refusal.
    fn try_connect(&self) -> Result<Client, String> {
        let mut socket = TcpStream::connect(&self.address).unwrap();
        socket.set_read_timeout(Some(LIMIT)).unwrap();
        let request = self.upgrade(&format!("Host: {}\r\n", self.address));
        socket.write_all(request.as_bytes()).unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            socket.read_exact(&mut b).unwrap();
            head.push(b[0]);
        }
        let head = String::from_utf8(head).unwrap();
        if status(&head) != "101" {
            return Err(status(&head).to_owned());
        }
        assert!(
            head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"),
            "{head}"
        );
        Ok(Client {
            socket,
            id: 0,
            events: Vec::new(),
        })
    }

    /// The status and stdout, once the program ended by itself.
    fn end(mut self) -> (Option<i32>, String) {
        let limit = Instant::now() + LIMIT;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < limit, "the program does not end");
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut out = String::new();
        let stdout = self.child.stdout.as_mut().unwrap();
        stdout.read_to_string(&mut out).unwrap();
        (status.code(), out)
    }
}

struct Client {
    socket: TcpStream,
    id: u32,
    /// The events that nobody read yet.
    events: Vec<Json>,
}

fn status(answer: &str) -> &str {
    answer.get(9..12).unwrap_or("none")
}

/// The member at `path` (names and indices, with dots between).
fn at<'a>(v: &'a Json, path: &str) -> &'a Json {
    path.split('.').fold(v, |v, key| match v {
        Json::Array(items) => &items[key.parse::<usize>().unwrap()],
        v => v.get(key).unwrap_or(&Json::Null),
    })
}

fn string(v: &Json) -> String {
    let mut text = String::new();
    v.write(&mut text);
    text
}

impl Client {
    fn frame(&mut self, opcode: u8, payload: &[u8]) {
        let mut f = vec![0x80 | opcode];
        match payload.len() {
            n @ 0..=125 => f.push(0x80 | n as u8),
            n @ 126..=0xffff => {
                f.push(0x80 | 126);
                f.extend((n as u16).to_be_bytes());
            }
            n => {
                f.push(0x80 | 127);
                f.extend((n as u64).to_be_bytes());
            }
        }
        let mask = [1, 2, 3, 4];
        f.extend(mask);
        f.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
        self.socket.write_all(&f).unwrap();
    }

    /// The next frame: its opcode and its payload.
    fn read(&mut self) -> (u8, Vec<u8>) {
        let mut head = [0; 2];
        self.socket.read_exact(&mut head).unwrap();
        let mut size = u64::from(head[1]);
        if size == 126 {
            let mut n = [0; 2];
            self.socket.read_exact(&mut n).unwrap();
            size = u16::from_be_bytes(n).into();
        } else if size == 127 {
            let mut n = [0; 8];
            self.socket.read_exact(&mut n).unwrap();
            size = u64::from_be_bytes(n);
        }
        let mut payload = vec![0; size as usize];
        self.socket.read_exact(&mut payload).unwrap();
        (head[0] & 15, payload)
    }

    fn message(&mut self) -> Json {
        let (opcode, payload) = self.read();
        assert_eq!(opcode, 1, "{payload:?}");
        json::parse(std::str::from_utf8(&payload).unwrap()).unwrap()
    }

    fn post(&mut self, method: &str, params: &str) -> u32 {
        self.id += 1;
        let id = self.id;
        let text = format!(r#"{{"id":{id},"method":"{method}","params":{params}}}"#);
        self.frame(1, text.as_bytes());
        id
    }

    /// The whole answer to a request.
    fn send(&mut self, method: &str, params: &str) -> Json {
        let id = self.post(method, params);
        loop {
            let m = self.message();
            if m.get("id") == Some(&id.into()) {
                return m;
            }
            self.events.push(m);
        }
    }

    /// The parameters of the next event `method`; the ones before it are gone.
    fn event(&mut self, method: &str) -> Json {
        loop {
            let m = match self.events.is_empty() {
                true => self.message(),
                false => self.events.remove(0),
            };
            if m.get("method") == Some(&method.into()) {
                return m.get("params").unwrap().clone();
            }
        }
    }

    /// The value of a top-level evaluation, as JSON.
    fn value(&mut self, expression: &str) -> String {
        let mut text = String::new();
        Json::from(expression).write(&mut text);
        let params = format!(r#"{{"expression":{text},"returnByValue":true}}"#);
        let answer = self.send("Runtime.evaluate", &params);
        string(at(&answer, "result.result.value"))
    }

    fn enable(&mut self) {
        self.send("Runtime.enable", "{}");
        self.send("Debugger.enable", "{}");
    }

    fn start(&mut self) {
        self.enable();
        self.send("Runtime.runIfWaitingForDebugger", "{}");
    }

    fn close(mut self) {
        self.frame(8, &1000u16.to_be_bytes());
        // The answer of the endpoint, behind what it sent before.
        while self.read().0 != 8 {}
    }
}

const IDLE: &str = "let n = 41; setInterval(() => {}, 1000)";

// ---- HTTP ----------------------------------------------------------------------------------------

#[test]
fn the_lists() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let ws = format!("ws://{}{}", t.address, t.path);
    for path in ["/json", "/json/list"] {
        let answer = t.get(path, "");
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert!(head.contains("Content-Type: application/json; charset=UTF-8"));
        assert!(!head.to_lowercase().contains("access-control"), "{head}");
        let list = json::parse(body).unwrap();
        assert_eq!(at(&list, "0.id"), &t.path[1..].into());
        assert_eq!(at(&list, "0.type"), &"node".into());
        assert_eq!(at(&list, "0.webSocketDebuggerUrl"), &ws.as_str().into());
    }
    let answer = t.get("/json/version", "");
    let (_, body) = answer.split_once("\r\n\r\n").unwrap();
    let version = json::parse(body).unwrap();
    assert!(string(at(&version, "Browser")).starts_with("\"ep9/"));
}

/// Each request differs from a good one in the point that its rule is about.
#[test]
fn requests_that_the_endpoint_refuses() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let host = format!("Host: {}\r\n", t.address);
    let ask = |request: String| status(&t.http(&request)).to_owned();
    let get = |line: &str, headers: &str| ask(format!("{line} HTTP/1.1\r\n{headers}\r\n"));
    assert_eq!(get("GET /json", &host), "200");
    // A page of another site that got a DNS name for 127.0.0.1.
    assert_eq!(get("GET /json", "Host: evil.example:9229\r\n"), "400");
    assert_eq!(ask(t.upgrade("Host: evil.example\r\n")), "400");
    assert_eq!(get("GET /json", ""), "400");
    // A page in a browser of this machine.
    let origin = |o: &str| format!("{host}Origin: {o}\r\n");
    assert_eq!(ask(t.upgrade(&origin("http://evil.example"))), "403");
    assert_eq!(ask(t.upgrade(&origin("null"))), "403");
    assert_eq!(get("GET /json", &origin("http://127.0.0.1")), "403");
    // A client that does not know the id.
    let other = t
        .upgrade(&host)
        .replace(&t.path, "/00000000-0000-4000-8000-000000000000");
    assert_eq!(ask(other), "404");
    assert_eq!(get("GET /", &host), "404");
    assert_eq!(get("POST /json", &host), "405");
    // A second client, and one after the first one went.
    let first = t.connect();
    assert_eq!(t.try_connect().err().as_deref(), Some("409"));
    first.close();
    t.connect();
}

/// Whether the endpoint still holds a connection after the read timeout of `s`.
fn is_open(s: &mut TcpStream) -> bool {
    let mut b = [0];
    match s.read(&mut b) {
        Ok(n) => n > 0,
        Err(e) => matches!(
            e.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ),
    }
}

#[test]
fn heads_that_are_long_or_slow() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let long = format!("X: {}\r\n", "a".repeat(9000));
    let answer = t.get("/json", &long);
    assert!(matches!(status(&answer), "431" | "none"), "{answer}");
    // One byte at a time does not keep a connection open: the time is for the whole head.
    let begin = Instant::now();
    let mut s = TcpStream::connect(&t.address).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    while s.write_all(b"G").is_ok() && is_open(&mut s) {
        assert!(begin.elapsed() < LIMIT, "the connection stays open");
    }
    assert!(begin.elapsed() > Duration::from_secs(4));
    // The others did not wait for it.
    assert_eq!(status(&t.get("/json", "")), "200");
}

#[test]
fn many_connections_that_say_nothing() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let mut c = t.connect();
    let mut silent: Vec<TcpStream> = (0..100)
        .filter_map(|_| TcpStream::connect(&t.address).ok())
        .collect();
    assert_eq!(c.value("n"), "41");
    // The endpoint holds 32 of them; the last one it closes at once, not after the 5 seconds.
    let last = silent.last_mut().unwrap();
    last.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    assert!(!is_open(last), "no limit for connections with no session");
}

// ---- flags ---------------------------------------------------------------------------------------

#[test]
fn the_address_flags() {
    let t = Target::start(&["--inspect-port=0", "--inspect", "-e", IDLE]);
    let port = t.address.rsplit_once(':').unwrap().1.to_owned();
    assert!(port != "9229" && port != "0");
    // A port that is taken: a line, and the program runs with no debugger.
    let flag = format!("--inspect=127.0.0.1:{port}");
    let out = command(&[&flag, "-e", "print('runs')"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "runs\n");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("Starting inspector on 127.0.0.1:{port} failed: address already in use\n")
    );
    // Only an address starts nothing; a bad one is a usage error.
    let out = command(&["--inspect-port=0", "-e", "1"]).output().unwrap();
    assert_eq!((out.status.code(), out.stderr.len()), (Some(0), 0));
    let out = command(&["--inspect=x:y", "-e", "1"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    // So is an address that another machine can reach.
    let out = command(&["--inspect=0.0.0.0:0", "-e", "print(1)"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("the debugger listens on 127.0.0.1 only"),
        "{text}"
    );
    assert_eq!((out.status.code(), out.stdout.len()), (Some(2), 0));
}

// ---- the end -------------------------------------------------------------------------------------

#[test]
fn a_program_with_no_client_ends_at_once() {
    let t = Target::start(&["--inspect=0", "-e", "print(1)"]);
    assert_eq!(t.end(), (Some(0), "1\n".into()));
}

#[test]
fn a_program_with_a_client_waits_for_its_end() {
    let t = Target::start(&["--inspect-brk=0", "-e", "print(1); process.exitCode = 3"]);
    let mut c = t.connect();
    assert_eq!(t.line(), "Debugger attached.");
    c.send("Runtime.enable", "{}");
    c.send("Runtime.runIfWaitingForDebugger", "{}");
    c.event("Runtime.executionContextDestroyed");
    assert_eq!(t.line(), "Waiting for the debugger to disconnect...");
    // The endpoint still answers.
    let answer = c.send("Runtime.evaluate", r#"{"expression":"1"}"#);
    assert_eq!(at(&answer, "error.message"), &"The program ended".into());
    c.close();
    assert_eq!(t.end(), (Some(3), "1\n".into()));
}

#[test]
fn a_program_that_a_client_ends() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let mut c = t.connect();
    assert_eq!(c.value("n + 1"), "42");
    c.post("Runtime.evaluate", r#"{"expression":"process.exit(5)"}"#);
    assert_eq!(t.line(), "Debugger attached.");
    assert_eq!(t.line(), "Waiting for the debugger to disconnect...");
    c.close();
    assert_eq!(t.end().0, Some(5));
}

/// However the program ends, the client gets every event and the close frame, and stdout has every
/// line.
#[test]
fn everything_arrives_before_the_end() {
    const LINES: usize = 3000;
    for (end, code) in [
        ("", 0),
        ("process.exit(6)", 6),
        ("setTimeout(() => process.exit(7), 1)", 7),
        ("process.exitCode = 8", 8),
        ("throw new Error('last')", 1),
    ] {
        let source = format!("for (let i = 0; i < {LINES}; i++) console.log('line', i); {end}");
        let t = Target::start(&["--inspect-brk=0", "-e", &source]);
        let mut c = t.connect();
        c.send("Runtime.enable", "{}");
        c.send("Runtime.runIfWaitingForDebugger", "{}");
        let mut lines = 0;
        loop {
            let m = match c.events.is_empty() {
                true => c.message(),
                false => c.events.remove(0),
            };
            match m.get("method").and_then(Json::as_str) {
                Some("Runtime.consoleAPICalled") => {
                    let n = u32::try_from(lines).unwrap();
                    assert_eq!(at(&m, "params.args.1.value"), &n.into(), "{end}");
                    lines += 1;
                }
                Some("Runtime.executionContextDestroyed") => break,
                _ => {}
            }
        }
        assert_eq!(lines, LINES, "{end}");
        c.close();
        let (status, out) = t.end();
        assert_eq!(status, Some(code), "{end}");
        let want: String = (0..LINES).map(|i| format!("line {i}\n")).collect();
        assert!(out == want, "{end}: {} bytes", out.len());
    }
}

/// An evaluation in a pause ends the program: the pause is over at once.
#[test]
fn a_program_that_a_client_ends_in_a_pause() {
    for (method, frame) in [
        ("Runtime.evaluate", ""),
        ("Debugger.evaluateOnCallFrame", "callFrameId"),
    ] {
        let t = Target::start(&["--inspect-brk=0", "-e", "print(1); debugger; print(2)"]);
        let mut c = t.connect();
        c.start();
        c.event("Debugger.paused");
        c.send("Debugger.resume", "{}");
        let paused = c.event("Debugger.paused");
        let mut params = r#"{"expression":"process.exit(5)""#.to_owned();
        if !frame.is_empty() {
            let id = string(at(&paused, "callFrames.0.callFrameId"));
            params.push_str(&format!(r#","{frame}":{id}"#));
        }
        c.post(method, &format!("{params}}}"));
        c.event("Runtime.executionContextDestroyed");
        c.close();
        assert_eq!(t.end(), (Some(5), "1\n".into()));
    }
}

// ---- sessions ------------------------------------------------------------------------------------

/// `Debugger.disable` and `Debugger.enable` behind the message that starts the program: the first
/// pause comes, whichever of them the program sees before it runs.
#[test]
fn a_quick_disable_and_enable_at_the_start() {
    for i in 0..10 {
        let t = Target::start(&["--inspect-brk=0", "-e", "print(1)"]);
        let mut c = t.connect();
        c.post("Debugger.enable", "{}");
        c.post("Runtime.runIfWaitingForDebugger", "{}");
        for _ in 0..1 + i % 2 {
            std::thread::sleep(Duration::from_millis(i));
            c.post("Debugger.disable", "{}");
            c.post("Debugger.enable", "{}");
        }
        // (a pause that a disable ended comes again, so the last one counts)
        c.send("Runtime.enable", "{}");
        let first = c
            .events
            .iter()
            .rposition(|e| e.get("method").and_then(Json::as_str) == Some("Debugger.paused"));
        let paused = match first {
            Some(n) => c.events.remove(n).get("params").unwrap().clone(),
            None => c.event("Debugger.paused"),
        };
        assert_eq!(at(&paused, "reason"), &"Break on start".into());
        c.send("Debugger.disable", "{}");
        c.close();
        assert_eq!(t.end(), (Some(0), "1\n".into()));
    }
}

/// Eval code and `Function()` texts that the program made before the client came, short ones and ones
/// that compile their functions late: a `debugger` statement in them pauses.
#[test]
fn eval_code_from_before_the_client() {
    for size in ["10", "5000"] {
        let source = format!(
            "const pad = '/*' + 'x'.repeat({size}) + '*/';
             const f = [
               (0, eval)(pad + '(function first(x) {{ if (x) debugger; return x; }})'),
               (function () {{ let q = 5; return eval(pad + '(function second(x) {{ if (x) debugger; return x + q; }})'); }})(),
               new Function('x', pad + 'if (x) debugger; return x;'),
             ];
             f[0](0); f[1](0);
             setInterval(() => {{ if (globalThis.go) {{ console.log(f.map((g) => g(1)).join()); process.exit(); }} }}, 5);"
        );
        let t = Target::start(&["--inspect=0", "-e", &source]);
        let mut c = t.connect();
        // The program can be at its start still.
        while c.value("typeof setInterval === 'function' && process.uptime() > 0.2") != "true" {}
        c.enable();
        c.value("go = 1");
        for (name, q) in [("first", ""), ("second", "5"), ("anonymous", "")] {
            let paused = c.event("Debugger.paused");
            assert_eq!(at(&paused, "reason"), &"other".into());
            assert_eq!(at(&paused, "callFrames.0.functionName"), &name.into());
            if !q.is_empty() {
                let frame = at(&paused, "callFrames.0.callFrameId").as_str().unwrap();
                let params = format!(r#"{{"callFrameId":"{frame}","expression":"q"}}"#);
                let answer = c.send("Debugger.evaluateOnCallFrame", &params);
                assert_eq!(string(at(&answer, "result.result.value")), q);
            }
            c.send("Debugger.resume", "{}");
        }
        c.event("Runtime.executionContextDestroyed");
        c.close();
        assert_eq!(t.end(), (Some(0), "1,6,1\n".into()), "{size}");
    }
}

/// Eval code that ended is no script for a client that turns the domain on later, and a text that eval
/// runs again and again is one script.
#[test]
fn a_loop_of_eval() {
    let source = "let n = 0; globalThis.go = 0; \
                  for (let i = 0; i < 500; i++) { eval('n + ' + i); eval('n++'); } \
                  globalThis.ready = 1; \
                  setInterval(() => { if (!go) return; for (let i = 0; i < 500; i++) eval('n++'); \
                  console.log(n); process.exit(); }, 5);";
    let is_eval = |e: &Json| {
        e.get("method").and_then(Json::as_str) == Some("Debugger.scriptParsed")
            && at(e, "params.url") == &"".into()
    };
    let t = Target::start(&["--inspect=0", "-e", source]);
    let mut c = t.connect();
    while c.value("globalThis.ready") != "1" {}
    c.enable();
    assert_eq!(c.events.iter().filter(|e| is_eval(e)).count(), 0);
    c.value("go = 1");
    let mut scripts = 0;
    loop {
        let m = match c.events.is_empty() {
            true => c.message(),
            false => c.events.remove(0),
        };
        scripts += usize::from(is_eval(&m));
        let method = m.get("method").and_then(Json::as_str);
        if method == Some("Runtime.executionContextDestroyed") {
            break;
        }
    }
    assert_eq!(scripts, 1);
    c.close();
    assert_eq!(t.end(), (Some(0), "1000\n".into()));
}

/// The end of the Debugger domain takes no object of the Runtime domain away; the end of the session does.
#[test]
fn objects_and_the_debugger_domain() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let mut c = t.connect();
    c.enable();
    let made = c.send("Runtime.evaluate", r#"{"expression":"({ kept: 1 })"}"#);
    let id = at(&made, "result.result.objectId").as_str().unwrap();
    let ask = format!(r#"{{"objectId":"{id}","ownProperties":true}}"#);
    c.send("Debugger.disable", "{}");
    let answer = c.send("Runtime.getProperties", &ask);
    assert_eq!(at(&answer, "result.result.0.name"), &"kept".into());
    c.close();
    let mut c = t.connect();
    c.enable();
    let answer = c.send("Runtime.getProperties", &ask);
    let text = "Could not find object with given id";
    assert_eq!(at(&answer, "error.message"), &text.into());
}

/// The program spends its time in a builtin with a callback that has no loop and no call.
#[test]
fn requests_while_a_builtin_calls_back() {
    let source = "let n = 0, go = 1; const big = Array.from({ length: 1e5 }, (_, i) => i); \
                  while (go) big.slice().sort((a, b) => { n++; return b - a; }); console.log('end')";
    let t = Target::start(&["--inspect=0", "-e", source]);
    let mut c = t.connect();
    c.enable();
    for _ in 0..3 {
        c.send("Debugger.pause", "{}");
        let paused = c.event("Debugger.paused");
        assert_eq!(at(&paused, "reason"), &"other".into());
        c.send("Debugger.resume", "{}");
    }
    c.value("go = 0");
    c.close();
    assert_eq!(t.end(), (Some(0), "end\n".into()));
}

/// The program is idle, in a loop that never polls the event loop, and paused.
#[test]
fn a_client_that_goes_away_with_no_close() {
    let source = "let go = 0; while (!go); print('after'); debugger; print('end')";
    for gc in ["--gc-stress=1000", "--gc-stress=20"] {
        let t = Target::start(&[gc, "--inspect=0", "-e", source]);
        // It attaches in the running loop.
        let mut c = t.connect();
        c.enable();
        assert_eq!(c.value("go"), "0");
        c.send("Debugger.pause", "{}");
        let paused = c.event("Debugger.paused");
        assert_eq!(at(&paused, "callFrames.0.functionName"), &"".into());
        drop(c);
        // The loop runs on, and the next client finds no pause.
        let mut c = t.connect();
        c.enable();
        c.value("go = 1");
        let paused = c.event("Debugger.paused");
        assert_eq!(at(&paused, "reason"), &"other".into());
        drop(c);
        assert_eq!(t.end(), (Some(0), "after\nend\n".into()), "{gc}");
    }
}

#[test]
fn breakpoints_in_files_of_each_format() {
    let dir = std::env::temp_dir().join(format!("ep9rt-inspect-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dep = "let count = 0;\nexport function next(by) {\n  count += by;\n  return count;\n}\n";
    std::fs::write(dir.join("dep.mjs"), dep).unwrap();
    let main = "import { next } from './dep.mjs';\nprint(next(2), next(3));\n";
    std::fs::write(dir.join("main.mjs"), main).unwrap();
    let lib =
        "let count = 0;\nexports.next = function next(by) {\n  count += by;\n  return count;\n};\n";
    std::fs::write(dir.join("lib.cjs"), lib).unwrap();
    let app = "const { next } = require('./lib.cjs');\nprint(next(2), next(3));\n";
    std::fs::write(dir.join("app.cjs"), app).unwrap();
    // TypeScript: the unit has white space where the types were, so places and names are the same.
    let dep = "let count: number = 0;\nexport function next(by: number): number {\n  count += by;\n  \
               return count;\n}\nexport interface T { x: number }\n";
    std::fs::write(dir.join("dep.mts"), dep).unwrap();
    let main = main
        .replace("{ next }", "{ next, type T }")
        .replace("mjs", "mts");
    std::fs::write(dir.join("main.mts"), main).unwrap();
    let lib = lib.replace("(by)", "<T>(this: T, by: number)");
    std::fs::write(dir.join("lib.cts"), lib).unwrap();
    let app = app
        .replace("cjs", "cts")
        .replace("(2)", "<string>(2 as any)");
    std::fs::write(dir.join("app.cts"), app).unwrap();
    for (entry, file) in [
        ("main.mjs", "dep.mjs"),
        ("app.cjs", "lib.cjs"),
        ("main.mts", "dep.mts"),
        ("app.cts", "lib.cts"),
    ] {
        let entry = dir.join(entry);
        // With a debugger no file has stubs, whatever `--lazy-files` says.
        let flags = ["--lazy-files=force", "--inspect-brk=0"];
        let t = Target::start(&[&flags[..], &[entry.to_str().unwrap()]].concat());
        let mut c = t.connect();
        c.enable();
        // The file is not loaded yet; the client learns its URL from the entry.
        c.send("Runtime.runIfWaitingForDebugger", "{}");
        let script = c.event("Debugger.scriptParsed");
        let url = at(&script, "url").as_str().unwrap().to_owned();
        assert!(url.starts_with("file:///"), "{url}");
        assert_eq!(
            at(&script, "isModule"),
            &file.contains(".m").into(),
            "{url}"
        );
        let paused = c.event("Debugger.paused");
        assert_eq!(at(&paused, "reason"), &"Break on start".into());
        let url = format!("{}/{file}", url.rsplit_once('/').unwrap().0);
        let params = format!(r#"{{"url":"{url}","lineNumber":2}}"#);
        c.send("Debugger.setBreakpointByUrl", &params);
        c.post("Debugger.resume", "{}");
        for (by, count) in [(2, 0), (3, 2)] {
            let paused = c.event("Debugger.paused");
            let frame = at(&paused, "callFrames.0");
            assert_eq!(at(frame, "functionName"), &"next".into());
            assert_eq!(at(frame, "location.lineNumber"), &2.into());
            let id = at(frame, "callFrameId").as_str().unwrap();
            let params = format!(
                r#"{{"callFrameId":"{id}","expression":"[by, count]","returnByValue":true}}"#
            );
            let answer = c.send("Debugger.evaluateOnCallFrame", &params);
            assert_eq!(
                string(at(&answer, "result.result.value")),
                format!("[{by},{count}]")
            );
            c.post("Debugger.resume", "{}");
        }
        c.event("Runtime.executionContextDestroyed");
        c.close();
        assert_eq!(t.end(), (Some(0), "2 5\n".into()));
    }
    // An enum is more than types: no JavaScript parser reads the text, so a pause has only the
    // variables that the unit names itself. The program runs as without a client.
    let text = "enum Color { Red = 1 }\nconst own: number = 7;\nfunction f(n: number) {\n  debugger;\n  \
                return n + own + Color.Red;\n}\nprint(f(1));\n";
    let file = dir.join("enum.cts");
    std::fs::write(&file, text).unwrap();
    let t = Target::start(&["--inspect-brk=0", file.to_str().unwrap()]);
    let mut c = t.connect();
    c.start();
    c.event("Debugger.paused");
    c.post("Debugger.resume", "{}");
    let paused = c.event("Debugger.paused");
    let frame = at(&paused, "callFrames.0");
    assert_eq!(at(frame, "location.lineNumber"), &3.into());
    let id = at(frame, "callFrameId").as_str().unwrap();
    let params =
        format!(r#"{{"callFrameId":"{id}","expression":"[own, typeof n]","returnByValue":true}}"#);
    let answer = c.send("Debugger.evaluateOnCallFrame", &params);
    let value = string(at(&answer, "result.result.value"));
    assert_eq!(value, r#"[7,"undefined"]"#);
    c.post("Debugger.resume", "{}");
    c.event("Runtime.executionContextDestroyed");
    c.close();
    assert_eq!(t.end(), (Some(0), "9\n".into()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// With no client such an entry runs with no module object.
#[test]
fn an_entry_that_does_not_name_its_module() {
    let file = std::env::temp_dir().join(format!("ep9rt-inspect-alone-{}.cjs", std::process::id()));
    std::fs::write(&file, "const own = 7;\nprint(own);\n").unwrap();
    let t = Target::start(&["--inspect-brk=0", file.to_str().unwrap()]);
    let mut c = t.connect();
    c.start();
    let paused = c.event("Debugger.paused");
    let id = at(&paused, "callFrames.0.callFrameId").as_str().unwrap();
    let asked =
        "[module.id, module.loaded, require.main === module, typeof require('node:fs').statSync]";
    let params = format!(r#"{{"callFrameId":"{id}","expression":"{asked}","returnByValue":true}}"#);
    let answer = c.send("Debugger.evaluateOnCallFrame", &params);
    let value = string(at(&answer, "result.result.value"));
    assert_eq!(value, r#"[".",false,true,"function"]"#);
    c.post("Debugger.resume", "{}");
    c.event("Runtime.executionContextDestroyed");
    c.close();
    assert_eq!(t.end(), (Some(0), "7\n".into()));
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn console_calls_and_the_last_error() {
    let source = "const o = { a: 1 }; console.log('x', o, -0); console.warn('w'); \
                  console.group('g'); console.count(); console.groupEnd(); console.assert(0, 'no'); \
                  throw new TypeError('bad')";
    let t = Target::start(&["--inspect-brk=0", "-e", source]);
    let mut c = t.connect();
    c.start();
    c.event("Debugger.paused");
    c.post("Debugger.resume", "{}");
    let call = c.event("Runtime.consoleAPICalled");
    assert_eq!(at(&call, "type"), &"log".into());
    assert_eq!(at(&call, "args.0.value"), &"x".into());
    assert_eq!(at(&call, "args.1.preview.properties.0.value"), &"1".into());
    assert_eq!(at(&call, "args.2.unserializableValue"), &"-0".into());
    assert_eq!(at(&call, "stackTrace.callFrames.0.lineNumber"), &0.into());
    let mut kinds = Vec::new();
    for _ in 0..5 {
        let call = c.event("Runtime.consoleAPICalled");
        kinds.push(at(&call, "type").as_str().unwrap().to_owned());
    }
    assert_eq!(
        kinds,
        ["warning", "startGroup", "count", "endGroup", "assert"]
    );
    let thrown = c.event("Runtime.exceptionThrown");
    let text = at(&thrown, "exceptionDetails.exception.description");
    assert!(text.as_str().unwrap().starts_with("TypeError: bad"));
    c.close();
    assert_eq!(t.end().0, Some(1));
}

/// `stack` of an error is an accessor of the runtime: a client sees its text as a value, as in node. And the error of
/// an `import` of a text that does not compile has the place in front, which its stack does not have.
#[test]
fn errors_show_their_stack() {
    let bad = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/e2e/stack/files/syntax.mjs"
    );
    let source = format!("import(require('url').pathToFileURL({bad:?}).href)");
    let t = Target::start(&["--inspect-brk=0", "-e", &source]);
    let mut c = t.connect();
    c.start();
    c.event("Debugger.paused");
    let error = c.send("Runtime.evaluate", r#"{"expression":"new TypeError('p')"}"#);
    let id = string(at(&error, "result.result.objectId"));
    let params = format!(r#"{{"objectId":{id},"ownProperties":true}}"#);
    let answer = c.send("Runtime.getProperties", &params);
    let Json::Array(list) = at(&answer, "result.result") else {
        panic!("{answer:?}");
    };
    let stack = list.iter().find(|p| p.get("name") == Some(&"stack".into()));
    let stack = stack.expect("a property `stack`");
    let text = at(stack, "value.value").as_str().unwrap();
    assert!(text.starts_with("TypeError: p\n    at "), "{text}");
    assert_eq!((stack.get("get"), stack.get("set")), (None, None));
    assert_eq!(at(stack, "writable"), &true.into());
    c.post("Debugger.resume", "{}");
    let thrown = c.event("Runtime.exceptionThrown");
    let text = at(&thrown, "exceptionDetails.exception.description");
    let text = text.as_str().unwrap();
    let first = text.lines().next().unwrap();
    assert!(first.ends_with("/files/syntax.mjs:1"), "{text}");
    assert!(text.contains("\n\nSyntaxError: "), "{text}");
    c.close();
    assert_eq!(t.end().0, Some(1));
}

/// A `console` call or a new script inside of an evaluation, and an evaluation that never ends by
/// itself: the endpoint answers in order.
#[test]
fn evaluations_that_call_back() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let mut c = t.connect();
    c.enable();
    let answer = c.send(
        "Runtime.evaluate",
        r#"{"expression":"console.log(1); eval('debugger; 2'); Promise.resolve().then(() => console.log(3)); 4"}"#,
    );
    assert_eq!(at(&answer, "result.result.value"), &4.into());
    for n in [1, 3] {
        let call = c.event("Runtime.consoleAPICalled");
        assert_eq!(at(&call, "args.0.value"), &n.into());
    }
    assert_eq!(
        c.value("(() => { try { null.x } catch { return 5 } })()"),
        "5"
    );
    c.close();
}

#[test]
fn frames_that_break_the_protocol() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    for (frame, code) in [
        // Not masked; a reserved bit; text that is not UTF-8.
        (&[0x81, 1, b'a'][..], 1002u16),
        (&[0xc1, 0x81, 0, 0, 0, 0, b'a'], 1002),
        (&[0x81, 0x81, 0, 0, 0, 0, 0xff], 1007),
        // More than 16 MiB: refused at its head.
        (&[0x81, 0xff, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0], 1009),
    ] {
        let mut c = t.connect();
        c.socket.write_all(frame).unwrap();
        assert_eq!(c.read(), (8, code.to_be_bytes().to_vec()), "{frame:?}");
    }
}

#[test]
fn many_requests_in_one_write() {
    let t = Target::start(&["--inspect=0", "-e", IDLE]);
    let mut c = t.connect();
    const N: u32 = 20_000;
    let begin = Instant::now();
    let socket = c.socket.try_clone().unwrap();
    let writer = std::thread::spawn(move || {
        let mut w = Client {
            socket,
            id: 0,
            events: Vec::new(),
        };
        for _ in 0..N {
            w.post("Runtime.evaluate", r#"{"expression":"n"}"#);
        }
    });
    for id in 1..=N {
        assert_eq!(c.message().get("id"), Some(&id.into()));
    }
    writer.join().unwrap();
    assert!(begin.elapsed() < LIMIT);
}
