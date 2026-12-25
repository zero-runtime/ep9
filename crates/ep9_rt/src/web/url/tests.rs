//! Unit tests of the 7 host functions of `lib/url.js` (research 38 phases U4 and U4b), each on a
//! fresh runtime: the host functions are called as `lib/url.js` calls them, with a holder array
//! of 9 numbers, and their results are checked against `ep9_url` itself (and node's table for
//! `pathToFileURL`).
//!
//! - `parse_*`: the href and the 9 numbers; the input string itself back when the href equals
//!   its ASCII text (0 allocations, node's `reuse_input`); the Latin-1 and UTF-16 paths (a lone
//!   surrogate becomes U+FFFD, as node's `Utf8Value`); undefined for a bad input or a bad base,
//!   with the holder left as it was.
//! - `can_parse_*`: `URL.canParse`, with and without a base, on each string path; the kept base.
//! - `update_*`: each of the 10 actions; `false` for a refused value and for an href that does
//!   not parse; a `TypeError` for an action outside 0..9.
//! - `scratch_*`: a huge input does not keep its scratch memory.
//! - `record_*`: the record's brand checks and `is_uncloneable` (with the URLPattern entry of
//!   phase U6c).
//! - `path_*` (phase U4b): node's `EncodePathChars` table on all 128 ASCII bytes, and
//!   `n.pathToFileURL` (the posix and Windows forms, a UNC host, the 2 failures).
//! - `domain_*`: `n.domainToASCII` and `n.domainToUnicode` (node's hostname setter on `ws://x`).
//! - `origin_*`: `n.getOrigin`.
//! - `node_url_*`: the `node:url` object of the record, and a broken record.
//! - R39 ticket A-1: the host object keeps its 18 functions in both builds; the default build
//!   has no global `ep9UrlBench`; with the cargo feature `url-bench`, `mod bench` tests its 4
//!   steps (`bench.rs`) against `n.parse`.
//! - R39 ticket A-3 P0: the 9 numbers on each holder form (the Set of each index in order with
//!   throw true: the stop at the first one that fails, the JS of a setter or a trap at its
//!   index), and the href strings (ASCII text equal to `ep9_url`'s href).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::{Arc, Mutex};

use ep9_vm::{Cx, JsObject, JsResult, Local};

use super::{
    BASE_KEEP, FileUrl, LAST_BASE, NODE_URL, PATH_ESCAPES, SCRATCH, SCRATCH_KEEP,
    encode_path_chars, host_object, is_uncloneable, make_node_url, path_to_file_url,
};
use crate::options::{RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// The omitted value of an offset or the port (ada `url_components::omitted`).
const OMITTED: f64 = 4_294_967_295.0;

/// Runs `f` with a cx, K and the host object `n` of a new runtime (this thread's only one).
fn with_n<T>(
    f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>, Local<'s, JsObject>) -> JsResult<T>,
) -> T {
    let opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate()
        .with_cx(|cx| {
            let k = crate::keep::of_global(cx)?;
            let n = host_object(cx, k)?;
            f(cx, k, n)
        })
        .unwrap_or_else(|e| panic!("uncaught: {}", e.message))
}

/// The value of the expression `src`.
fn eval<'s>(cx: &mut Cx<'s>, src: &str) -> JsResult<Local<'s>> {
    cx.evaluate_script(&format!("globalThis.__url_test = ({src});"), "url-test")?;
    let g = cx.global();
    cx.get(g, "__url_test")
}

fn holder<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    Ok(eval(cx, "[0, 0, 0, 0, 0, 0, 0, 0, 0]")?
        .as_object()
        .expect("an array"))
}

fn call_n<'s>(
    cx: &mut Cx<'s>,
    n: Local<'s, JsObject>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get(n, name)?;
    cx.call(f, Local::undefined(), args)
}

/// Whether `r` is a throw; the exception is taken (the test goes on with no pending one).
fn threw<'s>(cx: &mut Cx<'s>, r: JsResult<Local<'s>>) -> JsResult<bool> {
    match r {
        Ok(_) => Ok(false),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(true)
        }
    }
}

fn s<'s>(cx: &mut Cx<'s>, text: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(text)?.into())
}

fn text<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    assert!(v.is_string(), "a string, not {:?}", v.as_number());
    cx.to_rust_string(v)
}

/// The 9 values of the holder.
fn values<'s>(cx: &mut Cx<'s>, out: Local<'s, JsObject>) -> JsResult<Vec<f64>> {
    let mut v = Vec::new();
    for i in 0..9 {
        v.push(cx.get_index(out, i)?.as_number().expect("a number"));
    }
    Ok(v)
}

/// The 9 numbers of `href` from `ep9_url` itself.
fn expected(href: &str) -> Vec<f64> {
    let u = ep9_url::parse(href.as_bytes(), None).expect("the href parses");
    let c = u.components();
    [
        c.protocol_end,
        c.username_end,
        c.host_start,
        c.host_end,
        c.port,
        c.pathname_start,
        c.search_start,
        c.hash_start,
        u.scheme_type() as u32,
    ]
    .iter()
    .map(|&x| f64::from(x))
    .collect::<Vec<f64>>()
}

#[test]
fn parse_gives_the_href_and_the_9_numbers() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let input = s(cx, "HTTPS://user:pass@example.com:8080/a/../b?q=1#h")?;
        let r = call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        let href = text(cx, r)?;
        assert_eq!(href, "https://user:pass@example.com:8080/b?q=1#h");
        let v = values(cx, out)?;
        assert_eq!(v, expected(&href));
        assert_eq!(v[4], 8080.0, "the port");
        assert_eq!(v[8], 2.0, "scheme_type HTTPS");
        // No port, no search, no hash: the omitted value.
        let input = s(cx, "file:///x")?;
        call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        let v = values(cx, out)?;
        assert_eq!((v[4], v[6], v[7], v[8]), (OMITTED, OMITTED, OMITTED, 6.0));
        Ok(())
    });
}

#[test]
fn parse_with_a_base() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let input = s(cx, "../c?x#y")?;
        let base = s(cx, "http://example.org/a/b/")?;
        let r = call_n(cx, n, "parse", &[input, base, out.into()])?;
        let href = text(cx, r)?;
        assert_eq!(href, "http://example.org/a/c?x#y");
        assert_eq!(values(cx, out)?, expected(&href));
        // A base that is not a string is no base (node reads a string only).
        let r = call_n(cx, n, "parse", &[input, Local::number(1.0), out.into()])?;
        assert!(r.is_undefined());
        Ok(())
    });
}

