//! The independent checks of the fuzz target `http_feed` (fuzz/fuzz_targets/http_feed.rs) and
//! of `tests/mutation.rs` (plan section 6.3). This file uses only the public API of ep9_http
//! (every path starts with `ep9_http::`) and std, and is written apart from the parser code: the
//! fuzz target takes it with `#[path]`.
//!
//! ```text
//! input: byte 0 = flags   bit 0: tiny limits (head 256, headers 8, body 512)
//!                         bit 1: the Host rule off
//!        byte 1 = k       k mod 9 cut points
//!        k u16 LE cut offsets (each mod the data length + 1), then the data
//! checks: 1 no panic
//!         2 the whole run and the cut run give the same transcript
//!         3 no accept of a refused form: a plain rescan of each Head's raw bytes
//!         4 each Body equals what a simple strict reading of the input finds at stream
//!           offset released_total() + head length
//!         5 every Reject is 400, 413, 431 or 505, and sticky; every Close is sticky
//!         6 at most 2 x (data length) + 16 events per run (a hang is a failure)
//! ```
//!
//! `plain_read` applies the same plain checks (the head rescan and the body reading) to a whole
//! input with no `Conn`: the control test of `tests/mutation.rs` shows with it that the checks
//! refuse each refused vector input.

use ep9_http::{BodyKind, Conn, Event, Limits, Version};

/// The tiny limits of flag bit 0.
pub const TINY: Limits = Limits {
    max_head: 256,
    max_headers: 8,
    max_body: 512,
    require_host: true,
};

/// One decoded input.
pub struct Input<'a> {
    pub limits: Limits,
    pub cuts: Vec<usize>,
    pub data: &'a [u8],
}

/// Decodes the fuzz input form above; `None` when it is too short.
pub fn decode(raw: &[u8]) -> Option<Input<'_>> {
    let (&flags, rest) = raw.split_first()?;
    let (&k, mut rest) = rest.split_first()?;
    let mut offsets = Vec::new();
    for _ in 0..k % 9 {
        let (b, r) = rest.split_first_chunk::<2>()?;
        offsets.push(usize::from(u16::from_le_bytes(*b)));
        rest = r;
    }
    let data = rest;
    let mut limits = if flags & 1 != 0 {
        TINY
    } else {
        Limits::default()
    };
    if flags & 2 != 0 {
        limits.require_host = false;
    }
    let mut cuts: Vec<usize> = offsets.iter().map(|&o| o % (data.len() + 1)).collect();
    cuts.sort_unstable();
    cuts.dedup();
    Some(Input { limits, cuts, data })
}

/// One item of a transcript: the resolved bytes of each event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Head {
        method: Vec<u8>,
        target: Vec<u8>,
        version: Version,
        headers: Vec<(Vec<u8>, Vec<u8>)>,
        body: BodyKind,
        keep_alive: bool,
        expect_continue: bool,
    },
    Body(Vec<u8>),
    Reject(u16),
    Close,
    NeedMore,
}

/// The checks of a raw fuzz input (too short: nothing to check).
pub fn check_raw(raw: &[u8]) -> Result<(), String> {
    match decode(raw) {
        Some(input) => check(&input),
        None => Ok(()),
    }
}

/// All the checks of one input.
pub fn check(input: &Input<'_>) -> Result<(), String> {
    let whole =
        run(input.limits, input.data, &[input.data]).map_err(|e| format!("whole run: {e}"))?;
    if input.cuts.is_empty() {
        return Ok(());
    }
    let mut pieces = Vec::with_capacity(input.cuts.len() + 1);
    let mut at = 0;
    for &c in &input.cuts {
        pieces.push(input.data.get(at..c).unwrap_or_default());
        at = c;
    }
    pieces.push(input.data.get(at..).unwrap_or_default());
    let cut = run(input.limits, input.data, &pieces)
        .map_err(|e| format!("cut run {:?}: {e}", input.cuts))?;
    if whole != cut {
        return Err(format!(
            "the cut run {:?} differs from the whole run: {} and {} steps, first differing step {}",
            input.cuts,
            whole.len(),
            cut.len(),
            whole
                .iter()
                .zip(&cut)
                .position(|(a, b)| a != b)
                .unwrap_or(whole.len().min(cut.len()))
        ));
    }
    Ok(())
}

const PROBE: &[u8] = b"GET / HTTP/1.1\r\nHost: a\r\n\r\n";

