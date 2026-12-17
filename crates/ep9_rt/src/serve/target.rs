//! The URL of a request of `Ep9.serve` (R40 3.4, fast path F6): the rule of `buildUrl` and
//! `newRequest` of `@hono/node-server` 2.1.13 (MIT), so a program sees the `req.url` that it
//! sees on node. Plain Rust.
//!
//! ```text
//!  target http://… or https://…     the href of the parsed target
//!  target /…   the host and the target need no parse  ─► "http://" + host + target   (no parse)
//!              else the href of the parsed text; the parse must not change the host
//!  any other target (*, a:80)       refused
//!  refused: a backslash in the path, an encoded dot segment, a host that the parse changes, a
//!           text that does not parse ─► 400
//! ```

/// The target, or the host, of a request is refused (a 400 answer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BadTarget;

/// Whether `host` is the host of an `http` href as it is: `[a-z0-9._-]+`, with no port or a port
/// from 1000 on with no leading zero (`reValidHost`: 80 leaves the href, so a short port parses).
fn plain_host(host: &[u8]) -> bool {
    let (name, port) = match host.iter().position(|&b| b == b':') {
        Some(i) => (host.get(..i), host.get(i + 1..)),
        None => (Some(host), None),
    };
    let name_ok = name.is_some_and(|n| {
        !n.is_empty()
            && n.iter()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
    });
    let port_ok = match port {
        None => true,
        Some([first, rest @ ..]) => {
            let digits = rest.iter().all(u8::is_ascii_digit);
            match first {
                b'1'..=b'5' => digits && matches!(rest.len(), 3 | 4),
                b'6'..=b'9' => digits && rest.len() == 3,
                _ => false,
            }
        }
        Some([]) => false,
    };
    name_ok && port_ok
}

/// Whether `b` stays as it is in the path, the query and the fragment of an href, and does not
/// need a look at its neighbours (`reValidRequestUrl`).
fn plain_byte(b: u8) -> bool {
    matches!(
        b,
        b'!' | b'#' | b'$' | b'&'..=b';' | b'=' | b'?'..=b'[' | b']' | b'_' | b'a'..=b'z' | b'~'
    )
}

/// Whether a segment of `target` is `.` or `..` (`reDotSegment`).
fn dot_segment(target: &[u8]) -> bool {
    let mut rest = target;
    while let Some(i) = rest.iter().position(|&b| b == b'/') {
        rest = rest.get(i + 1..).unwrap_or_default();
        let after = match rest {
            [b'.', b'.', after @ ..] | [b'.', after @ ..] => after,
            _ => continue,
        };
        if matches!(after, [] | [b'/' | b'?' | b'#', ..]) {
            return true;
        }
    }
    false
}

/// Whether a segment of `path` is a `.` or `..` with at least one of its dots as `%2e`
/// (`reEncodedDotSegment`).
fn encoded_dot_segment(path: &[u8]) -> bool {
    /// The bytes after one dot (`.` or `%2e`), and whether it was encoded.
    fn dot(s: &[u8]) -> Option<(&[u8], bool)> {
        match s {
            [b'.', rest @ ..] => Some((rest, false)),
            [b'%', b'2', b'e' | b'E', rest @ ..] => Some((rest, true)),
            _ => None,
        }
    }
    let mut rest = path;
    while let Some(i) = rest.iter().position(|&b| b == b'/') {
        rest = rest.get(i + 1..).unwrap_or_default();
        let Some((one, first)) = dot(rest) else {
            continue;
        };
        let (after, encoded) = match dot(one) {
            Some((two, second)) => (two, first || second),
            None => (one, first),
        };
        if encoded && matches!(after, [] | [b'/' | b'#', ..]) {
            return true;
        }
    }
    false
}

/// `validateRequestTarget`: no backslash in the path and no encoded dot segment.
fn check_path(target: &[u8]) -> Result<(), BadTarget> {
    let path = target.split(|&b| b == b'?').next().unwrap_or_default();
    if path.contains(&b'\\') || encoded_dot_segment(path) {
        return Err(BadTarget);
    }
    Ok(())
}

/// Appends `bytes` as text: each byte is the char of its value (node reads a head as Latin-1).
fn push(out: &mut String, bytes: &[u8]) {
    match std::str::from_utf8(bytes) {
        Ok(s) if s.is_ascii() => out.push_str(s),
        _ => out.extend(bytes.iter().map(|&b| char::from(b))),
    }
}

/// `out` = its href.
fn parse(out: &mut String) -> Result<(), BadTarget> {
    let url = ep9_url::parse(out.as_bytes(), None).map_err(|_| BadTarget)?;
    out.clear();
    out.push_str(url.href());
    Ok(())
}

