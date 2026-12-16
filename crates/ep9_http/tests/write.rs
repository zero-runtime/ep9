// ep9 code (R40 W4-3, plan section 6.5).

//! The write side: response head goldens, the fixed answers (node's bytes) and the IMF-fixdate
//! (a slow day-by-day count from 1970 to 2400). Public API only.

use std::time::{Duration, Instant};

use ep9_http::{
    ConnLine, MAX_FIXDATE_SECS, Reject, Response, WriteError, imf_fixdate, reject_bytes,
    timeout_bytes, write_continue, write_head,
};

const DATE: &[u8; 29] = b"Sun, 06 Nov 1994 08:49:37 GMT";

fn head(r: &Response<'_>) -> String {
    let mut out = Vec::new();
    write_head(&mut out, r).unwrap_or_else(|e| panic!("{e:?}"));
    String::from_utf8(out).unwrap_or_else(|e| panic!("{e}"))
}

fn resp<'a>(status: u16, headers: &'a [(&'a [u8], &'a [u8])]) -> Response<'a> {
    Response {
        status,
        headers,
        length: None,
        date: DATE,
        connection: ConnLine::Default,
    }
}

#[test]
fn goldens() {
    let two: &[(&[u8], &[u8])] = &[(b"Content-Type", b"text/plain"), (b"X-A", b"b c")];
    let r = Response {
        length: Some(5),
        connection: ConnLine::KeepAlive { timeout_s: Some(5) },
        ..resp(200, two)
    };
    assert_eq!(
        head(&r),
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nX-A: b c\r\n\
         Date: Sun, 06 Nov 1994 08:49:37 GMT\r\nConnection: keep-alive\r\n\
         Keep-Alive: timeout=5\r\nContent-Length: 5\r\n\r\n"
    );
    let r = Response {
        length: Some(0),
        connection: ConnLine::KeepAlive { timeout_s: None },
        ..resp(200, &[])
    };
    assert_eq!(
        head(&r),
        "HTTP/1.1 200 OK\r\nDate: Sun, 06 Nov 1994 08:49:37 GMT\r\nConnection: keep-alive\r\n\
         Content-Length: 0\r\n\r\n"
    );
    assert_eq!(
        head(&resp(204, &[])),
        "HTTP/1.1 204 No Content\r\nDate: Sun, 06 Nov 1994 08:49:37 GMT\r\n\r\n"
    );
    let r = Response {
        length: Some(9),
        connection: ConnLine::Close,
        ..resp(404, &[])
    };
    assert_eq!(
        head(&r),
        "HTTP/1.1 404 Not Found\r\nDate: Sun, 06 Nov 1994 08:49:37 GMT\r\n\
         Connection: close\r\nContent-Length: 9\r\n\r\n"
    );
    let r = Response {
        length: Some(0),
        ..resp(299, &[])
    };
    assert_eq!(
        head(&r),
        "HTTP/1.1 299 unknown\r\nDate: Sun, 06 Nov 1994 08:49:37 GMT\r\nContent-Length: 0\r\n\r\n"
    );
    // 304 may name a length (RFC 9110 8.6); 0 is a length too.
    let r = Response {
        length: Some(0),
        ..resp(304, &[])
    };
    assert!(head(&r).ends_with("Content-Length: 0\r\n\r\n"));
    // obs-text bytes and HTAB are valid value bytes; a head appends to what `out` holds. No
    // length with close: the body ends at the close.
    let mut out = b"before".to_vec();
    let odd: &[(&[u8], &[u8])] = &[(b"X", b"\x80\tz")];
    let r = Response {
        connection: ConnLine::Close,
        ..resp(999, odd)
    };
    write_head(&mut out, &r).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        out,
        b"beforeHTTP/1.1 999 unknown\r\nX: \x80\tz\r\nDate: Sun, 06 Nov 1994 08:49:37 GMT\r\n\
          Connection: close\r\n\r\n"
    );
}

#[test]
fn each_error_leaves_out_as_it_was() {
    let bad_date = *b"Sun, 06 Nov 1994 08:49:37 GM\n";
    let cases: Vec<(Response<'_>, WriteError)> = vec![
        (resp(99, &[]), WriteError::Status),
        (resp(1000, &[]), WriteError::Status),
        (resp(0, &[]), WriteError::Status),
        (
            Response {
                length: Some(1),
                ..resp(100, &[])
            },
            WriteError::Length,
        ),
        (
            Response {
                length: Some(0),
                ..resp(204, &[])
            },
            WriteError::Length,
        ),
        (
            Response {
                length: Some(0),
                ..resp(199, &[])
            },
            WriteError::Length,
        ),
        (
            resp(200, &[(b"", b"x")]),
            WriteError::HeaderName { index: 0 },
        ),
        (
            resp(200, &[(b"A", b"1"), (b"X Y", b"x")]),
            WriteError::HeaderName { index: 1 },
        ),
        (
            resp(200, &[(b"X:", b"x")]),
            WriteError::HeaderName { index: 0 },
        ),
        (
            resp(200, &[(b"\xc3\xa9", b"x")]),
            WriteError::HeaderName { index: 0 },
        ),
        (
            resp(200, &[(b"Content-Length", b"5")]),
            WriteError::Reserved { index: 0 },
        ),
        (
            resp(200, &[(b"A", b"1"), (b"DATE", b"x")]),
            WriteError::Reserved { index: 1 },
        ),
        (
            resp(200, &[(b"connection", b"close")]),
            WriteError::Reserved { index: 0 },
        ),
        (
            resp(200, &[(b"Keep-Alive", b"timeout=5")]),
            WriteError::Reserved { index: 0 },
        ),
        (
            resp(200, &[(b"Transfer-Encoding", b"chunked")]),
            WriteError::Reserved { index: 0 },
        ),
        (
            resp(200, &[(b"X", b"a\r\nInjected: 1")]),
            WriteError::HeaderValue { index: 0 },
        ),
        (
            resp(200, &[(b"X", b"\0")]),
            WriteError::HeaderValue { index: 0 },
        ),
        (
            resp(200, &[(b"X", b"\x7f")]),
            WriteError::HeaderValue { index: 0 },
        ),
        (
            Response {
                date: &bad_date,
                ..resp(200, &[])
            },
            WriteError::Date,
        ),
    ];
    for (r, want) in cases {
        let mut out = b"kept".to_vec();
        assert_eq!(write_head(&mut out, &r), Err(want), "{r:?}");
        assert_eq!(out, b"kept", "{r:?}");
    }
}