#[test]
fn parse_gives_back_the_input_string_when_it_is_the_href() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let input = s(cx, "https://example.com/path?search=1")?;
        let r = call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        assert!(r.is_same_bits(&input), "the input string itself");
        // Not the same text: a new string.
        let input = s(cx, "https://example.com")?;
        let r = call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        assert!(!r.is_same_bits(&input));
        assert_eq!(text(cx, r)?, "https://example.com/");
        Ok(())
    });
}

#[test]
fn parse_reads_latin1_and_utf16_strings() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        // A Latin-1 string with a byte above 0x7F: UTF-8, then percent-encoded.
        let input = s(cx, "http://example.com/\u{e9}")?;
        let r = call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        assert_eq!(text(cx, r)?, "http://example.com/%C3%A9");
        // A UTF-16 string with a lone surrogate: U+FFFD (node's Utf8Value).
        let units: Vec<u16> = "http://example.com/"
            .encode_utf16()
            .chain([0xD800, 0x41])
            .collect::<Vec<u16>>();
        let input: Local<'_> = cx.new_string_utf16(&units)?.into();
        let r = call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        assert_eq!(text(cx, r)?, "http://example.com/%EF%BF%BDA");
        // A non-ASCII host: the IDNA step.
        let input = s(cx, "http://\u{4f60}\u{597d}.example/")?;
        let r = call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        assert_eq!(text(cx, r)?, "http://xn--6qq79v.example/");
        // A UTF-16 base.
        let base = s(cx, "http://example.com/\u{4f60}/")?;
        let input = s(cx, "x")?;
        let r = call_n(cx, n, "parse", &[input, base, out.into()])?;
        assert_eq!(text(cx, r)?, "http://example.com/%E4%BD%A0/x");
        Ok(())
    });
}

#[test]
fn parse_failure_gives_undefined_and_keeps_the_holder() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let good = s(cx, "ws://h:1/p")?;
        call_n(cx, n, "parse", &[good, Local::undefined(), out.into()])?;
        let before = values(cx, out)?;
        for (input, base) in [
            ("not a url", None),
            ("x", Some("not a base")),
            ("http://[::1", None),
        ] {
            let i = s(cx, input)?;
            let b = match base {
                Some(b) => s(cx, b)?,
                None => Local::undefined(),
            };
            let r = call_n(cx, n, "parse", &[i, b, out.into()])?;
            assert!(r.is_undefined(), "{input} against {base:?}");
            assert_eq!(values(cx, out)?, before, "the holder after {input}");
        }
        // The input must be a string (lib/url.js converts it).
        let f = cx.get(n, "parse")?;
        let r = cx.call(f, Local::undefined(), &[Local::number(1.0)]);
        assert!(threw(cx, r)?);
        Ok(())
    });
}

#[test]
fn can_parse_with_and_without_a_base() {
    with_n(|cx, _k, n| {
        let missing = eval(cx, "() => { throw new RangeError('missing') }")?;
        let can_parse = call_n(cx, n, "canParseMethod", &[missing])?;
        let cases: [(&str, Option<&str>, bool); 7] = [
            ("https://example.com", None, true),
            ("/a", None, false),
            ("/a", Some("https://example.com"), true),
            ("/a", Some("not a base"), false),
            ("http://\u{4f60}\u{597d}.example", None, true),
            ("http://example.com/\u{e9}", None, true),
            ("http://exa mple.com", None, false),
        ];
        for (input, base, want) in cases {
            let i = s(cx, input)?;
            let r = match base {
                Some(b) => {
                    let b = s(cx, b)?;
                    cx.call(can_parse, Local::undefined(), &[i, b])?
                }
                None => cx.call(can_parse, Local::undefined(), &[i])?,
            };
            assert!(
                r.is_same_bits(&Local::boolean(want)),
                "{input} against {base:?}"
            );
        }
        // A lone surrogate is U+FFFD: still a URL.
        let units: Vec<u16> = "http://a/"
            .encode_utf16()
            .chain([0xDC00])
            .collect::<Vec<u16>>();
        let i: Local<'_> = cx.new_string_utf16(&units)?.into();
        let r = cx.call(can_parse, Local::undefined(), &[i])?;
        assert!(r.is_same_bits(&Local::boolean(true)));
        // ToString of both arguments, the URL first; an undefined base is none.
        let r = eval(
            cx,
            "(f) => { const log = []; const o = (s) => ({ toString() { log.push(s); return s; } }); \
             const threw = (g) => { try { return g(); } catch (e) { return e.message; } }; \
             return [f(o('/a'), o('http://h/')), f(o('http://h/'), undefined), f('http://h/', null), \
             f(1), f('1', 'http://h/'), log.join(), threw(() => f()), threw(() => f('/a', Symbol())), \
             f.name, f.length, 'prototype' in f].join(' | '); }",
        )?;
        let r = cx.call(r, Local::undefined(), &[can_parse])?;
        assert_eq!(
            text(cx, r)?,
            "true | true | false | false | true | /a,http://h/,http://h/ | missing | \
             Cannot convert a Symbol value to a string | canParse | 1 | false"
        );
        // The function needs its thrower.
        let f = cx.get(n, "canParseMethod")?;
        let r = cx.call(f, Local::undefined(), &[]);
        assert!(threw(cx, r)?);
        Ok(())
    });
}

/// The URL of the last base stays for the next parse (`with_base`): the results do not depend on what
/// it holds, a base that does not parse leaves it, and a long base is not kept.
#[test]
fn the_kept_base_changes_no_result() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let long = format!("http://long/{}/", "x".repeat(BASE_KEEP));
        let kept = || LAST_BASE.with(|c| String::from_utf8_lossy(&c.borrow().text).into_owned());
        let rows: [(&str, Option<&str>, &str); 8] = [
            ("http://a/b/c", Some("http://a/b/d"), "http://a/b/c"),
            ("http://a/b/c?q", Some("http://a/b/d"), "http://a/b/c?q"),
            ("bad", None, "http://a/b/c?q"),
            ("http://a/b/c?q", Some("http://a/b/d"), "http://a/b/c?q"),
            (&long, Some(&format!("{long}d")), "http://a/b/c?q"),
            ("http://\u{e9}/", Some("http://xn--9ca/d"), "http://\u{e9}/"),
            // A base with an opaque path parses, and "d" has no meaning against it.
            ("mailto:x", None, "mailto:x"),
            ("http://a/b/c", Some("http://a/b/d"), "http://a/b/c"),
        ];
        for (base, want, after) in rows {
            let input = s(cx, "d")?;
            let b = s(cx, base)?;
            let r = call_n(cx, n, "parse", &[input, b, out.into()])?;
            match want {
                Some(want) => assert_eq!(text(cx, r)?, want, "{base}"),
                None => assert!(r.is_undefined(), "{base}"),
            }
            assert_eq!(kept(), after, "after {base}");
        }
        Ok(())
    });
}

