//! The head: the one-pass line scanner (F1 to F3) and the parse of a whole head or trailer
//! section. Every httparse call of the crate is in this file (R40 OM-6: httparse now, own code
//! later; the hyper fall-back or own code replaces this file only). No httparse type leaves it.

use std::mem::MaybeUninit;

use crate::conn::{Reject, Span, Version};
use crate::limits::Limits;

/// The scan state of one head or trailer section: a byte is read at most 9 times (by the blocks of
/// [`skip_plain`] that hold it, then alone), so a head fed byte by byte costs O(n) (K4).
#[derive(Clone, Copy, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct LineScan {
    /// The next byte to read, from the start of the section.
    pos: usize,
    /// The first byte of the line that is being read.
    line_start: usize,
    /// The byte before `pos` was a CR.
    cr: bool,
    /// A line that is not empty was read (a request line).
    seen_line: bool,
    /// Empty lines before the first line are skipped (F2): a request head. A trailer section
    /// ends at its first empty line.
    skip_leading: bool,
}

/// The result of one scan step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scan {
    /// No end yet, and no refusal: wait for more bytes.
    More,
    /// The section ends after this many bytes (the empty line included).
    End(usize),
    /// Refused.
    Reject(Reject),
}

/// The place of the first CR or LF in `block`.
fn cr_or_lf(block: [u8; 8]) -> Option<usize> {
    const ONES: u64 = u64::from_ne_bytes([0x01; 8]);
    const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
    const CR: u64 = u64::from_ne_bytes([b'\r'; 8]);
    const LF: u64 = u64::from_ne_bytes([b'\n'; 8]);
    // The high bit of each byte of `x` that is 0. A byte above a 0 can have it too (the borrow),
    // so only the lowest one is sure: that is the first byte in memory.
    let zeros = |x: u64| x.wrapping_sub(ONES) & !x & HIGH;
    let x = u64::from_le_bytes(block);
    let hits = zeros(x ^ CR) | zeros(x ^ LF);
    (hits != 0).then(|| hits.trailing_zeros() as usize / 8)
}

/// Goes on from `pos` in blocks of 8 bytes while a block has no CR and no LF: the place of the
/// first one, or a place with fewer than 8 bytes behind it.
fn skip_plain(buf: &[u8], mut pos: usize) -> usize {
    while let Some(block) = buf.get(pos..).and_then(<[u8]>::first_chunk) {
        match cr_or_lf(*block) {
            Some(at) => return pos + at,
            None => pos += block.len(),
        }
    }
    pos
}

impl LineScan {
    /// The scan of a request head (empty lines before the request line are skipped).
    pub(crate) fn head() -> LineScan {
        LineScan {
            pos: 0,
            line_start: 0,
            cr: false,
            seen_line: false,
            skip_leading: true,
        }
    }

    /// The scan of a trailer section (it ends at its first empty line).
    pub(crate) fn trailer() -> LineScan {
        LineScan {
            skip_leading: false,
            ..LineScan::head()
        }
    }

    /// Reads the bytes of `buf` (the section starts at `buf[0]`) from where the last call
    /// stopped. The first decisive byte wins: a bare LF or a CR with no LF after it gives 400
    /// (F1); the end of the section inside `limit` bytes gives `End`; byte `limit + 1` with no
    /// end gives `too_long` (F3).
    ///
    /// The bytes inside a line have no rule here, so they go by in blocks ([`skip_plain`]); the
    /// blocks stay inside `limit`.
    pub(crate) fn scan(&mut self, buf: &[u8], limit: usize, too_long: Reject) -> Scan {
        let inside = buf.get(..limit).unwrap_or(buf);
        loop {
            if !self.cr {
                self.pos = skip_plain(inside, self.pos);
            }
            let Some(&b) = buf.get(self.pos) else {
                return Scan::More;
            };
            if self.pos >= limit {
                return Scan::Reject(too_long);
            }
            self.pos += 1;
            if self.cr {
                if b != b'\n' {
                    return Scan::Reject(Reject::BadRequest);
                }
                self.cr = false;
                let empty = self.pos - self.line_start == 2;
                self.line_start = self.pos;
                if !empty {
                    self.seen_line = true;
                } else if self.seen_line || !self.skip_leading {
                    return Scan::End(self.pos);
                }
            } else if b == b'\r' {
                self.cr = true;
            } else if b == b'\n' {
                return Scan::Reject(Reject::BadRequest);
            }
        }
    }
}

