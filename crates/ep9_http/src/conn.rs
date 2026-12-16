//! One connection: the `Conn` state machine, its events and the head it reports.

use crate::chunked::{Chunked, Step};
use crate::framing::framing;
use crate::head::{LineScan, Scan, parse_head};
use crate::limits::Limits;
use core::ops::Range;

/// A range of bytes of the current message of a [`Conn`], from its first byte: read it with
/// [`Conn::bytes`]. A span is valid from the event that gives it until the next
/// [`Conn::release`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    /// The first byte.
    pub start: u32,
    /// One past the last byte.
    pub end: u32,
}

impl Span {
    /// The number of bytes.
    #[must_use]
    pub fn len(self) -> usize {
        self.end.saturating_sub(self.start) as usize
    }

    /// No bytes.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.end <= self.start
    }

    /// The span as a `usize` range.
    pub(crate) fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }

    /// The span of `range` (callers keep every offset of one message inside `u32`: the limit
    /// clamps of [`Limits::clamped`]).
    fn of(range: Range<usize>) -> Span {
        Span {
            start: u32::try_from(range.start).unwrap_or(u32::MAX),
            end: u32::try_from(range.end).unwrap_or(u32::MAX),
        }
    }
}

/// The request method. Case-sensitive: `get` is [`Method::Other`]. `CONNECT` is refused (F21),
/// so it has no value here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    /// `GET`.
    Get,
    /// `HEAD`.
    Head,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `DELETE`.
    Delete,
    /// `OPTIONS`.
    Options,
    /// `PATCH`.
    Patch,
    /// `TRACE`.
    Trace,
    /// Any other token: read it through [`Head::method_span`].
    Other,
}

/// The HTTP version of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Version {
    /// HTTP/1.0: answer and close.
    Http10,
    /// HTTP/1.1.
    Http11,
}

/// How the body of a request is framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BodyKind {
    /// No body.
    None,
    /// `Content-Length: n` (at most `max_body`).
    Length(u64),
    /// `Transfer-Encoding: chunked`; the `Conn` de-chunks it.
    Chunked,
}

/// A refusal: answer with [`crate::reject_bytes`] and close the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reject {
    /// 400 Bad Request.
    BadRequest,
    /// 413 Payload Too Large.
    PayloadTooLarge,
    /// 431 Request Header Fields Too Large.
    HeaderTooLarge,
    /// 505 HTTP Version Not Supported.
    VersionNotSupported,
}

impl Reject {
    /// The status code: 400, 413, 431 or 505.
    #[must_use]
    pub fn code(self) -> u16 {
        match self {
            Reject::BadRequest => 400,
            Reject::PayloadTooLarge => 413,
            Reject::HeaderTooLarge => 431,
            Reject::VersionNotSupported => 505,
        }
    }
}

/// Where a [`Conn`] is, for the 2 timers of the IO layer (R40 section 3.2: a header read timer
/// and an idle timer; the `Conn` has no clock).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Between messages, with no byte of the next one: the idle timer.
    Idle,
    /// Some bytes of a head: the header read timer.
    Head,
    /// Reading a body.
    Body,
    /// A message waits for its answer ([`Conn::release`]).
    Answer,
    /// Closed: refused, or the last answer had `close`.
    Done,
}

/// The head of one request. Every span points into the buffer of the [`Conn`] and is valid
/// until [`Conn::release`]. No allocation, no borrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Head {
    /// The method.
    pub method: Method,
    /// The method token (for [`Method::Other`]).
    pub method_span: Span,
    /// The request target, as sent (opaque: no URL parse here).
    pub target: Span,
    /// HTTP/1.0 or HTTP/1.1.
    pub version: Version,
    /// The number of header lines: read them with [`Conn::header`].
    pub header_count: usize,
    /// How the body is framed. `Length` and `Chunked` are followed by exactly one
    /// [`Event::Body`].
    pub body: BodyKind,
    /// The connection stays open after the answer: HTTP/1.1 and no `close` token in any
    /// `Connection` field. Always false for HTTP/1.0.
    pub keep_alive: bool,
    /// HTTP/1.1 with one `Expect: 100-continue` field: write [`crate::write_continue`] before
    /// the body comes.
    pub expect_continue: bool,
    /// The whole head, from the first byte of the message (leading empty lines too) to the end
    /// of its empty line.
    pub raw: Span,
}