#[test]
fn update_runs_the_setter_of_each_action() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let base = "https://user:pass@example.com:8080/p/q?s=1#h";
        let cases: [(u32, &str, &str); 10] = [
            (0, "http", "http://user:pass@example.com:8080/p/q?s=1#h"),
            (
                1,
                "example.org:99",
                "https://user:pass@example.org:99/p/q?s=1#h",
            ),
            (
                2,
                "example.net",
                "https://user:pass@example.net:8080/p/q?s=1#h",
            ),
            (3, "443", "https://user:pass@example.com/p/q?s=1#h"),
            (4, "me", "https://me:pass@example.com:8080/p/q?s=1#h"),
            (5, "", "https://user@example.com:8080/p/q?s=1#h"),
            (6, "/a b", "https://user:pass@example.com:8080/a%20b?s=1#h"),
            (7, "?t=2", "https://user:pass@example.com:8080/p/q?t=2#h"),
            (8, "", "https://user:pass@example.com:8080/p/q?s=1"),
            (9, "ftp://x/", "ftp://x/"),
        ];
        for (action, value, want) in cases {
            let href = s(cx, base)?;
            let v = s(cx, value)?;
            let r = call_n(
                cx,
                n,
                "update",
                &[href, Local::number(f64::from(action)), v, out.into()],
            )?;
            assert_eq!(text(cx, r)?, want, "action {action} = {value:?}");
            assert_eq!(
                values(cx, out)?,
                expected(want),
                "the holder of action {action}"
            );
        }
        Ok(())
    });
}

#[test]
fn update_gives_false_for_a_refused_value_or_a_bad_href() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let refused: [(&str, u32, &str); 5] = [
            ("https://example.com/", 0, "1nvalid"),
            ("https://example.com/", 3, "99999"),
            ("mailto:x", 2, "example.com"),
            ("https://example.com/", 9, "not a url"),
            ("file:///x", 4, "user"),
        ];
        for (href, action, value) in refused {
            let h = s(cx, href)?;
            let v = s(cx, value)?;
            let r = call_n(
                cx,
                n,
                "update",
                &[h, Local::number(f64::from(action)), v, out.into()],
            )?;
            assert!(
                r.is_same_bits(&Local::boolean(false)),
                "{href} action {action} = {value}"
            );
        }
        // An href that does not parse (lib/url.js can hold one: node's flow).
        let h = s(cx, "not a url")?;
        let v = s(cx, "x")?;
        let r = call_n(cx, n, "update", &[h, Local::number(8.0), v, out.into()])?;
        assert!(r.is_same_bits(&Local::boolean(false)));
        // No change: the href string itself.
        let h = s(cx, "https://example.com/p")?;
        let v = s(cx, "/p")?;
        let r = call_n(cx, n, "update", &[h, Local::number(6.0), v, out.into()])?;
        assert!(r.is_same_bits(&h));
        Ok(())
    });
}

#[test]
fn update_takes_only_the_10_actions() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let f = cx.get(n, "update")?;
        for action in [
            Local::number(10.0),
            Local::number(-1.0),
            Local::number(1.5),
            Local::undefined(),
        ] {
            let h = s(cx, "https://example.com/")?;
            let v = s(cx, "x")?;
            let r = cx.call(f, Local::undefined(), &[h, action, v, out.into()]);
            assert!(threw(cx, r)?, "action {:?}", action.as_number());
        }
        Ok(())
    });
}

#[test]
fn scratch_buffers_shrink_after_a_huge_input() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let mut big = String::from("http://example.com/");
        big.push_str(&"\u{e9}".repeat(200_000));
        let input = s(cx, &big)?;
        let r = call_n(cx, n, "parse", &[input, Local::undefined(), out.into()])?;
        assert!(r.is_string());
        SCRATCH.with(|c| {
            let sc = c.borrow();
            assert!(sc.a.capacity() <= SCRATCH_KEEP && sc.b.capacity() <= SCRATCH_KEEP);
        });
        Ok(())
    });
}

#[test]
fn record_brand_checks_and_the_clone_refusal() {
    with_n(|cx, k, _n| {
        for (src, want) in [
            ("new URL('http://example.com/')", true),
            ("new (class extends URL {})('http://example.com/')", true),
            ("new URLSearchParams('a=1')", true),
            ("new URL('http://example.com/').searchParams", true),
            (
                "({ href: 'http://example.com/', protocol: 'http:' })",
                false,
            ),
            ("Object.create(URL.prototype)", false),
            ("new URLPattern({ pathname: '/x' })", true),
            ("new (class extends URLPattern {})()", true),
            ("Object.create(URLPattern.prototype)", false),
            ("[]", false),
        ] {
            let v = eval(cx, src)?.as_object().expect("an object");
            assert_eq!(is_uncloneable(cx, k, &mut None, v)?, want, "{src}");
        }
        // A broken record is a TypeError, never a panic.
        eval(
            cx,
            "globalThis[Symbol.for('ep9.rt')].mods['ep9:url'] = { isURL: 1 }",
        )?;
        let v = eval(cx, "({})")?.as_object().expect("an object");
        let r = is_uncloneable(cx, k, &mut None, v).map(Local::boolean);
        assert!(threw(cx, r)?);
        Ok(())
    });
}

/// node's `lookup_table` of `EncodePathChars` (`src/node_url.cc` at v24.22.1), written out: the
/// 15 bytes and their escapes, in node's order.
const NODE_ESCAPES: [(u8, &str); 15] = [
    (0x00, "%00"),
    (b'\t', "%09"),
    (b'\n', "%0A"),
    (b'\r', "%0D"),
    (b' ', "%20"),
    (b'"', "%22"),
    (b'#', "%23"),
    (b'%', "%25"),
    (b'?', "%3F"),
    (b'[', "%5B"),
    (b'\\', "%5C"),
    (b']', "%5D"),
    (b'^', "%5E"),
    (b'|', "%7C"),
    (b'~', "%7E"),
];

#[test]
fn path_escapes_are_node_table() {
    assert_eq!(PATH_ESCAPES.len(), NODE_ESCAPES.len());
    let mut out = Vec::new();
    for c in 0u8..=0x7F {
        let want = NODE_ESCAPES
            .iter()
            .find(|(b, _)| *b == c)
            .map_or_else(|| vec![c], |(_, e)| e.as_bytes().to_vec());
        encode_path_chars(&[c], false, &mut out);
        assert_eq!(&out[..7], b"file://");
        assert_eq!(&out[7..], &want[..], "byte {c:#04x}, posix");
        // Windows: a backslash is a slash; every other byte as on posix.
        encode_path_chars(&[c], true, &mut out);
        let want = if c == b'\\' { vec![b'/'] } else { want };
        assert_eq!(&out[7..], &want[..], "byte {c:#04x}, windows");
    }
    // A byte at or above 0x80 (UTF-8) stays as it is: the parser encodes it.
    encode_path_chars("/\u{e9}".as_bytes(), false, &mut out);
    assert_eq!(out, "file:///\u{e9}".as_bytes());
}

