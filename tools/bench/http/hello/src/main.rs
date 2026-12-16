#![forbid(unsafe_code)]
//! `ep9-http-hello`: the hello server of the HTTP bench kit (R40 W4-1, 3.7). N0 runs it on 1 core
//! (`n0.mjs headroom`): if oha cannot drive it to 2 times the best node number, the load tool is
//! the limit, not the server under test.
//!
//! ```text
//!  ep9-http-hello <port>        bind 127.0.0.1:<port> (0 = any free port), print "listening <port>"
//!  a current-thread tokio runtime; one task per connection:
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
use std::process::ExitCode;

use tokio::net::{TcpListener, TcpStream};

const ANSWER: &[u8] =
    b"HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=UTF-8\r\ncontent-length: 2\r\n\r\nHi";
const BUF: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let port = match args.as_slice() {
        [_, p] => p.parse::<u16>().ok(),
        _ => None,
    };
    let Some(port) = port else {
        eprintln!("usage: ep9-http-hello <port>   (0 = any free port)");
        return ExitCode::from(2);
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("ep9-http-hello: runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match rt.block_on(serve(port)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ep9-http-hello: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(port: u16) -> io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let real = listener.local_addr()?.port();
    let mut out = io::stdout().lock();
    writeln!(out, "listening {real}")?;
    out.flush()?;
    drop(out);
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                // A failed nodelay is not fatal: the answers are still right.
                let _ = stream.set_nodelay(true);
                tokio::spawn(conn(stream));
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
    use super::*;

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
