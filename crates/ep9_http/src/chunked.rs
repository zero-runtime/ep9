//! The chunked body (F13 to F17): the strict chunk-line parser, the chunk states with in-place
//! de-chunking, and the trailer step.
//!
//! The buffer of a chunked message: `[head][de-chunked data][read framing bytes][unread bytes]`.
//! Each chunk's data moves down to the end of the de-chunked data (`copy_within`, each byte
//! once), so the body ends up contiguous right after the head. At the end of a step that waits
//! for more bytes, the read framing bytes leave the buffer (`Vec::drain`, no allocation; the
//! unread bytes are then one partial line at most), so a body with much framing (small chunks,
//! long extensions) never holds more than its data, one read of framing and the unread bytes.
//! The step that ends the body moves nothing: the framing bytes it read stay until
//! `Conn::release`, and the bytes after the message (pipelined requests) do not move.
//! httparse's `parse_chunk_size` is not used: it takes any byte in an extension.

use crate::conn::Reject;
use crate::head::{LineScan, Scan, parse_trailers};
use crate::limits::Limits;

/// Where the chunk parser is.
#[derive(Clone, Copy, Debug)]
enum State {
    /// Reading a chunk line from `raw`: `pos` bytes of it read, `cr` after a CR.
    Line { pos: usize, cr: bool },
    /// Moving chunk data: `left` bytes to go.
    Data { left: u64 },
    /// The CR LF after chunk data (F15).
    DataEnd,
    /// The trailer section after the last chunk (F17), read from `raw`.
    Trailer(LineScan),
    /// The body is read: the message ends at `raw`.
    Done,
}

/// The result of one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Wait for more bytes.
    More,
    /// The body is whole: `[body_start, body_end())` holds it.
    Done,
    /// Refused.
    Reject(Reject),
}

/// The chunk parser of one message.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Chunked {
    state: State,
    /// The index of the next unread byte (from the first byte of the message).
    raw: usize,
    /// The index where the de-chunked data ends (from the first byte of the message).
    body_end: usize,
    /// The chunk sizes so far (F16).
    total: u64,
    /// The framing bytes drained out of the buffer.
    dropped: u64,
}

impl Chunked {
    /// The parser of a body that starts at index `body_start` of the message (the end of the
    /// head).
    pub(crate) fn new(body_start: usize) -> Chunked {
        Chunked {
            state: State::Line { pos: 0, cr: false },
            raw: body_start,
            body_end: body_start,
            total: 0,
            dropped: 0,
        }
    }

    /// The index where the de-chunked body ends.
    pub(crate) fn body_end(&self) -> usize {
        self.body_end
    }

    /// The index where the message ends after `Done` (after the framing bytes of the last step).
    pub(crate) fn end(&self) -> usize {
        self.raw
    }

    /// The framing bytes that left the buffer: stream bytes of this message that `release()`
    /// does not see.
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Reads what `buf` holds after index `base` (the first byte of the message); when it
    /// waits for more bytes, drains the read framing bytes.
    pub(crate) fn step(&mut self, buf: &mut Vec<u8>, base: usize, limits: &Limits) -> Step {
        let r = match buf.get_mut(base..) {
            Some(msg) => self.run(msg, limits),
            None => Step::More,
        };
        if r != Step::More {
            return r;
        }
        let len = buf.len().saturating_sub(base);
        if self.raw > self.body_end && self.raw <= len {
            buf.drain(base + self.body_end..base + self.raw);
            self.dropped += (self.raw - self.body_end) as u64;
            self.raw = self.body_end;
        }
        r
    }