#[test]
fn path_to_file_url_gives_node_results() {
    let href = |input: &str, windows: bool, host: Option<&str>| match path_to_file_url(
        input.as_bytes(),
        windows,
        host.map(str::as_bytes),
    ) {
        FileUrl::Url(u) => u.href().to_owned(),
        other => format!("{other:?}"),
    };
    assert_eq!(href("/a b/c#d", false, None), "file:///a%20b/c%23d");
    assert_eq!(href("/a\\b", false, None), "file:///a%5Cb");
    assert_eq!(href("C:\\a\\b", true, None), "file:///C:/a/b");
    // The parser's own steps after the encoding: a C0 control at the end is trimmed, DEL and
    // non-ASCII are percent-encoded, dot segments go.
    assert_eq!(href("/a\u{1}", false, None), "file:///a");
    assert_eq!(href("/a\u{7f}/\u{e9}", false, None), "file:///a%7F/%C3%A9");
    assert_eq!(href("/a/../b", false, None), "file:///b");
    // A UNC host (Windows only): IDNA, lowercase, localhost is no host, the setter stops at #.
    assert_eq!(href("\\s\\x", true, Some("SRV")), "file://srv/s/x");
    assert_eq!(href("\\x", true, Some("\u{df}")), "file://xn--zca/x");
    assert_eq!(href("\\x", true, Some("localhost")), "file:///x");
    assert_eq!(href("\\x", true, Some("a#b")), "file://a/x");
    // The host is not read on posix (node: only for Windows).
    assert_eq!(href("/x", false, Some("a b")), "file:///x");
    // The 2 failures: a host that does not parse; an encoded path that does not parse.
    assert_eq!(href("\\x", true, Some("a b")), "BadHost");
    assert_eq!(href("a b", false, None), "BadPath");
    // An empty path (node checks it is not empty; its callers resolve it first).
    assert_eq!(href("", false, None), "file:///");
}

#[test]
fn path_host_function_writes_the_holder() {
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        let input = s(cx, "/a b")?;
        let r = call_n(
            cx,
            n,
            "pathToFileURL",
            &[input, Local::boolean(false), Local::undefined(), out.into()],
        )?;
        assert_eq!(text(cx, r)?, "file:///a%20b");
        assert_eq!(values(cx, out)?, expected("file:///a%20b"));
        let input = s(cx, "\\share\\x")?;
        let host = s(cx, "Srv")?;
        let r = call_n(
            cx,
            n,
            "pathToFileURL",
            &[input, Local::boolean(true), host, out.into()],
        )?;
        assert_eq!(text(cx, r)?, "file://srv/share/x");
        assert_eq!(values(cx, out)?, expected("file://srv/share/x"));
        let before = values(cx, out)?;
        // false for a host that does not parse, undefined for a path that does not; the holder
        // stays.
        let bad_host = s(cx, "a b")?;
        let r = call_n(
            cx,
            n,
            "pathToFileURL",
            &[input, Local::boolean(true), bad_host, out.into()],
        )?;
        assert!(r.is_same_bits(&Local::boolean(false)));
        let bad_path = s(cx, "a b")?;
        let r = call_n(
            cx,
            n,
            "pathToFileURL",
            &[
                bad_path,
                Local::boolean(false),
                Local::undefined(),
                out.into(),
            ],
        )?;
        assert!(r.is_undefined());
        assert_eq!(values(cx, out)?, before);
        // A UTF-16 path with a lone surrogate: U+FFFD (node's Utf8Value).
        let units: Vec<u16> = "/a".encode_utf16().chain([0xD800]).collect::<Vec<u16>>();
        let input: Local<'_> = cx.new_string_utf16(&units)?.into();
        let r = call_n(
            cx,
            n,
            "pathToFileURL",
            &[input, Local::boolean(false), Local::undefined(), out.into()],
        )?;
        assert_eq!(text(cx, r)?, "file:///a%EF%BF%BD");
        // The path must be a string (the URL constructor converts it).
        let f = cx.get(n, "pathToFileURL")?;
        let r = cx.call(f, Local::undefined(), &[Local::number(1.0)]);
        assert!(threw(cx, r)?);
        Ok(())
    });
}

#[test]
fn domain_functions_use_the_hostname_setter() {
    with_n(|cx, _k, n| {
        let cases: [(&str, &str, &str); 9] = [
            ("Example.COM", "example.com", "example.com"),
            ("fa\u{df}.example", "xn--fa-hia.example", "fa\u{df}.example"),
            ("xn--d-iga7r", "xn--d-iga7r", "\u{131}\u{ed}d"),
            ("", "", ""),
            ("a:80", "", ""),
            ("a b", "", ""),
            ("a/b", "a", "a"),
            ("0x7f.1", "127.0.0.1", "127.0.0.1"),
            ("[::1]", "[::1]", "[::1]"),
        ];
        for (input, ascii, unicode) in cases {
            let i = s(cx, input)?;
            let r = call_n(cx, n, "domainToASCII", &[i])?;
            assert_eq!(text(cx, r)?, ascii, "domainToASCII({input:?})");
            let r = call_n(cx, n, "domainToUnicode", &[i])?;
            assert_eq!(text(cx, r)?, unicode, "domainToUnicode({input:?})");
        }
        // A lone surrogate is U+FFFD, which no host takes.
        let units: Vec<u16> = "a".encode_utf16().chain([0xDC00]).collect::<Vec<u16>>();
        let i: Local<'_> = cx.new_string_utf16(&units)?.into();
        let r = call_n(cx, n, "domainToASCII", &[i])?;
        assert_eq!(text(cx, r)?, "");
        let f = cx.get(n, "domainToUnicode")?;
        let r = cx.call(f, Local::undefined(), &[Local::undefined()]);
        assert!(threw(cx, r)?);
        Ok(())
    });
}

#[test]
fn origin_of_a_url_string() {
    with_n(|cx, _k, n| {
        for (input, want) in [
            (
                "https://example.com:8443/a",
                Some("https://example.com:8443"),
            ),
            ("https://example.com:443/", Some("https://example.com")),
            ("blob:https://example.com/id", Some("https://example.com")),
            ("file:///a", Some("null")),
            ("data:,x", Some("null")),
            ("http://\u{df}.example/", Some("http://xn--zca.example")),
            ("not a url", None),
            ("/relative", None),
        ] {
            let i = s(cx, input)?;
            let r = call_n(cx, n, "getOrigin", &[i])?;
            match want {
                Some(w) => assert_eq!(text(cx, r)?, w, "{input}"),
                None => assert!(r.is_undefined(), "{input}"),
            }
        }
        Ok(())
    });
}

