// ep9 code (R40 W4-3, section 3.2; plan section 5). The order of the lines and the fixed
// answers follow node v26.14.0 (lib/internal/http/outgoing.js and server.js; see each item).

//! The write side: the head of an answer, the 100 Continue line and the fixed refusal answers.
//!
//! ```text
//! write_head(out, &Response) ── checks first (out keeps its old length on an error) ──>
//!   HTTP/1.1 <status> <reason>\r\n          always 1.1, also to a 1.0 request (node)
//!   <name>: <value>\r\n ...                 the caller headers, in order
//!   Date: <imf_fixdate>\r\n
//!   Connection: close\r\n                   ConnLine::Close
//!   Connection: keep-alive\r\n              ConnLine::KeepAlive
//!   Keep-Alive: timeout=<n>\r\n               (with timeout_s: Some(n))
//!   Content-Length: <n>\r\n                 length: Some(n)
//!   \r\n
//! ```
//!
//! A status that has a body (not 1xx, 204 or 304) needs a length or `ConnLine::Close`
//! (`WriteError::NoLength`): with neither, the client could not find the end of the body.

use crate::conn::Reject;
use crate::date::FixDate;
use crate::status::reason;

/// The `Connection` line of an answer (node `outgoing.js:571-601`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnLine {
    /// No `Connection` line: HTTP/1.1 keeps the connection by default.
    Default,
    /// `Connection: close`: the IO layer closes after this answer.
    Close,
    /// `Connection: keep-alive`, and `Keep-Alive: timeout=N` when `timeout_s` is `Some(N)`.
    KeepAlive {
        /// The idle timeout in seconds that the answer names.
        timeout_s: Option<u32>,
    },
}

/// The head of an answer.
#[derive(Clone, Copy, Debug)]
pub struct Response<'a> {
    /// The status code, 100 to 999 (node `server.js:428`).
    pub status: u16,
    /// The caller headers, in order: (name, value). The names `content-length`,
    /// `transfer-encoding`, `date`, `connection` and `keep-alive` (any case) are refused: this
    /// writer owns those lines.
    pub headers: &'a [(&'a [u8], &'a [u8])],
    /// The body length: a `Content-Length` line. Not with a 1xx or 204 status. `None` with a
    /// status that has a body (not 1xx, 204 or 304) needs [`ConnLine::Close`]: the body then
    /// ends at the close (RFC 9112 6.3). A HEAD answer passes the length of the GET answer, or
    /// `Some(0)` or `Close` when it is not known.
    pub length: Option<u64>,
    /// The `Date` value, from [`crate::imf_fixdate`] (cached by the caller per second).
    pub date: &'a [u8; 29],
    /// The `Connection` line.
    pub connection: ConnLine,
}

/// Why [`write_head`] wrote nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The status is not 100 to 999.
    Status,
    /// Header `index` has a name that is not a token (node `checkIsHttpToken`).
    HeaderName {
        /// The index in [`Response::headers`].
        index: usize,
    },
    /// Header `index` has a value byte other than HTAB, 0x20-0x7E or 0x80-0xFF (node
    /// `checkInvalidHeaderChar`).
    HeaderValue {
        /// The index in [`Response::headers`].
        index: usize,
    },
    /// Header `index` names a line that this writer owns.
    Reserved {
        /// The index in [`Response::headers`].
        index: usize,
    },
    /// A length with a 1xx or 204 status (RFC 9110 8.6).
    Length,
    /// No length for a status that has a body (not 1xx, 204 or 304) on a connection that stays
    /// open: the client could not find the end of the body. Node closes the connection here
    /// (`outgoing.js:621-626`); this writer leaves the choice to the caller: a length, or
    /// [`ConnLine::Close`].
    NoLength,
    /// The date has a byte that a header value cannot hold.
    Date,
}

/// Whether `name` is one of the 5 writer-owned header names (ASCII case-insensitive).
/// Length dispatch avoids comparing against all 5 names for other header lengths.
#[inline]
fn is_reserved(name: &[u8]) -> bool {
    match name.len() {
        4 => name.eq_ignore_ascii_case(b"date"),
        10 => name.eq_ignore_ascii_case(b"connection") || name.eq_ignore_ascii_case(b"keep-alive"),
        14 => name.eq_ignore_ascii_case(b"content-length"),
        17 => name.eq_ignore_ascii_case(b"transfer-encoding"),
        _ => false,
    }
}

/// The bytes of a token (RFC 9110 5.6.2).
const TCHAR: [bool; 256] = {
    let mut table = [false; 256];
    let mut rest: &mut [bool] = &mut table;
    let mut b = 0u8;
    while let [slot, tail @ ..] = rest {
        *slot = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#'..=b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        rest = tail;
        b = b.wrapping_add(1);
    }
    table
};

