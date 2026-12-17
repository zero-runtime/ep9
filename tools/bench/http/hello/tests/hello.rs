//! The hello server end to end: the test starts the binary on port 0 (it binds 127.0.0.1:0 and
//! prints the real port) and talks HTTP/1.1 to it. Every socket has a 5 s read and write
//! timeout; the start and the usage exits have a 10 s limit; the child is killed through its own
//! `Child` handle (the PID this test started) by a drop guard.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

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
    start_with(&[])
}

/// Starts the server with `opts` before the port.
fn start_with(opts: &[&str]) -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9-http-hello"))
        .args(opts)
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

#[test]
fn workers_answer_seven_open_connections() {
    let s = start_with(&["--workers=3"]);
    let mut cs: Vec<TcpStream> = (0..7).map(|_| connect(&s)).collect();
    for _ in 0..3 {
        for c in &mut cs {
            c.write_all(GET).unwrap();
            read_answers(c, 1);
        }
    }
    // All 7 at once: every request is out before the first answer is read.
    for c in &mut cs {
        c.write_all(GET).unwrap();
    }
    for c in &mut cs {
        read_answers(c, 1);
    }
}

/// The context switches of each thread `hello-0` to `hello-<n-1>` of process `pid` (Linux). A
/// worker parks between 2 requests, so its count grows by about 1 for each request it answers; a
/// worker with no request stays parked.
#[cfg(target_os = "linux")]
fn worker_switches(pid: u32, n: usize) -> Vec<u64> {
    let mut found = vec![None; n];
    for task in std::fs::read_dir(format!("/proc/{pid}/task")).expect("the tasks of the server") {
        let dir = task.expect("a task").path();
        let name = std::fs::read_to_string(dir.join("comm")).expect("comm");
        let Some(i) = name
            .trim()
            .strip_prefix("hello-")
            .and_then(|i| i.parse::<usize>().ok())
        else {
            continue;
        };
        let status = std::fs::read_to_string(dir.join("status")).expect("status");
        let sum = status
            .lines()
            .filter_map(|l| l.split_once("ctxt_switches:"))
            .map(|(_, v)| v.trim().parse::<u64>().expect("a count"))
            .sum();
        found[i] = Some(sum);
    }
    found
        .into_iter()
        .enumerate()
        .map(|(i, c)| c.unwrap_or_else(|| panic!("no thread hello-{i}")))
        .collect()
}

/// The capacity run of N0 is right only when every worker has its part of the connections. The
/// answers do not show which worker wrote them, so this test reads the work of each thread.
#[cfg(target_os = "linux")]
#[test]
fn connection_i_is_on_worker_i_mod_n() {
    const N: usize = 3;
    const REQUESTS: usize = 20;
    let s = start_with(&["--workers=3"]);
    let mut cs: Vec<TcpStream> = (0..7).map(|_| connect(&s)).collect();
    // One answer on each connection: from here on no worker has a new connection to take.
    for c in &mut cs {
        c.write_all(GET).unwrap();
        read_answers(c, 1);
    }
    let mut owners = Vec::new();
    for (i, c) in cs.iter_mut().enumerate() {
        let before = worker_switches(s.child.id(), N);
        for _ in 0..REQUESTS {
            c.write_all(GET).unwrap();
            read_answers(c, 1);
            // The worker parks in this time.
            thread::sleep(Duration::from_millis(1));
        }
        let after = worker_switches(s.child.id(), N);
        let grew: Vec<u64> = after.iter().zip(&before).map(|(a, b)| a - b).collect();
        let busy: Vec<usize> = (0..N).filter(|&w| grew[w] >= REQUESTS as u64 / 2).collect();
        assert_eq!(
            busy.len(),
            1,
            "connection {i}: 1 worker must answer, switches {grew:?}"
        );
        owners.push(busy[0]);
    }
    assert_eq!(owners, [0, 1, 2, 0, 1, 2, 0]);
}

#[test]
fn workers_close_and_post() {
    let s = start_with(&["--workers=2"]);
    // 2 connections of each form, so each form runs on both workers.
    for _ in 0..2 {
        let mut c = connect(&s);
        c.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut all = Vec::new();
        c.read_to_end(&mut all).expect("read to the end");
        assert_eq!(all, ANSWER);
    }
    for _ in 0..2 {
        let mut c = connect(&s);
        c.write_all(b"POST /json HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: 17\r\n\r\n{\"hello\":\"world\"}")
            .unwrap();
        read_answers(&mut c, 1);
        c.write_all(GET).unwrap();
        read_answers(&mut c, 1);
    }
}

#[test]
fn usage_errors_exit_2() {
    for args in [
        &["--workers=0", "0"][..],
        &["--workers=1", "0"],
        &["--workers=65", "0"],
        &["--workers=x", "0"],
        &["--workers=3"],
        &["0", "0"],
        &[],
    ] {
        let child = Command::new(env!("CARGO_BIN_EXE_ep9-http-hello"))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start ep9-http-hello");
        // The drop guard kills a child that serves in place of the usage exit.
        let mut s = Server { child, port: 0 };
        let end = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(st) = s.child.try_wait().expect("try_wait") {
                break st;
            }
            assert!(Instant::now() < end, "{args:?}: no exit in 10 s");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(2), "{args:?}");
    }
}