    fn run(&mut self, buf: &mut [u8], limits: &Limits) -> Step {
        loop {
            match self.state {
                State::Line { mut pos, mut cr } => {
                    let line = buf.get(self.raw..).unwrap_or_default();
                    // The F1 and F14 scan of one line: the first decisive byte wins.
                    let len = loop {
                        let Some(&b) = line.get(pos) else {
                            self.state = State::Line { pos, cr };
                            return Step::More;
                        };
                        if pos >= limits.max_head {
                            return Step::Reject(Reject::PayloadTooLarge);
                        }
                        pos += 1;
                        if cr {
                            if b != b'\n' {
                                return Step::Reject(Reject::BadRequest);
                            }
                            break pos;
                        } else if b == b'\r' {
                            cr = true;
                        } else if b == b'\n' {
                            return Step::Reject(Reject::BadRequest);
                        }
                    };
                    let text = line.get(..len - 2).unwrap_or_default();
                    let Some(size) = chunk_size(text) else {
                        return Step::Reject(Reject::BadRequest);
                    };
                    // F16: the running total, at the size line.
                    match self.total.checked_add(size) {
                        Some(t) if t <= limits.max_body => self.total = t,
                        _ => return Step::Reject(Reject::PayloadTooLarge),
                    }
                    self.raw += len;
                    self.state = if size == 0 {
                        State::Trailer(LineScan::trailer())
                    } else {
                        State::Data { left: size }
                    };
                }
                State::Data { left } => {
                    let avail = buf.len().saturating_sub(self.raw);
                    let n = usize::try_from(left).map_or(avail, |l| l.min(avail));
                    if n > 0 {
                        if self.raw != self.body_end {
                            buf.copy_within(self.raw..self.raw + n, self.body_end);
                        }
                        self.raw += n;
                        self.body_end += n;
                    }
                    let left = left - n as u64;
                    if left > 0 {
                        self.state = State::Data { left };
                        return Step::More;
                    }
                    self.state = State::DataEnd;
                }
                State::DataEnd => match (buf.get(self.raw), buf.get(self.raw + 1)) {
                    (None, _) | (Some(b'\r'), None) => return Step::More,
                    (Some(b'\r'), Some(b'\n')) => {
                        self.raw += 2;
                        self.state = State::Line { pos: 0, cr: false };
                    }
                    _ => return Step::Reject(Reject::BadRequest),
                },
                State::Trailer(mut scan) => {
                    let section = buf.get(self.raw..).unwrap_or_default();
                    match scan.scan(section, limits.max_head, Reject::HeaderTooLarge) {
                        Scan::More => {
                            self.state = State::Trailer(scan);
                            return Step::More;
                        }
                        Scan::Reject(r) => return Step::Reject(r),
                        Scan::End(n) => {
                            if let Err(r) =
                                parse_trailers(section.get(..n).unwrap_or_default(), limits)
                            {
                                return Step::Reject(r);
                            }
                            self.raw += n;
                            self.state = State::Done;
                        }
                    }
                }
                State::Done => return Step::Done,
            }
        }
    }
}

/// An ASCII hex digit's value.
fn hex(b: u8) -> Option<u64> {
    match b {
        b'0'..=b'9' => Some(u64::from(b - b'0')),
        b'a'..=b'f' => Some(u64::from(b - b'a' + 10)),
        b'A'..=b'F' => Some(u64::from(b - b'A' + 10)),
        _ => None,
    }
}