/// The request line of a parsed head, as spans from the start of the head.
#[derive(Clone, Copy, Debug)]
pub(crate) struct HeadParts {
    /// The method token.
    pub(crate) method: Span,
    /// The request target.
    pub(crate) target: Span,
    /// HTTP/1.0 or HTTP/1.1.
    pub(crate) version: Version,
}

/// The span of `part` inside `base` (both are views of the same head). Safe code: the
/// addresses are compared as numbers.
fn span_of(base: &[u8], part: &[u8]) -> Option<Span> {
    let start = (part.as_ptr() as usize).checked_sub(base.as_ptr() as usize)?;
    let end = start.checked_add(part.len())?;
    if end > base.len() {
        return None;
    }
    Some(Span {
        start: u32::try_from(start).ok()?,
        end: u32::try_from(end).ok()?,
    })
}

/// Parses one whole head (`head` ends with its empty line; F1 and F3 already hold): the request
/// line and the header lines, through httparse. Each header is pushed into `out` as the spans
/// of its name and value (value without its leading and trailing SP and HTAB), from the start
/// of `head`. `out` is cleared first; it holds at most `limits.max_headers` entries.
///
/// The errors (F4 to F7, F19, F20): too many headers gives 431; a version of the form
/// `HTTP/<digit>.<digit>` that is not 1.0 or 1.1 gives 505; any other error gives 400. httparse
/// must take the whole head, else 400.
pub(crate) fn parse_head(
    head: &[u8],
    limits: &Limits,
    out: &mut Vec<(Span, Span)>,
) -> Result<HeadParts, Reject> {
    out.clear();
    // Not filled: httparse writes the slots that it gives back.
    let mut slots = [const { MaybeUninit::uninit() }; Limits::MAX_HEADERS];
    let n = limits.max_headers.clamp(1, Limits::MAX_HEADERS);
    let slots = slots.get_mut(..n).ok_or(Reject::BadRequest)?;
    let mut req = httparse::Request::new(&mut []);
    match req.parse_with_uninit_headers(head, slots) {
        Ok(httparse::Status::Complete(len)) if len == head.len() => {}
        Ok(_) => return Err(Reject::BadRequest),
        Err(httparse::Error::TooManyHeaders) => return Err(Reject::HeaderTooLarge),
        Err(httparse::Error::Version) => return Err(version_reject(head)),
        Err(_) => return Err(Reject::BadRequest),
    }
    let method = req.method.ok_or(Reject::BadRequest)?;
    let target = req.path.ok_or(Reject::BadRequest)?;
    let version = match req.version {
        Some(0) => Version::Http10,
        Some(1) => Version::Http11,
        _ => return Err(Reject::BadRequest),
    };
    let method = span_of(head, method.as_bytes()).ok_or(Reject::BadRequest)?;
    let target = span_of(head, target.as_bytes()).ok_or(Reject::BadRequest)?;
    for h in req.headers.iter() {
        let name = span_of(head, h.name.as_bytes()).ok_or(Reject::BadRequest)?;
        let value = span_of(head, h.value).ok_or(Reject::BadRequest)?;
        out.push((name, value));
    }
    Ok(HeadParts {
        method,
        target,
        version,
    })
}

/// F19 and F20 for an httparse version error: the version token is the rest of the request
/// line after the second SP (the method and the target have no SP, as httparse read both).
/// `HTTP/<digit>.<digit>` gives 505 (the only 2 versions httparse takes are 1.0 and 1.1), any
/// other token 400.
fn version_reject(head: &[u8]) -> Reject {
    let mut rest = head;
    while let Some(r) = rest.strip_prefix(b"\r\n") {
        rest = r;
    }
    let line_end = rest
        .windows(2)
        .position(|w| w == b"\r\n")
        .unwrap_or(rest.len());
    let line = rest.get(..line_end).unwrap_or_default();
    let Some(second_sp) = line
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == b' ')
        .nth(1)
        .map(|(i, _)| i)
    else {
        return Reject::BadRequest;
    };
    match line.get(second_sp + 1..) {
        Some(&[b'H', b'T', b'T', b'P', b'/', major, b'.', minor])
            if major.is_ascii_digit() && minor.is_ascii_digit() =>
        {
            Reject::VersionNotSupported
        }
        _ => Reject::BadRequest,
    }
}

