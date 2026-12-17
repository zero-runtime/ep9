#![forbid(unsafe_code)]
//! `ep9-http-hello`: the hello server of the HTTP bench kit (R40 W4-1, 3.7). N0 uses it 2 times:
//! - `n0.mjs kfloor`: 1 runtime on 1 core. This core is full before the load tool is, so the run
//!   gives only the server part of one request (k_floor of cp0).
//! - `n0.mjs capacity`: `--workers=<n>` on n cores. The server has more CPU than the load tool
//!   needs, so the run shows the limit of the tool: it must reach 2 times the best server number.
//!
//! ```text
//!  ep9-http-hello [--workers=<n>] <port>
//!      bind 127.0.0.1:<port> (0 = any free port), print "listening <port>"; n = 2 to 64
//!  no --workers: one current-thread tokio runtime accepts and answers
//!  --workers=<n>: the main thread accepts and gives connection i to worker i % n (round robin:
//!  each worker has the same count of connections, or one more):
//!    accept ─┬─► worker 0: thread "hello-0", its own current-thread runtime
//!            ├─► worker 1: thread "hello-1", its own current-thread runtime
//!            └─► ...
//!  one task per connection:
//!    readable() + try_read into a 16 KiB buffer ─► httparse (64 headers) ─► each complete request:
//!    skip its Content-Length body, add one answer ─► one try_write loop per read batch
//!  every request (any method or path, /health too) gets the same answer:
//!    HTTP/1.1 200 OK, content-type: text/plain; charset=UTF-8, content-length: 2, body "Hi"
//!  keep-alive; pipelined requests are answered in order; "Connection: close" or HTTP/1.0: the
//!  connection ends after the answers of that batch; a bad request, a chunked body or a full
//!  buffer: the connection ends
//! ```
//!
//! The answer has the status, Content-Type and body of node's HR1 answer (n0.mjs checks them).

use std::io::{self, Write as _};
use std::ops::RangeInclusive;
use std::process::ExitCode;

use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::{Builder, Handle};

const ANSWER: &[u8] =
    b"HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=UTF-8\r\ncontent-length: 2\r\n\r\nHi";
const BUF: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
const WORKERS: RangeInclusive<usize> = 2..=64;

/// The command line (without the program name): the worker count (0 = no `--workers`) and the
/// port; `None` = a usage error.
fn parse_args(args: &[String]) -> Option<(usize, u16)> {
    let (n, port) = match args {
        [port] => (0, port),
        [w, port] => {
            let n = w.strip_prefix("--workers=")?.parse::<usize>().ok()?;
            if !WORKERS.contains(&n) {
                return None;
            }
            (n, port)
        }
        _ => return None,
    };
    Some((n, port.parse().ok()?))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((n, port)) = parse_args(&args) else {
        eprintln!(
            "usage: ep9-http-hello [--workers=<n>] <port>   (n = 2 to 64; port 0 = any free port)"
        );
        return ExitCode::from(2);
    };
    let rt = match Builder::new_current_thread().enable_io().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("ep9-http-hello: runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let workers = match workers(n) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("ep9-http-hello: workers: {e}");
            return ExitCode::FAILURE;
        }
    };
    match rt.block_on(serve(port, workers)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ep9-http-hello: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Starts `n` workers: thread `hello-<i>` owns one current-thread runtime and runs it until the
/// process ends. Returns a handle to each runtime (none for n = 0).
fn workers(n: usize) -> io::Result<Vec<Handle>> {
    (0..n)
        .map(|i| {
            let rt = Builder::new_current_thread().enable_io().build()?;
            let handle = rt.handle().clone();
            std::thread::Builder::new()
                .name(format!("hello-{i}"))
                .spawn(move || rt.block_on(std::future::pending::<()>()))?;
            Ok(handle)
        })
        .collect()
}

/// The worker of the next connection (round robin over `n`); `i` is the state.
fn next_worker(i: &mut usize, n: usize) -> usize {
    let w = *i % n;
    *i = (w + 1) % n;
    w
}

/// Accepts for ever. No workers: each connection is a task of this runtime.
async fn serve(port: u16, workers: Vec<Handle>) -> io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let real = listener.local_addr()?.port();
    let mut out = io::stdout().lock();
    writeln!(out, "listening {real}")?;
    out.flush()?;
    drop(out);
    let mut next = 0usize;
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                // A failed nodelay is not fatal: the answers are still right.
                let _ = stream.set_nodelay(true);
                if workers.is_empty() {
                    tokio::spawn(conn(stream));
                    continue;
                }
                // The socket leaves this runtime's I/O driver and joins the worker's: from_std
                // must run inside the worker's runtime.
                let stream = match stream.into_std() {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("ep9-http-hello: into_std: {e}");
                        continue;
                    }
                };
                workers[next_worker(&mut next, workers.len())].spawn(async move {
                    match TcpStream::from_std(stream) {
                        Ok(s) => conn(s).await,
                        Err(e) => eprintln!("ep9-http-hello: from_std: {e}"),
                    }
                });
            }
            Err(e) => eprintln!("ep9-http-hello: accept: {e}"),
        }
    }
}