/// Writes the URL of a request for `target` on `host` (the `Host` value) to `out`. No
/// allocation on the fast path when `out` has the room.
pub(super) fn url_of(host: &[u8], target: &[u8], out: &mut String) -> Result<(), BadTarget> {
    out.clear();
    if target.first() != Some(&b'/') {
        if target.starts_with(b"http://") || target.starts_with(b"https://") {
            check_path(target)?;
            push(out, target);
            return parse(out);
        }
        return Err(BadTarget);
    }
    out.push_str("http://");
    push(out, host);
    if plain_host(host) {
        push(out, target);
        if target.iter().all(|&b| plain_byte(b)) && !dot_segment(target) {
            return Ok(());
        }
        check_path(target)?;
        return parse(out);
    }
    check_path(target)?;
    push(out, target);
    let url = ep9_url::parse(out.as_bytes(), None).map_err(|_| BadTarget)?;
    // `host` with no `:<digits>` end, in lower case.
    let name = match host.iter().rposition(|&b| b == b':') {
        Some(i)
            if host
                .get(i + 1..)
                .is_some_and(|p| !p.is_empty() && p.iter().all(u8::is_ascii_digit)) =>
        {
            host.get(..i).unwrap_or_default()
        }
        _ => host,
    };
    if !url.hostname().as_bytes().eq_ignore_ascii_case(name) {
        return Err(BadTarget);
    }
    out.clear();
    out.push_str(url.href());
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::{BadTarget, url_of};

    fn url(host: &str, target: &[u8]) -> Option<String> {
        let mut out = "old".to_string();
        match url_of(host.as_bytes(), target, &mut out) {
            Ok(()) => Some(out),
            Err(BadTarget) => None,
        }
    }

    /// The expected texts are the output of `buildUrl` of `@hono/node-server` 2.1.13 on node.
    #[test]
    fn the_url_of_a_request() {
        let cases: [(&str, &[u8], Option<&str>); 34] = [
            // No parse.
            ("127.0.0.1:3000", b"/", Some("http://127.0.0.1:3000/")),
            (
                "localhost",
                b"/a/b?x=1&y=2",
                Some("http://localhost/a/b?x=1&y=2"),
            ),
            (
                "h.example:65000",
                b"/a.b/..c/.d",
                Some("http://h.example:65000/a.b/..c/.d"),
            ),
            ("127.1:3000", b"/x", Some("http://127.1:3000/x")),
            // A parse of the target.
            ("h:3000", b"/a b", Some("http://h:3000/a%20b")),
            ("h:3000", b"/%41%zz", Some("http://h:3000/%41%zz")),
            ("h:3000", b"/a/../b", Some("http://h:3000/b")),
            ("h:3000", b"/a/..", Some("http://h:3000/")),
            ("h:3000", b"/./b", Some("http://h:3000/b")),
            ("h:3000", b"/a/.?q", Some("http://h:3000/a/?q")),
            ("h:3000", b"/a?\\", Some("http://h:3000/a?\\")),
            ("h:3000", b"/a?/%2e%2e/b", Some("http://h:3000/a?/%2e%2e/b")),
            ("h:3000", b"/\xe9", Some("http://h:3000/%C3%A9")),
            ("h:3000", b"/%2ea", Some("http://h:3000/%2ea")),
            // A parse of the host.
            ("h:80", b"/", Some("http://h/")),
            ("h:443", b"/", Some("http://h:443/")),
            ("LocalHost:3000", b"/A", Some("http://localhost:3000/A")),
            ("[::1]:3000", b"/", Some("http://[::1]:3000/")),
            ("h:60000", b"/", Some("http://h:60000/")),
            // Refused.
            ("h:65536", b"/", None),
            ("127.1:80", b"/", None),
            ("u@h", b"/", None),
            ("h/x", b"/", None),
            ("h x", b"/", None),
            ("\u{e9}.com", b"/", None),
            ("h:3000", b"/a\\b", None),
            ("h:3000", b"/%2e%2e/b", None),
            ("h:3000", b"/a/.%2E", None),
            ("h:3000", b"/%2e", None),
            ("h:3000", b"*", None),
            ("h:3000", b"h:80", None),
            // The absolute form: the Host value is not read.
            ("h:3000", b"http://other/a/../b", Some("http://other/b")),
            ("h:3000", b"https://other:443/", Some("https://other/")),
            ("h:3000", b"http://", None),
        ];
        for (host, target, want) in cases {
            let t = String::from_utf8_lossy(target);
            assert_eq!(url(host, target).as_deref(), want, "{host} {t}");
        }
        assert_eq!(url("h:3000", b""), None);
        assert_eq!(url("h:3000", b"http://h/%2e%2e/"), None);
    }
}