#[test]
fn node_url_object_and_a_broken_record() {
    with_n(|cx, k, _n| {
        let o = make_node_url(cx, k)?;
        let keys = eval(cx, "(o) => Object.keys(o).join()")?;
        let keys = cx.call(keys, Local::undefined(), &[o.into()])?;
        assert_eq!(text(cx, keys)?, NODE_URL.join(","));
        let g = cx.global();
        let url = cx.get(g, "URL")?;
        let mine = cx.get(o, "URL")?;
        assert!(mine.is_same_bits(&url), "the class of the global");
        // A record entry that is not a function: a TypeError, never a panic.
        eval(
            cx,
            "globalThis[Symbol.for('ep9.rt')].mods['ep9:url'].fileURLToPath = 1",
        )?;
        let r = make_node_url(cx, k).map(Into::into);
        assert!(threw(cx, r)?);
        eval(cx, "globalThis[Symbol.for('ep9.rt')].mods['ep9:url'] = 0")?;
        let r = make_node_url(cx, k).map(Into::into);
        assert!(threw(cx, r)?);
        Ok(())
    });
}

#[test]
fn the_host_object_has_its_18_functions_and_platform() {
    // The URL table does not change with the url-bench feature (R39 ticket A-1): the host object
    // `n` of lib/url.js has the 18 functions of `TABLE` and `platform`, in both builds.
    with_n(|cx, _k, n| {
        let names = eval(cx, "(o) => Object.getOwnPropertyNames(o).sort().join()")?;
        let names = cx.call(names, Local::undefined(), &[n.into()])?;
        assert_eq!(
            text(cx, names)?,
            "canParseMethod,copyList,domainToASCII,domainToUnicode,getOrigin,inspect,listOf,\
             paramsMethods,parse,parseParams,pathToFileURL,plainParams,platform,\
             resolvePosix,resolveWin32,serializeParams,slice,toUSVString,update"
        );
        Ok(())
    });
}

#[cfg(not(feature = "url-bench"))]
#[test]
fn the_default_build_has_no_bench_global() {
    // R39 ticket A-1: the global ep9UrlBench is only in a build with the url-bench feature.
    with_n(|cx, _k, _n| {
        let t = eval(cx, "typeof ep9UrlBench")?;
        assert_eq!(text(cx, t)?, "undefined");
        let own = eval(
            cx,
            "Object.getOwnPropertyNames(globalThis).includes('ep9UrlBench')",
        )?;
        assert_eq!(own.as_bool(), Some(false));
        Ok(())
    });
}

/// R39 ticket A-1 (BOUNDARY-SPLIT): the global `ep9UrlBench` of a build with the cargo feature
/// `url-bench` (`bench.rs`): its 4 steps, each against the code of `n.parse`, and the A-3 entry
/// `parseNoNumbers` (R39 ticket A-3, mode s4n).
#[cfg(feature = "url-bench")]
mod bench {
    use ep9_vm::Local;

    use super::super::bench::GLOBAL;
    use super::{call_n, eval, expected, holder, s, text, values, with_n};