fn is_token(name: &[u8]) -> bool {
    !name.is_empty()
        && name
            .iter()
            .all(|&b| TCHAR.get(usize::from(b)) == Some(&true))
}

fn is_value_byte(b: u8) -> bool {
    b == b'\t' || (0x20..=0x7e).contains(&b) || b >= 0x80
}

/// [`is_value_byte`] for each byte of `block`: 1 test when it has no byte below 0x20 and no 0x7F.
fn is_value_block(block: &[u8; 8]) -> bool {
    const ONES: u64 = u64::from_ne_bytes([0x01; 8]);
    const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
    let x = u64::from_ne_bytes(*block);
    let del = x ^ (ONES * 0x7f);
    let doubt = (x.wrapping_sub(ONES * 0x20) & !x) | (del.wrapping_sub(ONES) & !del);
    doubt & HIGH == 0 || block.iter().all(|&b| is_value_byte(b))
}

pub(crate) fn is_value(text: &[u8]) -> bool {
    match text.last_chunk() {
        // The last block has bytes of the one before it, unless the length is a multiple of 8.
        Some(last) => text.as_chunks().0.iter().all(is_value_block) && is_value_block(last),
        None => text.iter().all(|&b| is_value_byte(b)),
    }
}

/// Checks status, length, and framing rules shared by [`write_head`] and [`write_head_block`].
fn check_frame(status: u16, length: Option<u64>, connection: ConnLine) -> Result<(), WriteError> {
    if !(100..=999).contains(&status) {
        return Err(WriteError::Status);
    }
    let no_body = (100..=199).contains(&status) || status == 204;
    if length.is_some() && no_body {
        return Err(WriteError::Length);
    }
    // RFC 9112 6.3: with no length line, the body of a status that has one ends at the close.
    if length.is_none() && !no_body && status != 304 && connection != ConnLine::Close {
        return Err(WriteError::NoLength);
    }
    Ok(())
}

fn check(r: &Response<'_>) -> Result<(), WriteError> {
    if !(100..=999).contains(&r.status) {
        return Err(WriteError::Status);
    }
    let no_body = (100..=199).contains(&r.status) || r.status == 204;
    if r.length.is_some() && no_body {
        return Err(WriteError::Length);
    }
    for (index, &(name, value)) in r.headers.iter().enumerate() {
        if !is_token(name) {
            return Err(WriteError::HeaderName { index });
        }
        if is_reserved(name) {
            return Err(WriteError::Reserved { index });
        }
        if !is_value(value) {
            return Err(WriteError::HeaderValue { index });
        }
    }
    if !is_value(r.date) {
        return Err(WriteError::Date);
    }
    // RFC 9112 6.3: with no length line, the body of a status that has one ends at the close.
    if r.length.is_none() && !no_body && r.status != 304 && r.connection != ConnLine::Close {
        return Err(WriteError::NoLength);
    }
    Ok(())
}

fn write_status_line(out: &mut Vec<u8>, status: u16) {
    match status {
        200 => out.extend_from_slice(b"HTTP/1.1 200 OK\r\n"),
        204 => out.extend_from_slice(b"HTTP/1.1 204 No Content\r\n"),
        304 => out.extend_from_slice(b"HTTP/1.1 304 Not Modified\r\n"),
        400 => out.extend_from_slice(b"HTTP/1.1 400 Bad Request\r\n"),
        404 => out.extend_from_slice(b"HTTP/1.1 404 Not Found\r\n"),
        500 => out.extend_from_slice(b"HTTP/1.1 500 Internal Server Error\r\n"),
        _ => {
            let d0 = b'0' + (status / 100) as u8;
            let d1 = b'0' + ((status / 10) % 10) as u8;
            let d2 = b'0' + (status % 10) as u8;
            out.extend_from_slice(&[
                b'H', b'T', b'T', b'P', b'/', b'1', b'.', b'1', b' ', d0, d1, d2, b' ',
            ]);
            out.extend_from_slice(reason(status).as_bytes());
            out.extend_from_slice(b"\r\n");
        }
    }
}

