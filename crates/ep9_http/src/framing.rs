//! The framing rules of a parsed head (F8 to F12, F18, F21), the `Connection` tokens and the
//! `Expect: 100-continue` line.

use crate::conn::{BodyKind, Method, Reject, Span, Version};
use crate::limits::Limits;

/// What the framing rules decide for one head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Framing {
    /// The method (never `CONNECT`: F21).
    pub(crate) method: Method,
    /// None, a length or chunked.
    pub(crate) body: BodyKind,
    /// The connection stays open after the answer.
    pub(crate) keep_alive: bool,
    /// HTTP/1.1 with one `Expect: 100-continue` field.
    pub(crate) expect_continue: bool,
}

/// `s` without its leading and trailing SP and HTAB (OWS).
fn trim_ows(s: &[u8]) -> &[u8] {
    let ows = |b: &u8| *b == b' ' || *b == b'\t';
    let start = s.iter().position(|b| !ows(b)).unwrap_or(s.len());
    let end = s.iter().rposition(|b| !ows(b)).map_or(start, |i| i + 1);
    s.get(start..end).unwrap_or_default()
}

/// The method of a method token: case-sensitive (`get` is `Other`); `None` for `CONNECT`.
fn method_of(token: &[u8]) -> Option<Method> {
    Some(match token {
        b"GET" => Method::Get,
        b"HEAD" => Method::Head,
        b"POST" => Method::Post,
        b"PUT" => Method::Put,
        b"DELETE" => Method::Delete,
        b"OPTIONS" => Method::Options,
        b"PATCH" => Method::Patch,
        b"TRACE" => Method::Trace,
        b"CONNECT" => return None,
        _ => Method::Other,
    })
}

/// The value of a `Content-Length` field: 1 to 19 ASCII digits, nothing else (F9).
fn content_length(value: &[u8]) -> Option<u64> {
    let v = trim_ows(value);
    if v.is_empty() || v.len() > 19 || !v.iter().all(u8::is_ascii_digit) {
        return None;
    }
    // 19 digits fit a u64 (its maximum has 20).
    Some(v.iter().fold(0u64, |n, &d| n * 10 + u64::from(d - b'0')))
}