    #[test]
    fn the_bench_global_holds_5_entries() {
        with_n(|cx, _k, _n| {
            let r = eval(
                cx,
                "(() => {
                   const d = Object.getOwnPropertyDescriptor(globalThis, 'ep9UrlBench');
                   const o = d.value;
                   const keys = Object.keys(o).sort();
                   return [d.writable, d.enumerable, d.configurable, typeof o, keys.join(),
                     keys.map((k) => typeof o[k] + ' ' + o[k].length).join()].join('|');
                 })()",
            )?;
            assert_eq!(
                text(cx, r)?,
                "true|false|true|object|echo,parse,parseNoNumbers,scan,scanParse|\
                 function 3,function 3,function 3,function 3,function 3"
            );
            assert_eq!(GLOBAL, "ep9UrlBench");
            Ok(())
        });
    }

    #[test]
    fn echo_gives_back_its_argument() {
        with_n(|cx, _k, _n| {
            let r = eval(
                cx,
                "(() => {
                   const B = ep9UrlBench;
                   const o = {};
                   return ['x', 1.5, undefined, o, null].every((v) => Object.is(B.echo(v), v))
                     && B.echo() === undefined && B.echo('a', 'b', []) === 'a';
                 })()",
            )?;
            assert_eq!(r.as_bool(), Some(true));
            Ok(())
        });
    }

    #[test]
    fn scan_gives_the_ascii_flag_of_each_string_path() {
        with_n(|cx, _k, _n| {
            let r = eval(
                cx,
                "(() => {
                   const B = ep9UrlBench;
                   let rope = 'https://example.com/';
                   for (let i = 0; i < 20; i++) rope += 'a' + i;
                   let threw = 'none';
                   try { B.scan(1); } catch (e) {
                     threw = (e instanceof TypeError ? 'TypeError' : 'other') + ': ' + e.message;
                   }
                   return [
                     B.scan('https://example.com/'),
                     B.scan('https://example.com/caf\\u00e9'),
                     B.scan('https://\\u4f8b.example/'),
                     B.scan(rope),
                     B.scan('https://example.com/', 1),
                     B.scan('https://example.com/', 'https://caf\\u00e9.example/'),
                     threw,
                   ].join();
                 })()",
            )?;
            assert_eq!(
                text(cx, r)?,
                "true,false,false,true,true,true,TypeError: ep9_rt: n.scan needs a string"
            );
            Ok(())
        });
    }

    #[test]
    fn scan_parse_gives_whether_it_parses() {
        with_n(|cx, _k, _n| {
            let r = eval(
                cx,
                "(() => {
                   const B = ep9UrlBench;
                   const h = [0, 0, 0, 0, 0, 0, 0, 0, 0];
                   let threw = 'none';
                   try { B.scanParse(undefined); } catch (e) {
                     threw = (e instanceof TypeError ? 'TypeError' : 'other') + ': ' + e.message;
                   }
                   return [
                     B.scanParse('https://example.com/', undefined, h),
                     B.scanParse('not a url', undefined, h),
                     B.scanParse('a', 'https://example.com/', h),
                     B.scanParse('a', 'not a base', h),
                     B.scanParse('https://caf\\u00e9.example/', undefined, h),
                     B.scanParse('https://\\u4f8b.example/', undefined, h),
                     h.join(),
                     threw,
                   ].join('|');
                 })()",
            )?;
            assert_eq!(
                text(cx, r)?,
                "true|false|true|false|true|true|0,0,0,0,0,0,0,0,0|\
                 TypeError: ep9_rt: n.scanParse needs a string"
            );
            Ok(())
        });
    }

    #[test]
    fn bench_parse_is_n_parse() {
        with_n(|cx, _k, n| {
            let bench = eval(cx, "ep9UrlBench")?
                .as_object()
                .expect("the bench global");
            // ASCII with href = input (the input string comes back); an href that is not the
            // input; Latin-1; a UTF-16 host.
            let inputs = [
                "https://example.com/path?q=1#h",
                "HTTPS://EXAMPLE.COM/a/../b",
                "https://example.com/caf\u{e9}",
                "https://\u{4f8b}.example/",
            ];
            for input in inputs {
                let h1 = holder(cx)?;
                let h2 = holder(cx)?;
                let v = s(cx, input)?;
                let a = call_n(cx, bench, "parse", &[v, Local::undefined(), h1.into()])?;
                let b = call_n(cx, n, "parse", &[v, Local::undefined(), h2.into()])?;
                let href = text(cx, a)?;
                assert_eq!(href, text(cx, b)?, "{input}");
                assert_eq!(values(cx, h1)?, values(cx, h2)?, "{input}");
                assert_eq!(values(cx, h1)?, expected(&href), "{input}");
                assert_eq!(a.is_same_bits(&v), input == inputs[0], "{input}: reuse");
            }
            Ok(())
        });
    }

    /// The 16 lines of tools/url-ref/split-smoke.txt (the list of the a3-p0 smoke runs).
    const SPLIT_SMOKE: [&str; 16] = [
        "https://example.com/",
        "https://example.com/a/b/c?x=1#frag",
        "http://example.org:8080/path/to/file.html",
        "https://example.net/search?q=url&lang=en",
        "HTTPS://EXAMPLE.COM/A/../B",
        "https://example.com/%7Euser/index.html",
        "http://192.168.0.1/admin",
        "http://[::1]:3000/api",
        "file:///srv/data/file.txt",
        "https://example.com/caf\u{e9}",
        "https://\u{4f8b}\u{3048}.\u{30c6}\u{30b9}\u{30c8}/\u{30d1}\u{30b9}",
        "ws://example.com/socket",
        "wss://example.com:443/chat",
        "ftp://example.org/pub/readme.txt",
        "blob:https://example.com/0000-1111",
        "data:text/plain,hello",
    ];

    /// R39 ticket A-3: `parseNoNumbers` (mode s4n) gives what `parse` gives (the same href text,
    /// the input string itself when `parse` gives it) and leaves its holder as it was; undefined
    /// for a bad input; a `TypeError` for an input that is not a string.
    #[test]
    fn parse_no_numbers_gives_the_href_and_leaves_the_holder() {
        with_n(|cx, _k, _n| {
            let bench = eval(cx, "ep9UrlBench")?
                .as_object()
                .expect("the bench global");
            for input in SPLIT_SMOKE {
                let h1 = holder(cx)?;
                let h2 = holder(cx)?;
                let v = s(cx, input)?;
                let a = call_n(
                    cx,
                    bench,
                    "parseNoNumbers",
                    &[v, Local::undefined(), h1.into()],
                )?;
                let b = call_n(cx, bench, "parse", &[v, Local::undefined(), h2.into()])?;
                let href = text(cx, a)?;
                assert_eq!(href, text(cx, b)?, "{input}");
                assert_eq!(values(cx, h1)?, vec![0.0; 9], "{input}: the holder stays");
                assert_eq!(values(cx, h2)?, expected(&href), "{input}");
                assert_eq!(a.is_same_bits(&v), b.is_same_bits(&v), "{input}: reuse");
            }
            let h = holder(cx)?;
            let bad = s(cx, "not a url")?;
            let r = call_n(
                cx,
                bench,
                "parseNoNumbers",
                &[bad, Local::undefined(), h.into()],
            )?;
            assert!(r.is_undefined());
            assert_eq!(values(cx, h)?, vec![0.0; 9]);
            let r = eval(
                cx,
                "(() => {
                   try { ep9UrlBench.parseNoNumbers(1); return 'none'; } catch (e) {
                     return (e instanceof TypeError ? 'TypeError' : 'other') + ': ' + e.message;
                   }
                 })()",
            )?;
            assert_eq!(
                text(cx, r)?,
                "TypeError: ep9_rt: n.parseNoNumbers needs a string"
            );
            Ok(())
        });
    }

    #[test]
    fn the_step_loops_run() {
        // The loop bodies of the modes s1-s4 of tools/url-ref/url-new.js (passSplit).
        with_n(|cx, _k, _n| {
            let r = eval(
                cx,
                "(() => {
                   const bench = ep9UrlBench;
                   const benchOut = [0, 0, 0, 0, 0, 0, 0, 0, 0];
                   const urls = ['https://example.com/', 'http://example.org:8080/a?b#c',
                     'https://\\u4f8b.example/'];
                   const sums = [];
                   let sum = 0;
                   for (let i = 0; i < urls.length; i++) if (bench.echo(urls[i], undefined, benchOut) !== undefined) sum++;
                   sums.push(sum);
                   sum = 0;
                   for (let i = 0; i < urls.length; i++) if (bench.scan(urls[i], undefined, benchOut) !== undefined) sum++;
                   sums.push(sum);
                   sum = 0;
                   for (let i = 0; i < urls.length; i++) if (bench.scanParse(urls[i], undefined, benchOut) !== undefined) sum++;
                   sums.push(sum);
                   sum = 0;
                   for (let i = 0; i < urls.length; i++) if (bench.parse(urls[i], undefined, benchOut) !== undefined) sum++;
                   sums.push(sum);
                   return sums.join() + '|' + benchOut[8];
                 })()",
            )?;
            // The last parse (https, scheme type 2) wrote the holder.
            assert_eq!(text(cx, r)?, "3,3,3,3|2");
            Ok(())
        });
    }
}

/// The 22 lines of `wrong_receiver_texts_of_null_and_undefined` at the base `lib/url.js`: a
/// member whose first private op is a private method call reads `#<brand>` (toString, toJSON,
/// get href, get search), get searchParams reads `#searchParams`, and the others read `#context`
/// (set href converts its value first).
const WRONG_RECEIVER_TEXTS: &str = "\
toString undefined: TypeError: Cannot read properties of undefined (reading '#<brand>')
toJSON undefined: TypeError: Cannot read properties of undefined (reading '#<brand>')
get href undefined: TypeError: Cannot read properties of undefined (reading '#<brand>')
set href undefined: TypeError: Cannot read properties of undefined (reading '#context')
get search undefined: TypeError: Cannot read properties of undefined (reading '#<brand>')
set search undefined: TypeError: Cannot read properties of undefined (reading '#context')
get searchParams undefined: TypeError: Cannot read properties of undefined (reading '#searchParams')
get protocol undefined: TypeError: Cannot read properties of undefined (reading '#context')
set protocol undefined: TypeError: Cannot read properties of undefined (reading '#context')
get origin undefined: TypeError: Cannot read properties of undefined (reading '#context')
get hash undefined: TypeError: Cannot read properties of undefined (reading '#context')
toString null: TypeError: Cannot read properties of null (reading '#<brand>')
toJSON null: TypeError: Cannot read properties of null (reading '#<brand>')
get href null: TypeError: Cannot read properties of null (reading '#<brand>')
set href null: TypeError: Cannot read properties of null (reading '#context')
get search null: TypeError: Cannot read properties of null (reading '#<brand>')
set search null: TypeError: Cannot read properties of null (reading '#context')
get searchParams null: TypeError: Cannot read properties of null (reading '#searchParams')
get protocol null: TypeError: Cannot read properties of null (reading '#context')
set protocol null: TypeError: Cannot read properties of null (reading '#context')
get origin null: TypeError: Cannot read properties of null (reading '#context')
get hash null: TypeError: Cannot read properties of null (reading '#context')";