fn write_tail(out: &mut Vec<u8>, date: &[u8; 29], connection: ConnLine, length: Option<u64>) {
    out.extend_from_slice(b"Date: ");
    out.extend_from_slice(date);
    out.extend_from_slice(b"\r\n");
    match connection {
        ConnLine::Default => {}
        ConnLine::Close => out.extend_from_slice(b"Connection: close\r\n"),
        ConnLine::KeepAlive { timeout_s } => {
            out.extend_from_slice(b"Connection: keep-alive\r\n");
            if let Some(t) = timeout_s {
                out.extend_from_slice(b"Keep-Alive: timeout=");
                push_u64(out, u64::from(t));
                out.extend_from_slice(b"\r\n");
            }
        }
    }
    if let Some(n) = length {
        out.extend_from_slice(b"Content-Length: ");
        push_u64(out, n);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
}

/// A pre-validated, wire-formatted block of caller header lines (`<name>: <value>\r\n`...)
/// built into a caller-owned scratch buffer.
///
/// Every line appended to a `HeaderBlock` is validated against the exact token, reserved-name,
/// and value-byte rules of [`write_head`]. Writing the response head with [`write_head_block`]
/// copies the validated bytes in a single slice copy without re-scanning any header.
pub struct HeaderBlock<'a> {
    buf: &'a mut Vec<u8>,
    start: usize,
    count: usize,
}

impl<'a> HeaderBlock<'a> {
    /// Starts an empty header block at the current end of `buf`.
    pub fn new(buf: &'a mut Vec<u8>) -> HeaderBlock<'a> {
        let start = buf.len();
        HeaderBlock {
            buf,
            start,
            count: 0,
        }
    }

    /// Validates `(name, value)` and appends `<name>: <value>\r\n` to the block.
    ///
    /// On an error nothing is appended and [`HeaderBlock::len`] is unchanged.
    #[inline]
    pub fn push(&mut self, name: &[u8], value: &[u8]) -> Result<(), WriteError> {
        let index = self.count;
        if !is_token(name) {
            return Err(WriteError::HeaderName { index });
        }
        if is_reserved(name) {
            return Err(WriteError::Reserved { index });
        }
        if !is_value(value) {
            return Err(WriteError::HeaderValue { index });
        }
        self.buf.reserve(name.len() + value.len() + 4);
        self.buf.extend_from_slice(name);
        self.buf.extend_from_slice(b": ");
        self.buf.extend_from_slice(value);
        self.buf.extend_from_slice(b"\r\n");
        self.count += 1;
        Ok(())
    }

    /// Appends the known-valid `content-type: text/plain; charset=UTF-8\r\n` line with no scan.
    #[inline]
    pub fn push_content_type_text_plain_utf8(&mut self) {
        self.buf
            .extend_from_slice(b"content-type: text/plain; charset=UTF-8\r\n");
        self.count += 1;
    }

    /// The number of validated header lines in this block.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// True if no header line has been pushed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The wire-formatted bytes of all pushed header lines.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.buf.get(self.start..).unwrap_or_default()
    }
}

/// The response head metadata for [`write_head_block`]: caller headers come from a pre-validated
/// [`HeaderBlock`] and the `Date` value comes from a validated [`FixDate`].
#[derive(Clone, Copy, Debug)]
pub struct PreparedResponse<'a> {
    /// The status code, 100 to 999.
    pub status: u16,
    /// The body length (`Content-Length`), or `None`.
    pub length: Option<u64>,
    /// The validated `Date` value.
    pub date: &'a FixDate,
    /// The `Connection` line.
    pub connection: ConnLine,
}

fn push_u64(out: &mut Vec<u8>, mut v: u64) {
    let mut buf = [0u8; 20];
    let mut at = buf.len();
    loop {
        at -= 1;
        if let Some(b) = buf.get_mut(at) {
            *b = b'0' + (v % 10) as u8;
        }
        v /= 10;
        if v == 0 {
            break;
        }
    }
    out.extend_from_slice(buf.get(at..).unwrap_or_default());
}

/// Appends the head of `r` to `out`. On an error `out` keeps its old length and bytes.
pub fn write_head(out: &mut Vec<u8>, r: &Response<'_>) -> Result<(), WriteError> {
    check(r)?;
    write_status_line(out, r.status);
    for &(name, value) in r.headers {
        out.extend_from_slice(name);
        out.extend_from_slice(b": ");
        out.extend_from_slice(value);
        out.extend_from_slice(b"\r\n");
    }
    write_tail(out, r.date, r.connection, r.length);
    Ok(())
}

/// Appends the head of `r` with pre-validated caller headers `headers` to `out`.
///
/// Validates status, length, and framing rules without re-scanning `headers` or `r.date`.
/// On an error `out` keeps its old length and bytes.
pub fn write_head_block(
    out: &mut Vec<u8>,
    r: &PreparedResponse<'_>,
    headers: &HeaderBlock<'_>,
) -> Result<(), WriteError> {
    check_frame(r.status, r.length, r.connection)?;
    let header_bytes = headers.as_bytes();
    out.reserve(128 + header_bytes.len());
    write_status_line(out, r.status);
    if !header_bytes.is_empty() {
        out.extend_from_slice(header_bytes);
    }
    write_tail(out, r.date.as_bytes(), r.connection, r.length);
    Ok(())
}