/// Feeds `pieces` (which join to `data`) to a new `Conn` with `limits`; checks 3 to 6 on the
/// way.
pub fn run(limits: Limits, data: &[u8], pieces: &[&[u8]]) -> Result<Vec<Step>, String> {
    let cap = 2 * data.len() + 16;
    let mut conn = Conn::new(limits);
    let lim = *conn.limits();
    let mut out = Vec::new();
    let mut events = 0usize;
    // The stream offset and kind of the body that the last head announced.
    let mut body_at: Option<(usize, BodyKind)> = None;
    for piece in pieces {
        let mut ev = conn.feed(piece);
        loop {
            events += 1;
            if events > cap {
                return Err(format!("no progress: more than {cap} events"));
            }
            match ev {
                Event::NeedMore => break,
                Event::Head(h) => {
                    if body_at.is_some() {
                        return Err("a Head before the Body of the last head".into());
                    }
                    let raw = conn.bytes(h.raw);
                    if raw.len() != h.raw.len() || h.raw.start != 0 {
                        return Err("the raw span of a head is not the start of the buffer".into());
                    }
                    let seen =
                        rescan(raw, &lim).map_err(|e| format!("accepted a refused head: {e}"))?;
                    if seen.version != h.version
                        || seen.body != h.body
                        || seen.keep_alive != h.keep_alive
                    {
                        return Err(format!(
                            "the head says {:?} {:?} keep-alive {}, the rescan {:?} {:?} {}",
                            h.version,
                            h.body,
                            h.keep_alive,
                            seen.version,
                            seen.body,
                            seen.keep_alive
                        ));
                    }
                    let mut headers = Vec::with_capacity(h.header_count);
                    for i in 0..h.header_count {
                        let (n, v) = conn
                            .header(i)
                            .ok_or_else(|| format!("header {i} is missing"))?;
                        headers.push((n.to_vec(), v.to_vec()));
                    }
                    if headers.len() != seen.lines || conn.header(h.header_count).is_some() {
                        return Err(format!(
                            "{} headers, the rescan has {} lines",
                            headers.len(),
                            seen.lines
                        ));
                    }
                    out.push(Step::Head {
                        method: conn.bytes(h.method_span).to_vec(),
                        target: conn.bytes(h.target).to_vec(),
                        version: h.version,
                        headers,
                        body: h.body,
                        keep_alive: h.keep_alive,
                        expect_continue: h.expect_continue,
                    });
                    let start = usize::try_from(conn.released_total())
                        .map_err(|e| e.to_string())?
                        + raw.len();
                    body_at = match h.body {
                        BodyKind::None => None,
                        kind => Some((start, kind)),
                    };
                    ev = conn.next();
                }
                Event::Body(s) => {
                    let (at, kind) = body_at
                        .take()
                        .ok_or("a Body with no head that announced one")?;
                    let got = conn.bytes(s);
                    let (want, _) = read_body(data, at, kind, &lim)
                        .map_err(|e| {
                            format!("the Conn gave a body that a plain reading refuses: {e}")
                        })?
                        .ok_or("the Conn gave a body that the input does not hold whole")?;
                    if got != want.as_slice() {
                        return Err(format!(
                            "the body differs: {} bytes, a plain reading gives {}",
                            got.len(),
                            want.len()
                        ));
                    }
                    out.push(Step::Body(got.to_vec()));
                    ev = conn.next();
                }
                Event::Busy => {
                    if body_at.is_some() {
                        return Err("Busy before the Body".into());
                    }
                    if conn.wants_read() {
                        return Err("wants_read while Busy".into());
                    }
                    conn.release();
                    ev = conn.next();
                }
                Event::Reject(r) => {
                    let code = r.code();
                    if ![400, 413, 431, 505].contains(&code) {
                        return Err(format!("reject code {code}"));
                    }
                    let again = [conn.next(), conn.feed(PROBE), {
                        conn.release();
                        conn.next()
                    }];
                    if again.iter().any(|&e| e != Event::Reject(r)) || conn.wants_read() {
                        return Err(format!("a Reject that is not sticky: {again:?}"));
                    }
                    out.push(Step::Reject(code));
                    return Ok(out);
                }
                Event::Close => {
                    let again = [conn.next(), conn.feed(PROBE)];
                    if again.iter().any(|&e| e != Event::Close) || conn.wants_read() {
                        return Err(format!("a Close that is not sticky: {again:?}"));
                    }
                    out.push(Step::Close);
                    return Ok(out);
                }
            }
        }
    }
    out.push(Step::NeedMore);
    Ok(out)
}

/// What the rescan of an accepted head finds.
struct Seen {
    version: Version,
    body: BodyKind,
    keep_alive: bool,
    lines: usize,
}

fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn trim(mut s: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = s {
        s = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = s {
        s = rest;
    }
    s
}

/// The plain rescan of a head that the `Conn` accepted: an error names the rule it breaks.
fn rescan(raw: &[u8], lim: &Limits) -> Result<Seen, String> {
    if raw.len() > lim.max_head {
        return Err(format!(
            "{} bytes, over the limit {}",
            raw.len(),
            lim.max_head
        ));
    }
    for (i, &b) in raw.iter().enumerate() {
        let next = raw.get(i + 1).copied();
        let prev = i.checked_sub(1).and_then(|p| raw.get(p)).copied();
        if (b == b'\r' && next != Some(b'\n')) || (b == b'\n' && prev != Some(b'\r')) {
            return Err(format!("a bare CR or LF at {i}"));
        }
    }
    let text = raw
        .strip_suffix(b"\r\n\r\n")
        .ok_or("no empty line at the end")?;
    let mut lines = text
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    let mut request = lines.next().ok_or("no request line")?;
    while request.is_empty() {
        request = lines.next().ok_or("only empty lines")?;
    }
    let parts: Vec<&[u8]> = request.split(|&b| b == b' ').collect();
    let [method, target, version] = parts[..] else {
        return Err("the request line is not method SP target SP version".into());
    };
    if method.is_empty() || !method.iter().all(|&b| is_tchar(b)) || method == b"CONNECT" {
        return Err("a bad method or CONNECT".into());
    }
    if target.is_empty() || target.iter().any(|&b| b < 0x21 || b == 0x7f) {
        return Err("a bad target".into());
    }
    let version = match version {
        b"HTTP/1.0" => Version::Http10,
        b"HTTP/1.1" => Version::Http11,
        _ => return Err("a version that is not 1.0 or 1.1".into()),
    };
    let (mut cl, mut te, mut host, mut close, mut count) = (Vec::new(), Vec::new(), 0, false, 0);
    for line in lines {
        count += 1;
        if line.is_empty() {
            return Err("an empty line inside the head".into());
        }
        let colon = line
            .iter()
            .position(|&b| b == b':')
            .ok_or("a header line with no colon")?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        if name.is_empty() || !name.iter().all(|&b| is_tchar(b)) {
            return Err(
                "a header name that is not a token (a fold, or a space before the colon)".into(),
            );
        }
        if value.iter().any(|&b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Err("a control byte in a value".into());
        }
        let value = trim(value);
        if name.eq_ignore_ascii_case(b"content-length") {
            cl.push(value);
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            te.push(value);
        } else if name.eq_ignore_ascii_case(b"host") {
            host += 1;
        } else if name.eq_ignore_ascii_case(b"connection") {
            close |= value
                .split(|&b| b == b',')
                .any(|t| trim(t).eq_ignore_ascii_case(b"close"));
        }
    }
    if count > lim.max_headers {
        return Err(format!("{count} header lines, over {}", lim.max_headers));
    }
    let http11 = version == Version::Http11;
    if cl.len() > 1 || te.len() > 1 || (!cl.is_empty() && !te.is_empty()) {
        return Err("more than 1 Content-Length or Transfer-Encoding, or both".into());
    }
    if !te.is_empty() && !http11 {
        return Err("Transfer-Encoding in HTTP/1.0".into());
    }
    if lim.require_host && (host > 1 || (http11 && host == 0)) {
        return Err(format!("{host} Host fields"));
    }
    let body = if let Some(v) = te.first() {
        if !v.eq_ignore_ascii_case(b"chunked") {
            return Err("a Transfer-Encoding that is not chunked".into());
        }
        BodyKind::Chunked
    } else if let Some(v) = cl.first() {
        if v.is_empty() || v.len() > 19 || !v.iter().all(u8::is_ascii_digit) {
            return Err("a Content-Length that is not 1 to 19 digits".into());
        }
        let n: u64 = std::str::from_utf8(v)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or("a Content-Length that is not a number")?;
        if n > lim.max_body {
            return Err("a Content-Length over the body limit".into());
        }
        BodyKind::Length(n)
    } else {
        BodyKind::None
    };
    Ok(Seen {
        version,
        body,
        keep_alive: http11 && !close,
        lines: count,
    })
}

/// The body at stream offset `at` of `data`, read plainly: the `Length` bytes, or the chunk
/// data up to the last chunk and the trailer section (lines up to an empty one). `Ok(None)`: the
/// input ends first. `Ok(Some((body, n)))`: `n` stream bytes hold the body and its framing.
fn read_body(
    data: &[u8],
    at: usize,
    kind: BodyKind,
    lim: &Limits,
) -> Result<Option<(Vec<u8>, usize)>, String> {
    let rest = data.get(at..).ok_or("the body offset is past the input")?;
    match kind {
        BodyKind::None => Ok(Some((Vec::new(), 0))),
        BodyKind::Length(n) => {
            let n = usize::try_from(n).map_err(|e| e.to_string())?;
            Ok(rest.get(..n).map(|b| (b.to_vec(), n)))
        }
        BodyKind::Chunked => {
            let line_end = |s: &[u8]| s.windows(2).position(|w| w == b"\r\n");
            let mut at = 0;
            let mut body = Vec::new();
            loop {
                let s = rest.get(at..).unwrap_or_default();
                let Some(end) = line_end(s) else {
                    return Ok(None);
                };
                let line = &s[..end];
                let digits = line.iter().take_while(|b| b.is_ascii_hexdigit()).count();
                if digits == 0 || digits > 16 {
                    return Err("a chunk size of 0 or more than 16 digits".into());
                }
                let size = u64::from_str_radix(
                    std::str::from_utf8(&line[..digits]).map_err(|e| e.to_string())?,
                    16,
                )
                .map_err(|e| e.to_string())?;
                at += end + 2;
                if size == 0 {
                    break;
                }
                let size = usize::try_from(size).map_err(|e| e.to_string())?;
                let Some(chunk) = rest.get(at..).and_then(|t| t.get(..size)) else {
                    return Ok(None);
                };
                body.extend_from_slice(chunk);
                if body.len() as u64 > lim.max_body {
                    return Err("the chunk data is over the body limit".into());
                }
                at += size;
                match rest.get(at..).unwrap_or_default() {
                    [] | [b'\r'] => return Ok(None),
                    [b'\r', b'\n', ..] => at += 2,
                    _ => return Err("no CR LF after chunk data".into()),
                }
            }
            loop {
                let s = rest.get(at..).unwrap_or_default();
                let Some(end) = line_end(s) else {
                    return Ok(None);
                };
                at += end + 2;
                if end == 0 {
                    return Ok(Some((body, at)));
                }
            }
        }
    }
}

/// The first line of `s`: `Ok(Some((text, n)))`, the text without its CR LF and `n` its length
/// with the CR LF. `Ok(None)`: `s` ends first. A refusal: a bare LF, a CR with no LF after it,
/// or a line that does not end inside `max` bytes.
fn crlf_line(s: &[u8], max: usize) -> Result<Option<(&[u8], usize)>, String> {
    for (i, &b) in s.iter().enumerate() {
        if i >= max {
            return Err(format!("no line end inside {max} bytes"));
        }
        if b == b'\n' {
            return Err(format!("a bare LF at {i}"));
        }
        if b == b'\r' {
            return match s.get(i + 1) {
                None => Ok(None),
                Some(b'\n') if i + 1 < max => Ok(Some((&s[..i], i + 2))),
                Some(b'\n') => Err(format!("no line end inside {max} bytes")),
                Some(_) => Err(format!("a CR with no LF after it at {i}")),
            };
        }
    }
    Ok(None)
}

/// The length of the head at the start of `s`: leading empty lines, the request and header
/// lines, and the empty line at the end, inside `max` bytes. `Ok(None)`: `s` ends first.
fn head_len(s: &[u8], max: usize) -> Result<Option<usize>, String> {
    let mut at = 0;
    let mut seen_line = false;
    loop {
        let rest = s.get(at..).unwrap_or_default();
        let Some((text, n)) = crlf_line(rest, max.saturating_sub(at))? else {
            return Ok(None);
        };
        at += n;
        if !text.is_empty() {
            seen_line = true;
        } else if seen_line {
            return Ok(Some(at));
        }
    }
}

/// How a plain reading of a whole input ends when it finds no refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The input ends inside a message, or between 2 messages.
    NeedMore,
    /// A message without keep-alive ends the connection.
    Close,
}

/// Reads `data` as a stream of requests with the plain checks of this file only (no `Conn`):
/// each head with `rescan`, each body with `read_body`. `Err` names the first refusal. `lim`
/// are the limits in force (after the clamps of `Conn::new`).
pub fn plain_read(data: &[u8], lim: &Limits) -> Result<End, String> {
    let mut at = 0;
    loop {
        let rest = data.get(at..).unwrap_or_default();
        let Some(n) = head_len(rest, lim.max_head)? else {
            return Ok(End::NeedMore);
        };
        let seen = rescan(rest.get(..n).unwrap_or_default(), lim)?;
        let Some((_, m)) = read_body(data, at + n, seen.body, lim)? else {
            return Ok(End::NeedMore);
        };
        at += n + m;
        if !seen.keep_alive {
            return Ok(End::Close);
        }
    }
}