/// The TypeError of a URL member on an undefined or null receiver: the text of ep9_vm's private get
/// (interp/slow/private.rs throw_missing). node's text differs (V8 names the class), so no e2e
/// program pins it (tests/e2e/web/url_errors.js:81); R39 ticket A-2 keeps it.
#[test]
fn wrong_receiver_texts_of_null_and_undefined() {
    with_n(|cx, _k, _n| {
        let got = eval(
            cx,
            r#"(() => {
              const p = URL.prototype, d = (k) => Object.getOwnPropertyDescriptor(p, k), out = [];
              const tries = [
                ['toString', (r) => p.toString.call(r)], ['toJSON', (r) => p.toJSON.call(r)],
                ['get href', (r) => d('href').get.call(r)], ['set href', (r) => d('href').set.call(r, 'http://a/')],
                ['get search', (r) => d('search').get.call(r)], ['set search', (r) => d('search').set.call(r, '?a')],
                ['get searchParams', (r) => d('searchParams').get.call(r)],
                ['get protocol', (r) => d('protocol').get.call(r)], ['set protocol', (r) => d('protocol').set.call(r, 'ws')],
                ['get origin', (r) => d('origin').get.call(r)], ['get hash', (r) => d('hash').get.call(r)],
              ];
              for (const r of [undefined, null]) for (const [k, f] of tries) {
                try { f(r); out.push(`${k} ${r}: no throw`); }
                catch (e) { out.push(`${k} ${r}: ${e.constructor.name}: ${e.message}`); }
              }
              return out.join('\n');
            })()"#,
        )?;
        assert_eq!(text(cx, got)?, WRONG_RECEIVER_TEXTS);
        Ok(())
    });
}

// ---- R39 ticket A-3 P0: the holder forms of the 9 numbers and the href strings ---------------

/// The URL of the A-3 holder tests: a port, a search and a hash, so its 9 numbers are int32.
const A3_FULL: &str = "https://user:pass@example.com:8080/b?q=1#h";

/// A URL with no port, no search and no hash: 3 of its numbers are 4294967295 (a double).
const A3_OMIT: &str = "file:///x";

/// R39 ticket A-3 P0: `n.parse` writes the 9 numbers of each URL to each holder form, as the
/// `set_index` loop of `write_components` does: the int32 array of lib/url.js (the first
/// omitted value moves it to a DOUBLE kind), a DOUBLE and an ELEMENTS array, a holey one with
/// no hole, a short and an empty one (they grow to `length` 9), a longer one (indices 9-19 and
/// `length` stay), a sealed and a non-extensible one, a prototype, an instance of an Array
/// subclass and a plain object. Each holder takes 3 parses in turn.
#[test]
fn parse_writes_the_9_numbers_to_each_holder_form() {
    let holders: [(&str, &str); 12] = [
        ("int32 (lib/url.js)", "[0, 0, 0, 0, 0, 0, 0, 0, 0]"),
        ("double", "[0.5, 0, 0, 0, 0, 0, 0, 0, 0]"),
        ("elements", "['', 0, 0, 0, 0, 0, 0, 0, 0]"),
        (
            "holey, filled",
            "(() => { const a = new Array(9); for (let i = 0; i < 9; i++) a[i] = 0; return a; })()",
        ),
        ("short", "[0, 0]"),
        ("empty", "[]"),
        ("longer", "new Array(20).fill(7)"),
        ("sealed", "Object.seal([0, 0, 0, 0, 0, 0, 0, 0, 0])"),
        (
            "not extensible",
            "Object.preventExtensions([0, 0, 0, 0, 0, 0, 0, 0, 0])",
        ),
        (
            "a prototype",
            "(() => { const a = [0, 0, 0, 0, 0, 0, 0, 0, 0]; Object.create(a); return a; })()",
        ),
        (
            "a subclass",
            "(() => { class A extends Array {} return A.from([0, 0, 0, 0, 0, 0, 0, 0, 0]); })()",
        ),
        ("a plain object", "({})"),
    ];
    with_n(|cx, _k, n| {
        for (name, src) in holders {
            let out = eval(cx, src)?.as_object().expect("an object");
            for input in [A3_FULL, A3_OMIT, A3_FULL] {
                let i = s(cx, input)?;
                let r = call_n(cx, n, "parse", &[i, Local::undefined(), out.into()])?;
                let href = text(cx, r)?;
                assert_eq!(values(cx, out)?, expected(&href), "{name}: {input}");
            }
            let len = cx.get(out, "length")?.as_number();
            let want_len = match name {
                "longer" => Some(20.0),
                "a plain object" => None,
                _ => Some(9.0),
            };
            assert_eq!(len, want_len, "{name}: length");
            if name == "longer" {
                for i in 9..20 {
                    let v = cx.get_index(out, i)?.as_number();
                    assert_eq!(v, Some(7.0), "{name}: index {i}");
                }
            }
        }
        Ok(())
    });
}

/// The text of the JS function body `body` run with `U` = [`A3_FULL`] (the global `__n` is the
/// host object).
fn a3_run<'s>(cx: &mut Cx<'s>, body: &str) -> JsResult<String> {
    let r = eval(
        cx,
        &format!("(() => {{ const U = '{A3_FULL}'; {body} }})()"),
    )?;
    text(cx, r)
}

