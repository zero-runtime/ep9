//! The hello server end to end: the test starts the binary on port 0 (it binds 127.0.0.1:0 and
//! prints the real port) and talks HTTP/1.1 to it. Every socket has a 5 s read and write
//! timeout; the start has a 10 s limit; the child is killed through its own `Child` handle (the
//! PID this test started) by a drop guard.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const ANSWER: &[u8] =
    b"HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=UTF-8\r\ncontent-length: 2\r\n\r\nHi";
const LIMIT: Duration = Duration::from_secs(5);

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start() -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9-http-hello"))
        .arg("0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start ep9-http-hello");
    let out = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(out).read_line(&mut line);
        let _ = tx.send(line);
    });
    let mut server = Server { child, port: 0 };
    let line = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("no \"listening\" line in 10 s");
    server.port = line
        .trim()
        .strip_prefix("listening ")
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("bad first line {line:?}"));
    assert_ne!(server.port, 0);
    server
}

fn connect(s: &Server) -> TcpStream {
    let c = TcpStream::connect(("127.0.0.1", s.port)).expect("connect");
    c.set_read_timeout(Some(LIMIT)).unwrap();
    c.set_write_timeout(Some(LIMIT)).unwrap();
    c
}

fn read_answers(c: &mut TcpStream, n: usize) {
    let mut got = vec![0u8; ANSWER.len() * n];
    c.read_exact(&mut got).expect("read the answers");
    assert_eq!(got, ANSWER.repeat(n));
}

const GET: &[u8] = b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";

#[test]
fn keep_alive_three_gets() {
    let s = start();
    let mut c = connect(&s);
    for _ in 0..3 {
        c.write_all(GET).unwrap();
        read_answers(&mut c, 1);
    }
}

#[test]
fn two_pipelined_gets_in_one_write() {
    let s = start();
    let mut c = connect(&s);
    c.write_all(&[GET, b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"].concat())
        .unwrap();
    read_answers(&mut c, 2);
}

#[test]
fn one_get_in_two_writes() {
    let s = start();
    let mut c = connect(&s);
    c.set_nodelay(true).unwrap();
    c.write_all(&GET[..9]).unwrap();
    c.flush().unwrap();
    thread::sleep(Duration::from_millis(50));
    c.write_all(&GET[9..]).unwrap();
    read_answers(&mut c, 1);
}

#[test]
fn post_with_body_then_get() {
    let s = start();
    let mut c = connect(&s);
    c.write_all(b"POST /json HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 17\r\n\r\n{\"hello\":\"world\"}")
        .unwrap();
    read_answers(&mut c, 1);
    c.write_all(GET).unwrap();
    read_answers(&mut c, 1);
}

#[test]
fn connection_close_ends_the_connection() {
    let s = start();
    let mut c = connect(&s);
    c.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut all = Vec::new();
    c.read_to_end(&mut all).expect("read to the end");
    assert_eq!(all, ANSWER);
}