/// What one parse pass over the buffer found.
struct Batch {
    /// Bytes of the buffer that are done (requests and skipped body bytes).
    used: usize,
    /// Answers to write.
    answers: usize,
    /// End the connection after the answers.
    close: bool,
}

/// Parses the complete requests in `buf`; `skip` is the count of body bytes still to drop.
fn parse_batch(buf: &[u8], skip: &mut usize) -> Batch {
    let mut b = Batch {
        used: 0,
        answers: 0,
        close: false,
    };
    loop {
        if *skip > 0 {
            let d = (*skip).min(buf.len() - b.used);
            b.used += d;
            *skip -= d;
            if *skip > 0 {
                return b;
            }
        }
        if b.used == buf.len() || b.close {
            return b;
        }
        let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut req = httparse::Request::new(&mut headers);
        match req.parse(&buf[b.used..]) {
            Ok(httparse::Status::Complete(n)) => {
                let mut body = 0usize;
                if req.version == Some(0) {
                    b.close = true;
                }
                for h in req.headers.iter() {
                    if h.name.eq_ignore_ascii_case("content-length") {
                        match std::str::from_utf8(h.value)
                            .ok()
                            .and_then(|v| v.trim().parse::<usize>().ok())
                        {
                            Some(v) => body = v,
                            None => {
                                b.close = true;
                                return b;
                            }
                        }
                    } else if h.name.eq_ignore_ascii_case("transfer-encoding") {
                        // No chunked request bodies here: end the connection.
                        b.close = true;
                        return b;
                    } else if h.name.eq_ignore_ascii_case("connection")
                        && h.value
                            .split(|&c| c == b',')
                            .any(|t| t.trim_ascii().eq_ignore_ascii_case(b"close"))
                    {
                        b.close = true;
                    }
                }
                b.used += n;
                b.answers += 1;
                *skip = body;
            }
            Ok(httparse::Status::Partial) => return b,
            Err(_) => {
                b.close = true;
                return b;
            }
        }
    }
}

async fn conn(stream: TcpStream) {
    let mut buf = vec![0u8; BUF];
    let mut len = 0usize;
    let mut skip = 0usize;
    let mut out: Vec<u8> = Vec::with_capacity(ANSWER.len() * 16);
    loop {
        if stream.readable().await.is_err() {
            return;
        }
        match stream.try_read(&mut buf[len..]) {
            Ok(0) => return,
            Ok(n) => len += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(_) => return,
        }
        let b = parse_batch(&buf[..len], &mut skip);
        buf.copy_within(b.used..len, 0);
        len -= b.used;
        for _ in 0..b.answers {
            out.extend_from_slice(ANSWER);
        }
        if !out.is_empty() {
            if write_all(&stream, &out).await.is_err() {
                return;
            }
            out.clear();
        }
        if b.close || len == BUF {
            return;
        }
    }
}