/// Appends `HTTP/1.1 100 Continue\r\n\r\n` (node `writeContinue`, `server.js:376-379`), for a
/// head with `expect_continue`.
pub fn write_continue(out: &mut Vec<u8>) {
    out.extend_from_slice(b"HTTP/1.1 100 Continue\r\n\r\n");
}

/// The whole answer to a [`Reject`]: status line, `Connection: close`, empty line. 400, 413
/// and 431 are node's bytes (`server.js:1002-1018`); 505 has the same form.
#[must_use]
pub fn reject_bytes(r: Reject) -> &'static [u8] {
    match r {
        Reject::BadRequest => b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n",
        Reject::PayloadTooLarge => b"HTTP/1.1 413 Payload Too Large\r\nConnection: close\r\n\r\n",
        Reject::HeaderTooLarge => {
            b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n"
        }
        Reject::VersionNotSupported => {
            b"HTTP/1.1 505 HTTP Version Not Supported\r\nConnection: close\r\n\r\n"
        }
    }
}

/// The answer when the head does not come in time (408; node `server.js:1006-1009`), for the
/// header read timer of the IO layer.
#[must_use]
pub fn timeout_bytes() -> &'static [u8] {
    b"HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n"
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{
        ConnLine, Reject, Response, WriteError, is_token, is_value, is_value_byte, push_u64,
        reject_bytes, timeout_bytes, write_head,
    };
    use crate::status::reason;

    /// Each byte at each place of a text of 0 to 24 bytes, and a second odd byte behind it: the
    /// checks give what a check of each byte gives.
    #[test]
    fn the_checks_of_a_text() {
        let tchar = |b: &u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b);
        assert!(!is_token(b"") && is_value(b""));
        let start = Instant::now();
        let guard = Duration::from_secs(60);
        for len in 1..=24 {
            assert!(start.elapsed() < guard, "time guard at length {len}");
            for at in 0..len {
                for b in 0..=255 {
                    for second in [b'a', b'\t', b'\n', 0x7f, 0x80] {
                        let mut text = vec![b'a'; len];
                        if let Some(last) = text.last_mut() {
                            *last = second;
                        }
                        if let Some(slot) = text.get_mut(at) {
                            *slot = b;
                        }
                        let shown = text.escape_ascii();
                        assert_eq!(is_token(&text), text.iter().all(tchar), "{shown}");
                        assert_eq!(
                            is_value(&text),
                            text.iter().all(|&b| is_value_byte(b)),
                            "{shown}"
                        );
                    }
                }
            }
        }
    }

    /// The error names the first bad line, its name before its value.
    #[test]
    fn the_first_bad_line_is_the_error() {
        let long = [b'a'; 20];
        let bad = [&long[..], b"\x7f"].concat();
        let error = |headers: &[(&[u8], &[u8])]| {
            let mut out = b"before".to_vec();
            let r = Response {
                status: 200,
                headers,
                length: Some(0),
                date: b"Sun, 06 Nov 1994 08:49:37 GMT",
                connection: ConnLine::Default,
            };
            let e = write_head(&mut out, &r).err();
            assert!(e.is_none() || out == b"before");
            e
        };
        let name = |index| Some(WriteError::HeaderName { index });
        let value = |index| Some(WriteError::HeaderValue { index });
        assert_eq!(error(&[(&long, &long), (&long, b"")]), None);
        assert_eq!(error(&[(&long, &long), (&bad, &bad)]), name(1));
        assert_eq!(error(&[(&long, &bad), (&bad, &long)]), value(0));
        assert_eq!(
            error(&[(b"a", b"b"), (b"c", b"d"), (b"e", b"\n")]),
            value(2)
        );
        let reserved = Some(WriteError::Reserved { index: 0 });
        assert_eq!(error(&[(b"Date", &bad)]), reserved);
    }

    #[test]
    fn numbers() {
        for v in [0, 7, 10, 99, 100, 12_345, u64::MAX] {
            let mut out = Vec::new();
            push_u64(&mut out, v);
            assert_eq!(out, v.to_string().as_bytes());
        }
    }

    #[test]
    fn fixed_answers_use_the_table() {
        for r in [
            Reject::BadRequest,
            Reject::PayloadTooLarge,
            Reject::HeaderTooLarge,
            Reject::VersionNotSupported,
        ] {
            let want = format!(
                "HTTP/1.1 {} {}\r\nConnection: close\r\n\r\n",
                r.code(),
                reason(r.code())
            );
            assert_eq!(reject_bytes(r), want.as_bytes());
        }
        let want = format!("HTTP/1.1 408 {}\r\nConnection: close\r\n\r\n", reason(408));
        assert_eq!(timeout_bytes(), want.as_bytes());
    }
}