/// R39 ticket A-3 P0: `n.parse` sets the 9 numbers in order with throw true, so it stops at the
/// first index whose Set fails (a TypeError, the earlier indices written) and runs the JS of an
/// own setter, an inherited setter at a hole and a proxy's `set` trap at their index, in order.
/// A holder that is not an object is a TypeError.
#[test]
fn parse_stops_at_the_first_holder_index_it_cannot_set() {
    with_n(|cx, _k, n| {
        let g = cx.global();
        cx.create_data_property_or_throw(g, "__n", n)?;
        let want: Vec<String> = expected(A3_FULL).iter().map(f64::to_string).collect();
        let with_3 = |v: &str| {
            let mut w = want.clone();
            w[3] = v.to_string();
            w.join(",")
        };
        let cases: [(&str, String); 6] = [
            (
                "const h = Object.freeze([0, 0, 0, 0, 0, 0, 0, 0, 0]);
                 try { __n.parse(U, undefined, h); return 'no throw'; }
                 catch (e) { return e.name + ': ' + e.message + ' | ' + h.join(); }",
                "TypeError: Cannot assign to read only property '0' of object | 0,0,0,0,0,0,0,0,0"
                    .to_string(),
            ),
            (
                "const h = [0, 0, 0, 0, 0, 0, 0, 0, 0];
                 Object.defineProperty(h, '5', { writable: false });
                 try { __n.parse(U, undefined, h); return 'no throw'; }
                 catch (e) { return e.name + ': ' + e.message + ' | ' + h.join(); }",
                format!(
                    "TypeError: Cannot assign to read only property '5' of object | {},0,0,0,0",
                    want[..5].join(",")
                ),
            ),
            (
                "const log = [];
                 const h = [0, 0, 0, 0, 0, 0, 0, 0, 0];
                 Object.defineProperty(h, '3', {
                   get() { return -1; }, set(v) { log.push(v); }, configurable: true,
                 });
                 __n.parse(U, undefined, h);
                 return log.join() + ' | ' + h.join();",
                format!("{} | {}", want[3], with_3("-1")),
            ),
            (
                "const calls = [];
                 const p = Object.create(Array.prototype);
                 const h = [0, 0, 0, 0, 0, 0, 0, 0, 0];
                 Object.defineProperty(p, '3', {
                   set(v) { calls.push((this === h) + ' ' + v); }, configurable: true,
                 });
                 delete h[3];
                 Object.setPrototypeOf(h, p);
                 __n.parse(U, undefined, h);
                 return calls.join() + ' | ' + Object.prototype.hasOwnProperty.call(h, '3')
                   + ' | ' + h.length;",
                format!("true {} | false | 9", want[3]),
            ),
            (
                "const log = [];
                 const h = new Proxy([0, 0, 0, 0, 0, 0, 0, 0, 0], {
                   set(t, k, v) { log.push(k + '=' + v); t[k] = v; return true; },
                 });
                 __n.parse(U, undefined, h);
                 return log.join() + ' | ' + h.join();",
                format!(
                    "{} | {}",
                    want.iter()
                        .enumerate()
                        .map(|(i, v)| format!("{i}={v}"))
                        .collect::<Vec<String>>()
                        .join(","),
                    want.join(",")
                ),
            ),
            (
                "try { __n.parse(U, undefined, 1); return 'no throw'; }
                 catch (e) { return e.name + ': ' + e.message; }",
                "TypeError: ep9_rt: the URL holder is not an object".to_string(),
            ),
        ];
        for (body, want) in cases {
            assert_eq!(a3_run(cx, body)?, want, "{body}");
        }
        Ok(())
    });
}

/// Checks that the href string `h` is the ASCII text `want` to JS: a string of `want.len()`
/// code units in 0x21-0x7E, equal to the literal `want`, and a property key equal to it.
fn check_href<'s>(cx: &mut Cx<'s>, h: Local<'s>, want: &str) -> JsResult<()> {
    assert_eq!(text(cx, h)?, want);
    assert!(
        want.bytes()
            .all(|b| (0x21..=0x7e).contains(&b) && b != b'\'' && b != b'\\'),
        "{want}"
    );
    let g = cx.global();
    cx.set(g, "__h", h, true)?;
    let ok = eval(
        cx,
        &format!(
            "typeof __h === 'string' && __h.length === {} && /^[\\x21-\\x7e]*$/.test(__h) \
             && __h === '{want}' && ({{ [__h]: 1 }})['{want}'] === 1",
            want.len()
        ),
    )?;
    assert_eq!(ok.as_bool(), Some(true), "{want}");
    Ok(())
}

/// R39 ticket A-3 P0: an href that is not the input comes back as a new string whose code units
/// are the ASCII bytes of `ep9_url`'s href: from an ASCII input (a scheme and a host that
/// change case), a Latin-1 one, a UTF-16 host, a long path, and `n.update` (the `href` action).
#[test]
fn href_strings_are_ascii_text_equal_to_ep9_url() {
    let long = format!("HTTP://A/{}?", "b".repeat(10_000));
    let inputs: [&str; 4] = [
        "HTTP://EXAMPLE.COM",
        "http://example.com/\u{e9}",
        "http://\u{4f60}\u{597d}.example/",
        &long,
    ];
    with_n(|cx, _k, n| {
        let out = holder(cx)?;
        for input in inputs {
            let i = s(cx, input)?;
            let r = call_n(cx, n, "parse", &[i, Local::undefined(), out.into()])?;
            assert!(!r.is_same_bits(&i), "{input}: a new string");
            let u = ep9_url::parse(input.as_bytes(), None).expect("the input parses");
            check_href(cx, r, u.href())?;
            assert_eq!(values(cx, out)?, expected(u.href()));
        }
        // n.update with the href action (9, lib/url.js kHref).
        let h = s(cx, "https://a/")?;
        let v = s(cx, "HTTP://B/c")?;
        let r = call_n(cx, n, "update", &[h, Local::number(9.0), v, out.into()])?;
        assert!(!r.is_same_bits(&h));
        check_href(cx, r, "http://b/c")?;
        assert_eq!(values(cx, out)?, expected("http://b/c"));
        Ok(())
    });
}

/// No file that runs at each start reads a global of a lazy group (`ep9_vm` `LAZY_GROUPS`): one such
/// read makes the whole group (the typed arrays have 16 globals) for every program.
#[test]
fn the_start_files_make_no_lazy_group() {
    use ep9_frontend::Strictness;
    let lazy = "Temporal Intl ArrayBuffer SharedArrayBuffer DataView Int8Array Uint8Array \
                Uint8ClampedArray Int16Array Uint16Array Int32Array Uint32Array BigInt64Array \
                BigUint64Array Float16Array Float32Array Float64Array Atomics";
    let mut reads = 0;
    for source in crate::web::START_SOURCES {
        let unit = ep9_frontend::compile_script_with_completion(source, Strictness::Strict)
            .expect("an embedded file compiles");
        let text = ep9_bytecode::disassemble(&unit);
        for line in text.lines().filter(|l| l.contains(" LdaGlobal")) {
            let name = line.split('"').nth(1).expect("the name of a global");
            assert!(!lazy.split_whitespace().any(|l| l == name), "{line}");
            reads += 1;
        }
    }
    assert!(
        reads > 50,
        "the text form of a global read changed: {reads}"
    );
}