async fn write_all(stream: &TcpStream, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        stream.writable().await?;
        match stream.try_write(data) {
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn next_worker_is_even() {
        // 100 connections (the -c of N0) on 6 workers; from any state the counts are 17 or 16.
        for start in [0usize, 4, 5] {
            let mut i = start;
            let mut counts = [0usize; 6];
            for k in 0..100 {
                let w = next_worker(&mut i, 6);
                assert_eq!(w, (start + k) % 6);
                counts[w] += 1;
            }
            if start == 0 {
                assert_eq!(counts, [17, 17, 17, 17, 16, 16]);
            }
            counts.sort_unstable();
            assert_eq!(counts, [16, 16, 17, 17, 17, 17], "start {start}");
        }
    }

    #[test]
    fn each_worker_has_its_own_thread() {
        let hs = workers(3).expect("3 workers");
        assert_eq!(hs.len(), 3);
        let (tx, rx) = mpsc::channel();
        for h in &hs {
            let tx = tx.clone();
            h.spawn(async move {
                let _ = tx.send(std::thread::current().name().map(str::to_owned));
            });
        }
        let mut names: Vec<String> = (0..3)
            .map(|_| {
                rx.recv_timeout(Duration::from_secs(10))
                    .expect("a worker did not run its task in 10 s")
                    .expect("a thread name")
            })
            .collect();
        names.sort();
        assert_eq!(names, ["hello-0", "hello-1", "hello-2"]);
        assert!(workers(0).expect("no workers").is_empty());
    }

    #[test]
    fn command_line_forms() {
        let p = |args: &[&str]| parse_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(p(&["3100"]), Some((0, 3100)));
        assert_eq!(p(&["--workers=2", "0"]), Some((2, 0)));
        assert_eq!(p(&["--workers=64", "0"]), Some((64, 0)));
        for bad in [
            &[][..],
            &["x"],
            &["0", "0"],
            &["--workers=3"],
            &["--workers=0", "0"],
            &["--workers=1", "0"],
            &["--workers=65", "0"],
            &["--workers=x", "0"],
            &["--workers", "3", "0"],
            &["0", "--workers=3"],
        ] {
            assert_eq!(p(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn batch_forms() {
        let mut skip = 0;
        let b = parse_batch(
            b"GET / HTTP/1.1\r\nHost: a\r\n\r\nGET /x HTTP/1.1\r\n\r\n",
            &mut skip,
        );
        assert_eq!((b.answers, b.close, skip), (2, false, 0));
        let b = parse_batch(b"GET / HTTP/1.1\r\nHo", &mut skip);
        assert_eq!((b.used, b.answers), (0, 0));
        let r = b"POST /json HTTP/1.1\r\nContent-Length: 17\r\n\r\n{\"hel";
        let b = parse_batch(r, &mut skip);
        assert_eq!((b.used, b.answers, skip), (r.len(), 1, 12));
        let b = parse_batch(b"lo\":\"world\"}GET / HTTP/1.1\r\n\r\n", &mut skip);
        assert_eq!((b.answers, skip), (1, 0));
        let b = parse_batch(
            b"GET / HTTP/1.1\r\nConnection: Close\r\n\r\nGET / HTTP/1.1\r\n\r\n",
            &mut skip,
        );
        assert_eq!((b.answers, b.close), (1, true));
        let b = parse_batch(b"GET / HTTP/1.0\r\n\r\n", &mut skip);
        assert_eq!((b.answers, b.close), (1, true));
        let b = parse_batch(
            b"GET / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            &mut skip,
        );
        assert_eq!((b.answers, b.close), (0, true));
        let b = parse_batch(b"\x01\x02 bad\r\n\r\n", &mut skip);
        assert!(b.close);
    }
}