/// Applies the framing rules to the head `head` (the bytes the spans point into), its method
/// token, version and header spans. The order of the checks is fixed, so one head always gives
/// the same answer: F21, F12, F8, F11, F9, F18, then F10 (the only 413), so every 400 comes
/// before the 413.
pub(crate) fn framing(
    head: &[u8],
    method: Span,
    version: Version,
    headers: &[(Span, Span)],
    limits: &Limits,
) -> Result<Framing, Reject> {
    let bytes = |s: Span| head.get(s.range()).unwrap_or_default();
    let method = method_of(bytes(method)).ok_or(Reject::BadRequest)?;
    let mut cl_count = 0usize;
    let mut cl_value: Option<u64> = None;
    let mut te_count = 0usize;
    let mut te_chunked = false;
    let mut host_count = 0usize;
    let mut close = false;
    let mut expect_count = 0usize;
    let mut expect_continue = false;
    for &(name, value) in headers {
        let name = bytes(name);
        let value = bytes(value);
        if name.eq_ignore_ascii_case(b"content-length") {
            cl_count += 1;
            cl_value = content_length(value);
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            te_count += 1;
            te_chunked = trim_ows(value).eq_ignore_ascii_case(b"chunked");
        } else if name.eq_ignore_ascii_case(b"host") {
            host_count += 1;
        } else if name.eq_ignore_ascii_case(b"connection") {
            close |= value
                .split(|&b| b == b',')
                .any(|t| trim_ows(t).eq_ignore_ascii_case(b"close"));
        } else if name.eq_ignore_ascii_case(b"expect") {
            expect_count += 1;
            expect_continue = trim_ows(value).eq_ignore_ascii_case(b"100-continue");
        }
    }
    let http11 = version == Version::Http11;
    // F12: no Transfer-Encoding in HTTP/1.0.
    if te_count > 0 && !http11 {
        return Err(Reject::BadRequest);
    }
    // F8: not both.
    if te_count > 0 && cl_count > 0 {
        return Err(Reject::BadRequest);
    }
    // F11: one field, the value `chunked`.
    if te_count > 1 || (te_count == 1 && !te_chunked) {
        return Err(Reject::BadRequest);
    }
    // F9: at most one Content-Length, 1 to 19 digits.
    if cl_count > 1 || (cl_count == 1 && cl_value.is_none()) {
        return Err(Reject::BadRequest);
    }
    // F18: the Host count.
    if limits.require_host && (host_count > 1 || (http11 && host_count == 0)) {
        return Err(Reject::BadRequest);
    }
    let body = if te_count == 1 {
        BodyKind::Chunked
    } else if let Some(n) = cl_value {
        // F10: refused at the head, before the body comes.
        if n > limits.max_body {
            return Err(Reject::PayloadTooLarge);
        }
        BodyKind::Length(n)
    } else {
        BodyKind::None
    };
    Ok(Framing {
        method,
        body,
        keep_alive: http11 && !close,
        expect_continue: http11 && expect_count == 1 && expect_continue,
    })
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// The framing of a request line `GET / <version>` and the given header lines.
    fn frame(version: Version, lines: &[&str], limits: &Limits) -> Result<Framing, Reject> {
        let mut head = Vec::new();
        let mut spans = Vec::new();
        head.extend_from_slice(b"GET");
        let method = Span { start: 0, end: 3 };
        for line in lines {
            let (n, v) = line.split_once(':').unwrap();
            let start = head.len() as u32;
            head.extend_from_slice(n.as_bytes());
            let name = Span {
                start,
                end: head.len() as u32,
            };
            let start = head.len() as u32;
            head.extend_from_slice(v.as_bytes());
            let value = Span {
                start,
                end: head.len() as u32,
            };
            spans.push((name, value));
        }
        framing(&head, method, version, &spans, limits)
    }

    fn f11(lines: &[&str]) -> Result<Framing, Reject> {
        frame(Version::Http11, lines, &Limits::default())
    }

    #[test]
    fn the_body_kind() {
        assert_eq!(f11(&["Host:a"]).unwrap().body, BodyKind::None);
        assert_eq!(
            f11(&["Host:a", "content-LENGTH:0"]).unwrap().body,
            BodyKind::Length(0)
        );
        assert_eq!(
            f11(&["Host:a", "Content-Length: 12 "]).unwrap().body,
            BodyKind::Length(12)
        );
        assert_eq!(
            f11(&["Host:a", "Transfer-Encoding:Chunked"]).unwrap().body,
            BodyKind::Chunked
        );
        assert_eq!(
            f11(&["Host:a", "Transfer-Encoding: chunked\t"])
                .unwrap()
                .body,
            BodyKind::Chunked
        );
        assert_eq!(
            f11(&["Host:a", "Content-Length:1048576"]).unwrap().body,
            BodyKind::Length(1 << 20)
        );
        assert_eq!(
            f11(&["Host:a", "Content-Length:1048577"]),
            Err(Reject::PayloadTooLarge)
        );
        assert_eq!(
            f11(&["Host:a", "Content-Length:9999999999999999999"]),
            Err(Reject::PayloadTooLarge)
        );
    }

    #[test]
    fn the_400_rules() {
        let bad = Err(Reject::BadRequest);
        for lines in [
            &["Host:a", "Content-Length:1", "Transfer-Encoding:chunked"][..],
            &["Host:a", "Transfer-Encoding:chunked", "Content-Length:1"],
            &["Host:a", "Content-Length:1", "Content-Length:2"],
            &["Host:a", "Content-Length:5", "Content-Length:5"],
            &["Host:a", "Content-Length:5, 5"],
            &["Host:a", "Content-Length:+5"],
            &["Host:a", "Content-Length:-1"],
            &["Host:a", "Content-Length:5 x"],
            &["Host:a", "Content-Length:"],
            &["Host:a", "Content-Length:10000000000000000000"],
            &["Host:a", "Transfer-Encoding:chunked, chunked"],
            &["Host:a", "Transfer-Encoding:gzip, chunked"],
            &["Host:a", "Transfer-Encoding:identity"],
            &[
                "Host:a",
                "Transfer-Encoding:chunked",
                "Transfer-Encoding:chunked",
            ],
            &["Host:a", "Transfer-Encoding:chunkedchunked"],
            &[],
            &["Host:a", "host:b"],
            &[
                "Host:a",
                "Content-Length:99999999",
                "Transfer-Encoding:chunked",
            ],
        ] {
            assert_eq!(f11(lines), bad, "{lines:?}");
        }
        let l = Limits::default();
        assert_eq!(
            frame(Version::Http10, &["Transfer-Encoding:chunked"], &l),
            bad
        );
        assert_eq!(frame(Version::Http10, &["Host:a", "Host:a"], &l), bad);
        assert!(frame(Version::Http10, &[], &l).is_ok());
        let off = Limits {
            require_host: false,
            ..Limits::default()
        };
        assert!(frame(Version::Http11, &[], &off).is_ok());
        assert!(frame(Version::Http11, &["Host:a", "Host:b"], &off).is_ok());
    }

    #[test]
    fn connect_is_refused_and_methods_are_case_sensitive() {
        assert_eq!(method_of(b"CONNECT"), None);
        assert_eq!(method_of(b"GET"), Some(Method::Get));
        assert_eq!(method_of(b"get"), Some(Method::Other));
        assert_eq!(method_of(b"PROPFIND"), Some(Method::Other));
    }

    #[test]
    fn keep_alive_and_expect() {
        let l = Limits::default();
        assert!(f11(&["Host:a"]).unwrap().keep_alive);
        assert!(!f11(&["Host:a", "Connection: close"]).unwrap().keep_alive);
        assert!(
            !f11(&["Host:a", "Connection: keep-alive, CLOSE"])
                .unwrap()
                .keep_alive
        );
        assert!(
            !f11(&["Host:a", "Connection: keep-alive", "Connection:close"])
                .unwrap()
                .keep_alive
        );
        assert!(
            f11(&["Host:a", "Connection: closed, x"])
                .unwrap()
                .keep_alive
        );
        assert!(
            !frame(Version::Http10, &["Connection: keep-alive"], &l)
                .unwrap()
                .keep_alive
        );
        assert!(
            f11(&["Host:a", "Expect: 100-Continue"])
                .unwrap()
                .expect_continue
        );
        assert!(!f11(&["Host:a", "Expect: foo"]).unwrap().expect_continue);
        assert!(
            !f11(&["Host:a", "Expect: 100-continue", "Expect: 100-continue"])
                .unwrap()
                .expect_continue
        );
        assert!(
            !frame(Version::Http10, &["Expect: 100-continue"], &l)
                .unwrap()
                .expect_continue
        );
    }
}