/// Parses one whole trailer section (`section` ends with its empty line; F1 and F3 already
/// hold) through httparse, with the header rules of a head (F4 to F7) and the same limit on
/// the field count; the fields are dropped (no trailer API, R40:190).
pub(crate) fn parse_trailers(section: &[u8], limits: &Limits) -> Result<(), Reject> {
    let mut slots = [httparse::EMPTY_HEADER; Limits::MAX_HEADERS];
    let n = limits.max_headers.clamp(1, Limits::MAX_HEADERS);
    let slots = slots.get_mut(..n).ok_or(Reject::BadRequest)?;
    match httparse::parse_headers(section, slots) {
        Ok(httparse::Status::Complete((len, _))) if len == section.len() => Ok(()),
        Ok(_) => Err(Reject::BadRequest),
        Err(httparse::Error::TooManyHeaders) => Err(Reject::HeaderTooLarge),
        Err(_) => Err(Reject::BadRequest),
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn scan_all(input: &[u8], limit: usize) -> Scan {
        LineScan::head().scan(input, limit, Reject::HeaderTooLarge)
    }

    fn scan_bytes(input: &[u8], limit: usize) -> Scan {
        let mut s = LineScan::head();
        for end in 1..=input.len() {
            match s.scan(&input[..end], limit, Reject::HeaderTooLarge) {
                Scan::More => {}
                done => return done,
            }
        }
        Scan::More
    }

    /// The scan byte by byte, with no blocks: what [`LineScan::scan`] must give.
    fn scan_each_byte(s: &mut LineScan, buf: &[u8], limit: usize) -> Scan {
        while let Some(&b) = buf.get(s.pos) {
            if s.pos >= limit {
                return Scan::Reject(Reject::HeaderTooLarge);
            }
            s.pos += 1;
            if s.cr {
                if b != b'\n' {
                    return Scan::Reject(Reject::BadRequest);
                }
                s.cr = false;
                let empty = s.pos - s.line_start == 2;
                s.line_start = s.pos;
                if !empty {
                    s.seen_line = true;
                } else if s.seen_line || !s.skip_leading {
                    return Scan::End(s.pos);
                }
            } else if b == b'\r' {
                s.cr = true;
            } else if b == b'\n' {
                return Scan::Reject(Reject::BadRequest);
            }
        }
        Scan::More
    }

    /// Both scans of `input` in 2 feeds (`cut`): the same results and the same state.
    fn same_scan(start: LineScan, input: &[u8], cut: usize, limit: usize) {
        let (mut a, mut b) = (start, start);
        for part in [&input[..cut], input] {
            let got = a.scan(part, limit, Reject::HeaderTooLarge);
            let want = scan_each_byte(&mut b, part, limit);
            let text = input.escape_ascii();
            assert_eq!(got, want, "{text} cut {cut} limit {limit}");
            if got != Scan::More {
                return;
            }
            assert_eq!(a, b, "{text} cut {cut} limit {limit}");
        }
    }

    #[test]
    fn the_blocks_give_what_the_bytes_give() {
        let start = Instant::now();
        let guard = Duration::from_secs(60);
        // A CR, an LF, both, or a byte that differs from them in 1 bit, at each place of a block.
        for len in 0..=24 {
            assert!(start.elapsed() < guard, "time guard at length {len}");
            for at in 0..=16 {
                for mark in [
                    &b"\r"[..],
                    b"\n",
                    b"\r\n",
                    b"\r\n\r\n",
                    b"\x8d",
                    b"\x8a",
                    b"\x0c\x0b",
                ] {
                    let mut input = vec![b'a'; len];
                    input.splice(at.min(len)..at.min(len), mark.iter().copied());
                    for cut in 0..=input.len() {
                        for limit in [0, at, at + 1, at + 2, input.len(), 100] {
                            same_scan(LineScan::head(), &input, cut, limit);
                            same_scan(LineScan::trailer(), &input, cut, limit);
                        }
                    }
                }
            }
        }
        // Heads of random lines: most end as a head ends, some have a bare CR or LF.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for n in 0..400 {
            assert!(start.elapsed() < guard, "time guard at head {n}");
            let mut input = Vec::new();
            for _ in 0..random(5) {
                for _ in 0..random(20) {
                    input.push(random(256) as u8);
                }
                if random(8) != 0 {
                    input.retain(|b| !b"\r\n".contains(b) || random(40) == 0);
                }
                input.extend_from_slice(b"\r\n");
            }
            input.extend_from_slice(b"\r\nthe body");
            for cut in 0..=input.len() {
                same_scan(LineScan::head(), &input, cut, 1 << 14);
                same_scan(LineScan::head(), &input, input.len(), cut);
                same_scan(LineScan::trailer(), &input, cut, 1 << 14);
            }
        }
    }

    #[test]
    fn the_scan_finds_the_end_once_in_any_cut() {
        for (input, want) in [
            (&b"GET / HTTP/1.1\r\n\r\n"[..], Scan::End(18)),
            (b"\r\n\r\nGET / HTTP/1.1\r\n\r\nrest", Scan::End(22)),
            (b"GET / HTTP/1.1\r\nA: b\r\n\r\n", Scan::End(24)),
            (b"GET / HTTP/1.1\r\nA: b\r\n", Scan::More),
            (b"GET / HTTP/1.1\r", Scan::More),
            (b"GET / HTTP/1.1\n\n", Scan::Reject(Reject::BadRequest)),
            (
                b"GET / HTTP/1.1\r\nA: b\n\r\n",
                Scan::Reject(Reject::BadRequest),
            ),
            (b"GET / HTTP/1.1\rx", Scan::Reject(Reject::BadRequest)),
            (b"\n", Scan::Reject(Reject::BadRequest)),
            (b"\r\r", Scan::Reject(Reject::BadRequest)),
        ] {
            assert_eq!(scan_all(input, 100), want, "{input:?}");
            assert_eq!(scan_bytes(input, 100), want, "{input:?} byte by byte");
        }
    }

    #[test]
    fn the_limit_counts_the_whole_head() {
        // 18 bytes: a limit of 18 takes it, 17 refuses it at byte 18.
        let head = b"GET / HTTP/1.1\r\n\r\n";
        assert_eq!(scan_all(head, 18), Scan::End(18));
        assert_eq!(scan_all(head, 17), Scan::Reject(Reject::HeaderTooLarge));
        assert_eq!(scan_bytes(head, 17), Scan::Reject(Reject::HeaderTooLarge));
        // A bare LF inside the limit wins over the limit; one past it does not.
        assert_eq!(scan_all(b"GET\n", 4), Scan::Reject(Reject::BadRequest));
        assert_eq!(scan_all(b"GET\n", 3), Scan::Reject(Reject::HeaderTooLarge));
        // Leading empty lines count.
        assert_eq!(
            scan_all(b"\r\nGET / HTTP/1.1\r\n\r\n", 19),
            Scan::Reject(Reject::HeaderTooLarge)
        );
    }

    #[test]
    fn a_trailer_section_ends_at_its_first_empty_line() {
        let mut s = LineScan::trailer();
        assert_eq!(s.scan(b"\r\nX", 100, Reject::HeaderTooLarge), Scan::End(2));
        let mut s = LineScan::trailer();
        assert_eq!(
            s.scan(b"X: y\r\n\r\n", 100, Reject::HeaderTooLarge),
            Scan::End(8)
        );
    }

    fn parse(head: &[u8]) -> Result<(HeadParts, Vec<(Span, Span)>), Reject> {
        let mut out = Vec::new();
        parse_head(head, &Limits::default(), &mut out).map(|p| (p, out))
    }

    fn text(head: &[u8], s: Span) -> &[u8] {
        &head[s.start as usize..s.end as usize]
    }

    #[test]
    fn parse_head_gives_spans_into_the_head() {
        let head = b"\r\nPOST /a?b HTTP/1.0\r\nHost: x\r\nX-E:\r\nX-T: \t v \t\r\n\r\n";
        let (p, h) = parse(head).unwrap();
        assert_eq!(text(head, p.method), b"POST");
        assert_eq!(text(head, p.target), b"/a?b");
        assert_eq!(p.version, Version::Http10);
        let got: Vec<(&[u8], &[u8])> = h
            .iter()
            .map(|&(n, v)| (text(head, n), text(head, v)))
            .collect();
        assert_eq!(
            got,
            vec![(&b"Host"[..], &b"x"[..]), (b"X-E", b""), (b"X-T", b"v")]
        );
    }

    #[test]
    fn parse_head_maps_the_errors() {
        let bad = Some(Reject::BadRequest);
        for (head, want) in [
            (
                &b"GET / HTTP/1.2\r\n\r\n"[..],
                Some(Reject::VersionNotSupported),
            ),
            (b"GET / HTTP/2.0\r\n\r\n", Some(Reject::VersionNotSupported)),
            (b"GET / HTTP/1\r\n\r\n", bad),
            (b"GET / HTTPS/1.1\r\n\r\n", bad),
            (b"GET / http/1.1\r\n\r\n", bad),
            (b"GET / HTTP/1.1x\r\n\r\n", bad),
            (b"GET / HTTP/1.2 \r\n\r\n", bad),
            (b"GET  / HTTP/1.1\r\n\r\n", bad),
            (b"GET / HTTP/1.1\r\n A: b\r\n\r\n", bad),
            (b"GET / HTTP/1.1\r\nA : b\r\n\r\n", bad),
            (b"GET / HTTP/1.1\r\nA\t: b\r\n\r\n", bad),
            (b"GET / HTTP/1.1\r\nA(: b\r\n\r\n", bad),
            (b"GET / HTTP/1.1\r\n: b\r\n\r\n", bad),
            (b"GET / HTTP/1.1\r\nA: b\x00c\r\n\r\n", bad),
            (b"GET / HTTP/1.1\r\nA: b\x7fc\r\n\r\n", bad),
        ] {
            assert_eq!(
                parse(head).err(),
                want,
                "{:?}",
                String::from_utf8_lossy(head)
            );
        }
        assert!(parse(b"GET / HTTP/1.1\r\nA: b\x80c\r\n\r\n").is_ok());
        assert!(parse(b"GET / HTTP/1.1\r\nA: b\tc\r\n\r\n").is_ok());
    }

    #[test]
    fn parse_head_counts_the_header_lines() {
        let mut head = b"GET / HTTP/1.1\r\n".to_vec();
        for _ in 0..100 {
            head.extend_from_slice(b"A: b\r\n");
        }
        let mut more = head.clone();
        head.extend_from_slice(b"\r\n");
        more.extend_from_slice(b"A: b\r\n\r\n");
        assert_eq!(parse(&head).map(|(_, h)| h.len()), Ok(100));
        assert_eq!(parse(&more).err(), Some(Reject::HeaderTooLarge));
        let mut out = Vec::new();
        let few = Limits {
            max_headers: 2,
            ..Limits::default()
        };
        assert_eq!(
            parse_head(
                b"GET / HTTP/1.1\r\nA: b\r\nA: b\r\nA: b\r\n\r\n",
                &few,
                &mut out
            )
            .err(),
            Some(Reject::HeaderTooLarge)
        );
    }

    #[test]
    fn parse_trailers_uses_the_head_rules() {
        let l = Limits::default();
        assert_eq!(parse_trailers(b"\r\n", &l), Ok(()));
        assert_eq!(parse_trailers(b"X: y\r\nZ: w\r\n\r\n", &l), Ok(()));
        assert_eq!(
            parse_trailers(b" X: y\r\n\r\n", &l),
            Err(Reject::BadRequest)
        );
        assert_eq!(
            parse_trailers(b"X : y\r\n\r\n", &l),
            Err(Reject::BadRequest)
        );
        let few = Limits {
            max_headers: 1,
            ..Limits::default()
        };
        assert_eq!(
            parse_trailers(b"X: y\r\nZ: w\r\n\r\n", &few),
            Err(Reject::HeaderTooLarge)
        );
    }
}