/// A token byte (RFC 9110 `tchar`).
fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// The index after the SP and HTAB bytes at `i` (BWS).
fn skip_bws(line: &[u8], mut i: usize) -> usize {
    while matches!(line.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    i
}

/// The index after the token at `i`, if one starts there.
fn token_end(line: &[u8], mut i: usize) -> Option<usize> {
    let start = i;
    while line.get(i).is_some_and(|&b| is_tchar(b)) {
        i += 1;
    }
    (i > start).then_some(i)
}

/// The index after the quoted-string at `i`, if one starts there: `"` *( qdtext / quoted-pair )
/// `"`; qdtext = HTAB / SP / %x21 / %x23-5B / %x5D-7E / obs-text; quoted-pair = `\` ( HTAB / SP
/// / VCHAR / obs-text ).
fn quoted_end(line: &[u8], mut i: usize) -> Option<usize> {
    if line.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    loop {
        match *line.get(i)? {
            b'"' => return Some(i + 1),
            b'\\' => match *line.get(i + 1)? {
                b'\t' | b' ' | 0x21..=0x7e | 0x80..=0xff => i += 2,
                _ => return None,
            },
            b'\t' | b' ' | 0x21 | 0x23..=0x5b | 0x5d..=0x7e | 0x80..=0xff => i += 1,
            _ => return None,
        }
    }
}

/// The size of a chunk line without its CR LF (F13):
/// `1*16HEXDIG *( BWS ";" BWS token [ BWS "=" BWS ( token / quoted-string ) ] )`.
/// Any other byte, no digit or more than 16 digits: `None`.
fn chunk_size(line: &[u8]) -> Option<u64> {
    let mut size = 0u64;
    let mut i = 0;
    while let Some(d) = line.get(i).copied().and_then(hex) {
        if i == 16 {
            return None;
        }
        size = (size << 4) | d;
        i += 1;
    }
    if i == 0 {
        return None;
    }
    while i < line.len() {
        i = skip_bws(line, i);
        if line.get(i) != Some(&b';') {
            return None;
        }
        i = token_end(line, skip_bws(line, i + 1))?;
        let j = skip_bws(line, i);
        if line.get(j) == Some(&b'=') {
            let k = skip_bws(line, j + 1);
            i = match line.get(k) {
                Some(b'"') => quoted_end(line, k)?,
                _ => token_end(line, k)?,
            };
        }
    }
    Some(size)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_chunk_line_grammar() {
        for (line, want) in [
            (&b"5"[..], Some(5)),
            (b"a", Some(10)),
            (b"Ff", Some(255)),
            (b"000", Some(0)),
            (b"ffffffffffffffff", Some(u64::MAX)),
            (b"5 ; a = b", Some(5)),
            (b"5;a", Some(5)),
            (b"5;a;b=c", Some(5)),
            (b"5\t;\ta\t=\t\"x y\"", Some(5)),
            (b"5;a=\"q\\\"x\"", Some(5)),
            (b"5;a=\"\"", Some(5)),
            (b"", None),
            (b"g", None),
            (b" 5", None),
            (b"5 ", None),
            (b"5;", None),
            (b"5;a=", None),
            (b"5;a=\"x", None),
            (b"5;a b", None),
            (b"5;a=b c", None),
            (b"5;=b", None),
            (b"5;a=\"x\\\x01\"", None),
            (b"5;a=\"\x7f\"", None),
            (b"0x5", None),
            (b"1ffffffffffffffff", None),
            (b"00000000000000005", None),
            (b"5;a=@", None),
        ] {
            assert_eq!(
                chunk_size(line),
                want,
                "{:?}",
                String::from_utf8_lossy(line)
            );
        }
    }

    /// Runs the parser over `body` (after an empty head) fed in pieces of `step` bytes.
    fn run(body: &[u8], step: usize, limits: &Limits) -> (Step, Vec<u8>) {
        let mut c = Chunked::new(0);
        let mut buf = Vec::new();
        let mut r = Step::More;
        for piece in body.chunks(step.max(1)) {
            buf.extend_from_slice(piece);
            r = c.step(&mut buf, 0, limits);
            if r != Step::More {
                break;
            }
        }
        let data = if r == Step::Done {
            buf[..c.body_end()].to_vec()
        } else {
            Vec::new()
        };
        (r, data)
    }

    #[test]
    fn bodies_in_every_piece_size() {
        let l = Limits::default();
        let ok = |s: &[u8], want: &[u8]| {
            for step in [1, 2, 3, 7, 1000] {
                assert_eq!(
                    run(s, step, &l),
                    (Step::Done, want.to_vec()),
                    "{s:?} step {step}"
                );
            }
        };
        ok(b"0\r\n\r\n", b"");
        ok(b"3\r\nabc\r\n0\r\n\r\n", b"abc");
        ok(b"3;x=y\r\nabc\r\n2\r\nde\r\n000\r\nT: v\r\n\r\n", b"abcde");
        let bad = |s: &[u8], want: Reject| {
            for step in [1, 2, 3, 7, 1000] {
                assert_eq!(run(s, step, &l).0, Step::Reject(want), "{s:?} step {step}");
            }
        };
        bad(b"3\r\nabcX\r\n", Reject::BadRequest);
        bad(b"3\r\nabc\rX", Reject::BadRequest);
        bad(b"3\nabc\r\n", Reject::BadRequest);
        bad(b"3\r\nabc\r\n0\r\nT: v\n\r\n", Reject::BadRequest);
        bad(b"3\r\nabc\r\n0\r\n T: v\r\n\r\n", Reject::BadRequest);
        bad(b"100001\r\n", Reject::PayloadTooLarge);
    }

    #[test]
    fn the_total_and_the_line_limit() {
        let l = Limits::default();
        assert_eq!(run(b"100000\r\n", 4, &l).0, Step::More);
        assert_eq!(
            run(b"100001\r\n", 4, &l).0,
            Step::Reject(Reject::PayloadTooLarge)
        );
        let mut s = b"ffffe\r\n".to_vec();
        s.extend(std::iter::repeat_n(b'x', 0xffffe));
        s.extend_from_slice(b"\r\n3\r\n");
        assert_eq!(run(&s, 65_536, &l).0, Step::Reject(Reject::PayloadTooLarge));
        // A chunk line of max_head bytes (CR LF counted) passes the scan; one more byte is 413.
        let mut line = b"1;a=".to_vec();
        line.resize(16_382, b'b');
        line.extend_from_slice(b"\r\n");
        assert_eq!(run(&line, 1000, &l).0, Step::More);
        let mut line = b"1;a=".to_vec();
        line.resize(16_383, b'b');
        line.extend_from_slice(b"\r\n");
        assert_eq!(
            run(&line, 1000, &l).0,
            Step::Reject(Reject::PayloadTooLarge)
        );
    }

    #[test]
    fn framing_bytes_leave_the_buffer() {
        let l = Limits::default();
        // The message starts at buffer index 3 (3 released bytes before it).
        let mut c = Chunked::new(2);
        let mut buf = b"oldhd".to_vec();
        for _ in 0..1000 {
            buf.extend_from_slice(b"1;ext=long-long-long\r\nx\r\n");
            assert_eq!(c.step(&mut buf, 3, &l), Step::More);
            assert!(buf.len() <= 5 + 1000, "{}", buf.len());
        }
        // The last step drains nothing: the bytes after the message do not move.
        buf.extend_from_slice(b"0\r\n\r\nNEXT");
        assert_eq!(c.step(&mut buf, 3, &l), Step::Done);
        assert_eq!(c.body_end(), 1002);
        assert_eq!(c.end(), 1007);
        assert_eq!(&buf[..5], b"oldhd");
        assert!(buf[5..1005].iter().all(|&b| b == b'x'));
        assert_eq!(&buf[1005..1010], b"0\r\n\r\n");
        assert_eq!(&buf[1010..], b"NEXT");
        assert_eq!(c.dropped(), 1000 * 24);
    }
}