/// What a [`Conn`] says after a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// Wait for more bytes, then call [`Conn::feed`].
    NeedMore,
    /// A head. Call [`Conn::next`] again: then the body, or `Busy`.
    Head(Head),
    /// The whole body of the last head (the `Content-Length` bytes, or the de-chunked data),
    /// contiguous in the buffer. Call [`Conn::next`] again: `Busy`.
    Body(Span),
    /// A message waits for its answer: call [`Conn::release`] when the bytes of the request
    /// are no longer needed (for example, when its answer is in the out buffer: the answers to
    /// N pipelined requests can then go out with 1 write). The next pipelined request parses
    /// only then.
    Busy,
    /// Refused: write [`crate::reject_bytes`] and close. Every later call returns it again.
    Reject(Reject),
    /// The last answer had `close` (or the request was HTTP/1.0): close. Later bytes are
    /// ignored.
    Close,
}

/// The state of a [`Conn`].
#[derive(Clone, Copy, Debug)]
enum St {
    /// Reading a head.
    ReadHead,
    /// Reading a `Content-Length` body: it ends at this buffer index.
    ReadLength { end: usize },
    /// Reading a chunked body.
    ReadChunked,
    /// The message waits for `release()`.
    Answer,
    /// Refused (sticky).
    Rejected(Reject),
    /// Closed after an answer with `close`.
    Done,
}

/// One HTTP/1.1 connection with no IO: bytes in ([`Conn::feed`]), events out.
///
/// The buffer holds released bytes that have not left yet, then the bytes of the current
/// message from its first byte (buffer index `start`; spans count from there), then the bytes
/// that came after it. [`Conn::release`] drops the answered message and moves no bytes: the
/// released bytes leave at a later `feed`, once they are at least half of the buffer, so K
/// pipelined messages in one read cost O(K + bytes), not K times the rest of the buffer. After a
/// body that grew the buffer past 2 x `max_head`, `release` gives that memory back. The buffer
/// and the 100 header slots are allocated in [`Conn::new`].
#[derive(Debug)]
pub struct Conn {
    limits: Limits,
    buf: Vec<u8>,
    /// The buffer index of the first byte of the current message: spans, the head scan, the
    /// chunk parser and `msg_end` count from here.
    start: usize,
    st: St,
    scan: LineScan,
    headers: Vec<(Span, Span)>,
    head: Option<Head>,
    /// The buffer bytes of the current message (head and body) once it is read.
    msg_end: usize,
    chunked: Chunked,
    /// Stream bytes dropped by `release()` and by the de-chunking of earlier messages.
    released: u64,
}

impl Conn {
    /// A new connection with `limits` (each field kept in its range: [`Limits::clamped`]).
    #[must_use]
    pub fn new(limits: Limits) -> Conn {
        let limits = limits.clamped();
        Conn {
            limits,
            buf: Vec::with_capacity(limits.max_head),
            start: 0,
            st: St::ReadHead,
            scan: LineScan::head(),
            headers: Vec::with_capacity(Limits::MAX_HEADERS),
            head: None,
            msg_end: 0,
            chunked: Chunked::new(0),
            released: 0,
        }
    }

    /// The limits in force (after the clamps).
    #[must_use]
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Appends `data` to the buffer, then returns [`Conn::next`]. After a `Reject` or a
    /// `Close` the bytes are dropped.
    pub fn feed(&mut self, data: &[u8]) -> Event {
        if !matches!(self.st, St::Rejected(_) | St::Done) {
            // The released bytes leave only when they are at least half of the buffer: the
            // bytes that move are at most the bytes released since the last move.
            if self.start > 0 && self.start >= self.buf.len().saturating_sub(self.start) {
                self.compact();
            }
            self.buf.extend_from_slice(data);
        }
        self.next()
    }