/// A status that has a body, with no length, on a connection that stays open: the client could
/// not find the end of the body (RFC 9112 6.3), so the head is refused. Node closes the
/// connection here (v26.14.0 `lib/internal/http/outgoing.js:621-626`).
#[test]
fn a_body_with_no_length_needs_close() {
    for connection in [
        ConnLine::Default,
        ConnLine::KeepAlive { timeout_s: None },
        ConnLine::KeepAlive { timeout_s: Some(5) },
    ] {
        for status in [200, 201, 205, 299, 404, 500, 999] {
            let r = Response {
                connection,
                ..resp(status, &[])
            };
            let mut out = b"kept".to_vec();
            assert_eq!(write_head(&mut out, &r), Err(WriteError::NoLength), "{r:?}");
            assert_eq!(out, b"kept", "{r:?}");
        }
    }
    // No body by the status (1xx, 204, 304), a length, or a close: written.
    for r in [
        resp(100, &[]),
        resp(103, &[]),
        resp(204, &[]),
        resp(304, &[]),
        Response {
            length: Some(0),
            ..resp(200, &[])
        },
        Response {
            connection: ConnLine::Close,
            ..resp(200, &[])
        },
    ] {
        assert!(write_head(&mut Vec::new(), &r).is_ok(), "{r:?}");
    }
}

/// The fixed answers: 400, 408, 413 and 431 are the bytes of node v26.14.0
/// `lib/internal/http/server.js:1002-1018`; 505 has their form.
#[test]
fn fixed_answers() {
    let want: [(Reject, &[u8]); 4] = [
        (
            Reject::BadRequest,
            b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n",
        ),
        (
            Reject::PayloadTooLarge,
            b"HTTP/1.1 413 Payload Too Large\r\nConnection: close\r\n\r\n",
        ),
        (
            Reject::HeaderTooLarge,
            b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n",
        ),
        (
            Reject::VersionNotSupported,
            b"HTTP/1.1 505 HTTP Version Not Supported\r\nConnection: close\r\n\r\n",
        ),
    ];
    for (r, bytes) in want {
        assert_eq!(reject_bytes(r), bytes, "{r:?}");
    }
    assert_eq!(
        timeout_bytes(),
        b"HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n"
    );
    let mut out = b"x".to_vec();
    write_continue(&mut out);
    assert_eq!(out, b"xHTTP/1.1 100 Continue\r\n\r\n");
}

/// The strings come from `node -e "console.log(new Date(x*1000).toUTCString())"` (node
/// v26.15.0 on the Mac), for each x below.
#[test]
fn fixdate_against_node() {
    for (secs, want) in [
        (0, "Thu, 01 Jan 1970 00:00:00 GMT"),
        (784_111_777, "Sun, 06 Nov 1994 08:49:37 GMT"),
        (951_782_400, "Tue, 29 Feb 2000 00:00:00 GMT"),
        (4_102_444_799, "Thu, 31 Dec 2099 23:59:59 GMT"),
        (68_169_600, "Tue, 29 Feb 1972 00:00:00 GMT"),
        (1_709_164_800, "Thu, 29 Feb 2024 00:00:00 GMT"),
        (253_402_300_799, "Fri, 31 Dec 9999 23:59:59 GMT"),
    ] {
        assert_eq!(&imf_fixdate(secs), want.as_bytes(), "{secs}");
    }
    assert_eq!(MAX_FIXDATE_SECS, 253_402_300_799);
    assert_eq!(
        imf_fixdate(MAX_FIXDATE_SECS + 1),
        imf_fixdate(MAX_FIXDATE_SECS)
    );
}

/// Every day from 1970-01-01 to 2400-12-31 against a slow count: day by day, month by month,
/// with the leap rule and a weekday counter; a different time of day each day.
#[test]
fn fixdate_every_day_1970_to_2400() {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let start = Instant::now();
    let guard = Duration::from_secs(30);
    let mut day: u64 = 0;
    let mut wday = 4; // 1970-01-01 was a Thursday.
    for year in 1970u64..=2400 {
        let leap =
            (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
        for (m, name) in MONTHS.iter().enumerate() {
            let len = match m {
                1 if leap => 29,
                1 => 28,
                3 | 5 | 8 | 10 => 30,
                _ => 31,
            };
            for d in 1..=len {
                if day.is_multiple_of(1000) {
                    assert!(start.elapsed() < guard, "time guard at day {day}");
                }
                let t = (day * 7_919 + 13) % 86_400;
                let want = format!(
                    "{}, {d:02} {name} {year:04} {:02}:{:02}:{:02} GMT",
                    DAYS[wday],
                    t / 3_600,
                    t / 60 % 60,
                    t % 60
                );
                let got = imf_fixdate(day * 86_400 + t);
                assert_eq!(&got, want.as_bytes(), "day {day}");
                day += 1;
                wday = (wday + 1) % 7;
            }
        }
    }
    assert_eq!(day, 157_420);
}