    /// The next event from the bytes in the buffer.
    #[allow(
        clippy::should_implement_trait,
        reason = "not an iterator: it never ends, and NeedMore is not the end"
    )]
    pub fn next(&mut self) -> Event {
        match self.st {
            St::ReadHead => self.read_head(),
            St::ReadLength { end } => {
                if self.buf.len().saturating_sub(self.start) < end {
                    return Event::NeedMore;
                }
                self.body_done(end, end)
            }
            St::ReadChunked => match self.chunked.step(&mut self.buf, self.start, &self.limits) {
                Step::More => Event::NeedMore,
                Step::Reject(r) => self.reject(r),
                Step::Done => self.body_done(self.chunked.body_end(), self.chunked.end()),
            },
            St::Answer => Event::Busy,
            St::Rejected(r) => Event::Reject(r),
            St::Done => Event::Close,
        }
    }

    /// Drops the answered message (after `Busy`): its head, its body and the framing bytes. A
    /// keep-alive message lets the next request parse; else the `Conn` is closed (`Close`) and
    /// its buffer freed. In any other state it does nothing.
    pub fn release(&mut self) {
        if !matches!(self.st, St::Answer) {
            return;
        }
        let end = self.msg_end.min(self.buf.len().saturating_sub(self.start));
        self.start += end;
        self.released += end as u64 + self.chunked.dropped();
        let keep_alive = self.head.is_some_and(|h| h.keep_alive);
        self.head = None;
        self.headers.clear();
        self.msg_end = 0;
        self.chunked = Chunked::new(0);
        self.scan = LineScan::head();
        if keep_alive {
            self.st = St::ReadHead;
            // A large body grew the buffer: give the memory back once the rest fits `max_head`,
            // so a kept connection does not hold its peak size.
            let max = self.limits.max_head;
            let rest = self.buf.len().saturating_sub(self.start);
            if self.buf.capacity() > 2 * max && rest <= max {
                self.compact();
                self.buf.shrink_to(max);
            }
        } else {
            self.st = St::Done;
            self.free();
        }
    }

    /// The bytes of `span` of the current message (empty if the span is not in the buffer).
    #[must_use]
    pub fn bytes(&self, span: Span) -> &[u8] {
        self.msg().get(span.range()).unwrap_or_default()
    }

    /// Header line `i` of the current head: (name, value), the value without its leading and
    /// trailing SP and HTAB. `None` past the last line or when no head is current.
    #[must_use]
    pub fn header(&self, i: usize) -> Option<(&[u8], &[u8])> {
        let &(name, value) = self.headers.get(i)?;
        Some((self.bytes(name), self.bytes(value)))
    }

    /// The IO layer may read more bytes: false while a message waits for its answer, and after
    /// a `Reject` or a `Close`.
    #[must_use]
    pub fn wants_read(&self) -> bool {
        matches!(
            self.st,
            St::ReadHead | St::ReadLength { .. } | St::ReadChunked
        )
    }

    /// Where the `Conn` is, for the timers of the IO layer.
    #[must_use]
    pub fn phase(&self) -> Phase {
        match self.st {
            St::ReadHead if self.msg().is_empty() => Phase::Idle,
            St::ReadHead => Phase::Head,
            St::ReadLength { .. } | St::ReadChunked => Phase::Body,
            St::Answer => Phase::Answer,
            St::Rejected(_) | St::Done => Phase::Done,
        }
    }

    /// The number of stream bytes that `release()` dropped so far: the first byte of the
    /// current message (span offset 0) is this stream offset until the next `release()` (the
    /// audit of the tests needs it).
    #[must_use]
    pub fn released_total(&self) -> u64 {
        self.released
    }

    /// The bytes of the current message and the bytes after it.
    fn msg(&self) -> &[u8] {
        self.buf.get(self.start..).unwrap_or_default()
    }

    /// Moves the bytes from `start` to buffer index 0.
    fn compact(&mut self) {
        let start = self.start.min(self.buf.len());
        self.buf.drain(..start);
        self.start = 0;
    }

    /// Frees the buffer of a refused or closed `Conn` (it reads no more bytes).
    fn free(&mut self) {
        self.buf = Vec::new();
        self.start = 0;
    }

    fn reject(&mut self, r: Reject) -> Event {
        self.st = St::Rejected(r);
        self.head = None;
        self.headers.clear();
        self.free();
        Event::Reject(r)
    }

    /// The body ends at `body_end` and the message at `msg_end` (both from `start`; a chunked
    /// message ends after its framing).
    fn body_done(&mut self, body_end: usize, msg_end: usize) -> Event {
        let body_start = self.head.map_or(0, |h| h.raw.end as usize);
        self.msg_end = msg_end;
        self.st = St::Answer;
        Event::Body(Span::of(body_start..body_end))
    }

    fn read_head(&mut self) -> Event {
        let msg = self.buf.get(self.start..).unwrap_or_default();
        let n = match self
            .scan
            .scan(msg, self.limits.max_head, Reject::HeaderTooLarge)
        {
            Scan::More => return Event::NeedMore,
            Scan::Reject(r) => return self.reject(r),
            Scan::End(n) => n,
        };
        let head = msg.get(..n).unwrap_or_default();
        let parts = match parse_head(head, &self.limits, &mut self.headers) {
            Ok(p) => p,
            Err(r) => return self.reject(r),
        };
        let f = match framing(
            head,
            parts.method,
            parts.version,
            &self.headers,
            &self.limits,
        ) {
            Ok(f) => f,
            Err(r) => return self.reject(r),
        };
        let head = Head {
            method: f.method,
            method_span: parts.method,
            target: parts.target,
            version: parts.version,
            header_count: self.headers.len(),
            body: f.body,
            keep_alive: f.keep_alive,
            expect_continue: f.expect_continue,
            raw: Span::of(0..n),
        };
        self.head = Some(head);
        self.st = match f.body {
            BodyKind::None => {
                self.msg_end = n;
                St::Answer
            }
            // n <= max_head and len <= max_body (clamped): the sum fits.
            BodyKind::Length(len) => St::ReadLength {
                end: n + usize::try_from(len).unwrap_or(usize::MAX - n),
            },
            BodyKind::Chunked => {
                self.chunked = Chunked::new(n);
                St::ReadChunked
            }
        };
        Event::Head(head)
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn host_off() -> Limits {
        Limits {
            require_host: false,
            ..Limits::default()
        }
    }

    #[test]
    fn a_get_then_busy_then_the_next() {
        let mut c = Conn::new(Limits::default());
        assert_eq!(c.phase(), Phase::Idle);
        let Event::Head(h) =
            c.feed(b"GET /a HTTP/1.1\r\nHost: x\r\n\r\nGET /b HTTP/1.1\r\nHost: y\r\n\r\n")
        else {
            panic!("no head");
        };
        assert_eq!(c.bytes(h.target), b"/a");
        assert_eq!(c.header(0), Some((&b"Host"[..], &b"x"[..])));
        assert_eq!(c.header(1), None);
        assert!(h.keep_alive);
        assert_eq!(c.next(), Event::Busy);
        assert_eq!(c.next(), Event::Busy);
        assert!(!c.wants_read());
        assert_eq!(c.phase(), Phase::Answer);
        c.release();
        assert_eq!(c.released_total(), 28);
        let Event::Head(h) = c.next() else {
            panic!("no second head")
        };
        assert_eq!(c.bytes(h.target), b"/b");
        assert_eq!(c.header(0), Some((&b"Host"[..], &b"y"[..])));
        c.release();
        assert_eq!(c.next(), Event::NeedMore);
        assert_eq!(c.phase(), Phase::Idle);
        assert_eq!(c.released_total(), 56);
    }

    #[test]
    fn a_length_body_comes_whole() {
        let mut c = Conn::new(Limits::default());
        let Event::Head(h) = c.feed(b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhel")
        else {
            panic!("no head");
        };
        assert_eq!(h.body, BodyKind::Length(5));
        assert_eq!(c.next(), Event::NeedMore);
        assert_eq!(c.phase(), Phase::Body);
        let Event::Body(b) = c.feed(b"loGET") else {
            panic!("no body")
        };
        assert_eq!(c.bytes(b), b"hello");
        assert_eq!(c.next(), Event::Busy);
        c.release();
        assert_eq!(c.next(), Event::NeedMore);
        assert_eq!(c.phase(), Phase::Head);
    }

    #[test]
    fn close_and_http10_end_the_connection() {
        for input in [
            &b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\nGET / HTTP/1.1\r\n"[..],
            b"GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\nGET / HTTP/1.1\r\n",
        ] {
            let mut c = Conn::new(Limits::default());
            let Event::Head(h) = c.feed(input) else {
                panic!("no head")
            };
            assert!(!h.keep_alive);
            assert_eq!(c.next(), Event::Busy);
            c.release();
            assert_eq!(c.next(), Event::Close);
            assert_eq!(c.feed(b"GET / HTTP/1.1\r\n\r\n"), Event::Close);
            assert_eq!(c.phase(), Phase::Done);
            assert!(!c.wants_read());
        }
    }

    #[test]
    fn a_reject_is_sticky() {
        let mut c = Conn::new(Limits::default());
        assert_eq!(
            c.feed(b"GET / HTTP/1.1\n"),
            Event::Reject(Reject::BadRequest)
        );
        assert_eq!(c.next(), Event::Reject(Reject::BadRequest));
        assert_eq!(
            c.feed(b"GET / HTTP/1.1\r\n\r\n"),
            Event::Reject(Reject::BadRequest)
        );
        c.release();
        assert_eq!(c.next(), Event::Reject(Reject::BadRequest));
        assert_eq!(c.phase(), Phase::Done);
    }

    #[test]
    fn the_rules_reach_the_conn() {
        for (input, want) in [
            (&b"GET / HTTP/1.1\r\n\r\n"[..], Reject::BadRequest),
            (
                b"CONNECT a:1 HTTP/1.1\r\nHost: a\r\n\r\n",
                Reject::BadRequest,
            ),
            (b"GET / HTTP/2.0\r\n\r\n", Reject::VersionNotSupported),
            (
                b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1048577\r\n\r\n",
                Reject::PayloadTooLarge,
            ),
        ] {
            assert_eq!(
                Conn::new(Limits::default()).feed(input),
                Event::Reject(want)
            );
        }
        let mut long = b"GET / HTTP/1.1\r\nX: ".to_vec();
        long.resize(16_385, b'a');
        assert_eq!(
            Conn::new(host_off()).feed(&long),
            Event::Reject(Reject::HeaderTooLarge)
        );
    }

    #[test]
    fn the_limits_are_clamped() {
        let c = Conn::new(Limits {
            max_head: 1,
            max_headers: 1000,
            max_body: u64::MAX,
            require_host: true,
        });
        assert_eq!(c.limits().max_head, Limits::MIN_HEAD);
        assert_eq!(c.limits().max_headers, Limits::MAX_HEADERS);
        assert_eq!(c.limits().max_body, Limits::MAX_BODY);
        let c = Conn::new(Limits {
            max_headers: 0,
            ..Limits::default()
        });
        assert_eq!(c.limits().max_headers, 1);
    }

    /// After a 1 MiB body (Content-Length or chunked), `release` gives back the large buffer:
    /// a keep-alive `Conn` does not hold its peak size for the life of the connection.
    #[test]
    fn a_big_body_gives_back_its_buffer() {
        let mut cl = b"POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1048576\r\n\r\n".to_vec();
        cl.resize(cl.len() + (1 << 20), b'x');
        let mut te = b"POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..16 {
            te.extend_from_slice(b"10000\r\n");
            te.resize(te.len() + 0x10000, b'x');
            te.extend_from_slice(b"\r\n");
        }
        te.extend_from_slice(b"0\r\n\r\n");
        for mut input in [cl, te] {
            input.extend_from_slice(b"GET /next HTTP/1.1\r\nHost: a\r\n\r\n");
            let mut c = Conn::new(Limits::default());
            assert!(matches!(c.feed(&input), Event::Head(_)));
            assert!(matches!(c.next(), Event::Body(b) if b.len() == 1 << 20));
            assert_eq!(c.next(), Event::Busy);
            c.release();
            let max = 2 * c.limits().max_head;
            assert!(c.buf.capacity() <= max, "{} > {max}", c.buf.capacity());
            assert!(matches!(c.next(), Event::Head(h) if c.bytes(h.target) == b"/next"));
        }
    }

    /// `release` moves no bytes: K pipelined requests in one buffer cost O(K + bytes), not
    /// K times the rest of the buffer. The next `feed` drops the released bytes.
    #[test]
    fn release_moves_no_bytes() {
        let one = b"GET / HTTP/1.1\r\nHost: a\r\n\r\n";
        let mut c = Conn::new(Limits::default());
        // 500 x 27 = 13,500 bytes: they fit the buffer of `Conn::new`.
        let mut ev = c.feed(&one.repeat(500));
        let at = (c.buf.as_ptr(), c.buf.len());
        for _ in 0..500 {
            assert!(matches!(ev, Event::Head(_)), "{ev:?}");
            assert_eq!(c.next(), Event::Busy);
            c.release();
            assert_eq!((c.buf.as_ptr(), c.buf.len()), at, "release moved bytes");
            ev = c.next();
        }
        assert_eq!(ev, Event::NeedMore);
        assert_eq!(c.released_total(), 13_500);
        assert_eq!(c.feed(b"GET"), Event::NeedMore);
        assert_eq!(c.buf.len(), 3);
    }

    /// Bytes fed while a message waits for its answer (the IO layer may read ahead) keep their
    /// order, and the spans of a head stay valid when the released bytes leave the buffer.
    #[test]
    fn a_feed_while_busy_keeps_the_order() {
        let mut c = Conn::new(Limits::default());
        let Event::Head(a) = c.feed(b"GET /a HTTP/1.1\r\nHost: x\r\n\r\nGET /b HT") else {
            panic!("no head /a");
        };
        assert_eq!(c.next(), Event::Busy);
        assert_eq!(
            c.feed(b"TP/1.1\r\nHost: y\r\n\r\nPOST /c HTTP/1.1\r\nHost: z\r\nContent-Length: 3\r\n\r\nab"),
            Event::Busy
        );
        assert_eq!(c.bytes(a.target), b"/a");
        c.release();
        let Event::Head(b) = c.next() else {
            panic!("no head /b");
        };
        assert_eq!(c.bytes(b.target), b"/b");
        assert_eq!(c.header(0), Some((&b"Host"[..], &b"y"[..])));
        assert_eq!(c.next(), Event::Busy);
        c.release();
        let Event::Head(p) = c.next() else {
            panic!("no head /c");
        };
        assert_eq!(c.next(), Event::NeedMore);
        // 56 released bytes, 50 after them: this feed moves the 50 to the front.
        let Event::Body(body) = c.feed(b"c") else {
            panic!("no body");
        };
        assert_eq!(c.buf.len(), 51);
        assert_eq!(c.bytes(body), b"abc");
        assert_eq!(c.bytes(p.target), b"/c");
        assert_eq!(c.header(0), Some((&b"Host"[..], &b"z"[..])));
        assert_eq!(c.next(), Event::Busy);
        c.release();
        assert_eq!(c.next(), Event::NeedMore);
        assert_eq!(c.released_total(), 107);
    }

    #[test]
    fn expect_continue_is_a_flag() {
        let mut c = Conn::new(Limits::default());
        let Event::Head(h) = c.feed(
            b"PUT /x HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n",
        ) else {
            panic!("no head");
        };
        assert!(h.expect_continue);
        assert_eq!(h.method, Method::Put);
        assert_eq!(c.next(), Event::NeedMore);
    }
}
