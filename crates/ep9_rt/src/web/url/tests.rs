//! Unit tests of `url.rs` (research 38 phases U4 and U4b): the steps that call `ep9_url`, on a fresh
//! runtime, against `ep9_url` itself and node's table for `pathToFileURL`. What a program sees of the
//! classes, next to node, is in `tests/e2e/web/url_*.js`.
//!
//! - `parse_*`: the href and the 9 numbers; the input string itself back when the href equals
//!   its ASCII text (0 allocations, node's `reuse_input`); the Latin-1 and UTF-16 paths (a lone
//!   surrogate becomes U+FFFD, as node's `Utf8Value`); no result for a bad input or a bad base.
//! - `can_parse_*`: `URL.canParse`, with and without a base, on each string path; the kept base.
//! - `update_*`: each of the 10 actions; no result for a refused value and for an href that does
//!   not parse.
//! - `scratch_*`: a huge input does not keep its scratch memory.
//! - `record_*`: the brand checks of the record and `is_uncloneable`; a changed record.
//! - `path_*` (phase U4b): node's `EncodePathChars` table on all 128 ASCII bytes, and
//!   `pathToFileURL` (the posix and Windows forms, a UNC host, the 2 failures).
//! - `domain_*`, `origin_*`: node's hostname setter on `ws://x`; the origin of a text.
//! - `node_url_*`: the exports of `node:url`, and a broken record.
//! - `bench`: the steps of the cargo feature `url-bench` (R39 ticket A-1); without it there is no
//!   global `ep9UrlBench`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::{Arc, Mutex};

use ep9_vm::{Cx, JsObject, JsResult, JsString, Local};

use super::{
    Action, BASE_KEEP, FileUrl, LAST_BASE, NODE_URL, PATH_ESCAPES, SCRATCH, SCRATCH_KEEP,
    encode_path_chars, is_uncloneable, make_node_url, path_to_file_url,
};
use crate::options::{Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// Runs `f` with a cx and K of a new runtime (this thread's only one).
fn with_k<T>(f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<T>) -> T {
    let opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate()
        .with_cx(|cx| {
            let k = crate::keep::of_global(cx)?;
            f(cx, k)
        })
        .unwrap_or_else(|e| panic!("uncaught: {}", e.message))
}

/// The value of the expression `src`.
fn eval<'s>(cx: &mut Cx<'s>, src: &str) -> JsResult<Local<'s>> {
    cx.evaluate_script(&format!("globalThis.__url_test = ({src});"), "url-test")?;
    let g = cx.global();
    cx.get(g, "__url_test")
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

fn text<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    assert!(v.is_string(), "a string, not {:?}", v.as_number());
    cx.to_rust_string(v)
}

/// The href and the 9 numbers of a URL.
type Found<'s> = Option<(Local<'s>, Vec<i32>)>;

fn found<'s>(fields: Option<super::Fields<'s>>) -> Found<'s> {
    let [href, params, modified, numbers @ ..] = fields?;
    assert!(params.is_undefined() && modified.as_bool() == Some(false));
    let numbers = numbers.iter().map(|v| v.as_int32().expect("an int32"));
    Some((href, numbers.collect::<Vec<i32>>()))
}

fn parse<'s>(
    cx: &mut Cx<'s>,
    input: Local<'s, JsString>,
    base: Option<&str>,
) -> JsResult<Found<'s>> {
    let base = match base {
        Some(base) => Some(cx.new_string(base)?),
        None => None,
    };
    Ok(found(super::parse(cx, input, base)?))
}

/// The href of `input` against `base`.
fn href(cx: &mut Cx<'_>, input: &str, base: Option<&str>) -> JsResult<Option<String>> {
    let input = cx.new_string(input)?;
    match parse(cx, input, base)? {
        Some((href, _)) => text(cx, href).map(Some),
        None => Ok(None),
    }
}

/// The 9 numbers of `href` from `ep9_url` itself, -1 for an omitted one.
fn expected(href: &str) -> Vec<i32> {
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
    .map(u32::cast_signed)
    .to_vec()
}

#[test]
fn parse_gives_the_href_and_the_9_numbers() {
    with_k(|cx, _k| {
        let input = cx.new_string("HTTPS://user:pass@example.com:8080/a/../b?q=1#h")?;
        let (href, numbers) = parse(cx, input, None)?.expect("a URL");
        let href = text(cx, href)?;
        assert_eq!(href, "https://user:pass@example.com:8080/b?q=1#h");
        assert_eq!(numbers, expected(&href));
        assert_eq!(numbers[4], 8080, "the port");
        assert_eq!(numbers[8], 2, "scheme_type HTTPS");
        // No port, no search, no hash.
        let input = cx.new_string("file:///x")?;
        let (_, n) = parse(cx, input, None)?.expect("a URL");
        assert_eq!((n[4], n[6], n[7], n[8]), (-1, -1, -1, 6));
        Ok(())
    });
}

#[test]
fn parse_with_a_base() {
    with_k(|cx, _k| {
        let input = cx.new_string("../c?x#y")?;
        let (href, numbers) = parse(cx, input, Some("http://example.org/a/b/"))?.expect("a URL");
        let href = text(cx, href)?;
        assert_eq!(href, "http://example.org/a/c?x#y");
        assert_eq!(numbers, expected(&href));
        assert!(parse(cx, input, None)?.is_none());
        Ok(())
    });
}

#[test]
fn parse_gives_back_the_input_string_when_it_is_the_href() {
    with_k(|cx, _k| {
        let input = cx.new_string("https://example.com/path?search=1")?;
        let (href, _) = parse(cx, input, None)?.expect("a URL");
        assert!(href.is_same_bits(&input), "the input string itself");
        // Not the same text: a new string.
        let input = cx.new_string("https://example.com")?;
        let (href, _) = parse(cx, input, None)?.expect("a URL");
        assert!(!href.is_same_bits(&input));
        assert_eq!(text(cx, href)?, "https://example.com/");
        Ok(())
    });
}

#[test]
fn parse_reads_latin1_and_utf16_strings() {
    with_k(|cx, _k| {
        // A UTF-16 string with a lone surrogate: U+FFFD (node's Utf8Value).
        let units: Vec<u16> = "http://example.com/"
            .encode_utf16()
            .chain([0xD800, 0x41])
            .collect::<Vec<u16>>();
        let input = cx.new_string_utf16(&units)?;
        let (r, _) = parse(cx, input, None)?.expect("a URL");
        assert_eq!(text(cx, r)?, "http://example.com/%EF%BF%BDA");
        for (input, base, want) in [
            // A Latin-1 string with a byte above 0x7F: UTF-8, then percent-encoded.
            (
                "http://example.com/\u{e9}",
                None,
                "http://example.com/%C3%A9",
            ),
            // A non-ASCII host: the IDNA step.
            (
                "http://\u{4f60}\u{597d}.example/",
                None,
                "http://xn--6qq79v.example/",
            ),
            // A UTF-16 base.
            (
                "x",
                Some("http://example.com/\u{4f60}/"),
                "http://example.com/%E4%BD%A0/x",
            ),
        ] {
            assert_eq!(href(cx, input, base)?.as_deref(), Some(want), "{input}");
        }
        Ok(())
    });
}

/// An href that is not the input comes back as a new string whose code units are the ASCII bytes of
/// `ep9_url`'s href.
#[test]
fn parse_gives_ascii_text_equal_to_ep9_url() {
    let long = format!("HTTP://A/{}?", "b".repeat(10_000));
    with_k(|cx, _k| {
        for input in [
            "HTTP://EXAMPLE.COM",
            "http://example.com/\u{e9}",
            "http://\u{4f60}\u{597d}.example/",
            &long,
        ] {
            let i = cx.new_string(input)?;
            let (r, numbers) = parse(cx, i, None)?.expect("a URL");
            assert!(!r.is_same_bits(&i), "{input}: a new string");
            let u = ep9_url::parse(input.as_bytes(), None).expect("the input parses");
            let r = r.as_string().expect("a string");
            assert_eq!(cx.string_len(r), u.href().len());
            assert_eq!(text(cx, r.into())?, u.href());
            assert_eq!(numbers, expected(u.href()));
        }
        Ok(())
    });
}

#[test]
fn parse_failure_gives_nothing() {
    with_k(|cx, _k| {
        for (input, base) in [
            ("not a url", None),
            ("x", Some("not a base")),
            ("http://[::1", None),
        ] {
            assert_eq!(href(cx, input, base)?, None, "{input} against {base:?}");
        }
        Ok(())
    });
}

#[test]
fn can_parse_with_and_without_a_base() {
    with_k(|cx, _k| {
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
            let i = cx.new_string(input)?;
            let b = match base {
                Some(b) => Some(cx.new_string(b)?),
                None => None,
            };
            assert_eq!(
                super::can_parse(cx, i, b)?,
                want,
                "{input} against {base:?}"
            );
        }
        // A lone surrogate is U+FFFD: still a URL.
        let units: Vec<u16> = "http://a/"
            .encode_utf16()
            .chain([0xDC00])
            .collect::<Vec<u16>>();
        let i = cx.new_string_utf16(&units)?;
        assert!(super::can_parse(cx, i, None)?);
        // ToString of both arguments, the URL first; an undefined base is none.
        let r = eval(
            cx,
            "(() => { const f = URL.canParse; const log = []; \
             const o = (s) => ({ toString() { log.push(s); return s; } }); \
             const threw = (g) => { try { return g(); } catch (e) { return e.message; } }; \
             return [f(o('/a'), o('http://h/')), f(o('http://h/'), undefined), f('http://h/', null), \
             f(1), f('1', 'http://h/'), log.join(), threw(() => f()), threw(() => f('/a', Symbol())), \
             f.name, f.length, 'prototype' in f].join(' | '); })()",
        )?;
        assert_eq!(
            text(cx, r)?,
            "true | true | false | false | true | /a,http://h/,http://h/ | \
             The \"url\" argument must be specified | \
             Cannot convert a Symbol value to a string | canParse | 1 | false"
        );
        Ok(())
    });
}

/// The URL of the last base stays for the next parse (`with_base`): the results do not depend on what
/// it holds, a base that does not parse leaves it, and a long base is not kept.
#[test]
fn the_kept_base_changes_no_result() {
    with_k(|cx, _k| {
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
            assert_eq!(href(cx, "d", Some(base))?.as_deref(), want, "{base}");
            assert_eq!(kept(), after, "after {base}");
        }
        Ok(())
    });
}

fn update<'s>(
    cx: &mut Cx<'s>,
    href: Local<'s, JsString>,
    action: Action,
    value: &str,
) -> JsResult<Found<'s>> {
    let value = cx.new_string(value)?;
    Ok(found(super::update(cx, href, action, value)?))
}

#[test]
fn update_runs_the_setter_of_each_action() {
    use Action::*;
    with_k(|cx, _k| {
        let base = "https://user:pass@example.com:8080/p/q?s=1#h";
        let cases: [(Action, &str, &str); 10] = [
            (
                Protocol,
                "http",
                "http://user:pass@example.com:8080/p/q?s=1#h",
            ),
            (
                Host,
                "example.org:99",
                "https://user:pass@example.org:99/p/q?s=1#h",
            ),
            (
                Hostname,
                "example.net",
                "https://user:pass@example.net:8080/p/q?s=1#h",
            ),
            (Port, "443", "https://user:pass@example.com/p/q?s=1#h"),
            (Username, "me", "https://me:pass@example.com:8080/p/q?s=1#h"),
            (Password, "", "https://user@example.com:8080/p/q?s=1#h"),
            (
                Pathname,
                "/a b",
                "https://user:pass@example.com:8080/a%20b?s=1#h",
            ),
            (
                Search,
                "?t=2",
                "https://user:pass@example.com:8080/p/q?t=2#h",
            ),
            (Hash, "", "https://user:pass@example.com:8080/p/q?s=1"),
            (Href, "ftp://x/", "ftp://x/"),
        ];
        for (action, value, want) in cases {
            let h = cx.new_string(base)?;
            let (r, numbers) = update(cx, h, action, value)?.expect("a URL");
            assert_eq!(text(cx, r)?, want, "= {value:?}");
            assert_eq!(numbers, expected(want), "the numbers of {want}");
        }
        Ok(())
    });
}

#[test]
fn update_gives_nothing_for_a_refused_value_or_a_bad_href() {
    use Action::*;
    with_k(|cx, _k| {
        let refused: [(&str, Action, &str); 6] = [
            ("https://example.com/", Protocol, "1nvalid"),
            ("https://example.com/", Port, "99999"),
            ("mailto:x", Hostname, "example.com"),
            ("https://example.com/", Href, "not a url"),
            ("file:///x", Username, "user"),
            // An href that does not parse (a URL can hold one: node's flow).
            ("not a url", Hash, "x"),
        ];
        for (href, action, value) in refused {
            let h = cx.new_string(href)?;
            assert!(update(cx, h, action, value)?.is_none(), "{href} = {value}");
        }
        // No change: the href string itself.
        let h = cx.new_string("https://example.com/p")?;
        let (r, _) = update(cx, h, Pathname, "/p")?.expect("a URL");
        assert!(r.is_same_bits(&h));
        Ok(())
    });
}

#[test]
fn scratch_buffers_shrink_after_a_huge_input() {
    with_k(|cx, _k| {
        let mut big = String::from("http://example.com/");
        big.push_str(&"\u{e9}".repeat(200_000));
        assert!(href(cx, &big, None)?.is_some());
        SCRATCH.with(|c| {
            let sc = c.borrow();
            assert!(sc.a.capacity() <= SCRATCH_KEEP && sc.b.capacity() <= SCRATCH_KEEP);
        });
        Ok(())
    });
}

#[test]
fn record_brand_checks_and_the_clone_refusal() {
    with_k(|cx, _k| {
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
            assert_eq!(is_uncloneable(cx, &mut None, v)?, want, "{src}");
        }
        // A program can write the record in `K`: the checks do not read it.
        for broken in ["{}", "{ URL: 1 }", "{ URL, URLPattern: 1 }"] {
            eval(
                cx,
                &format!("globalThis[Symbol.for('ep9.rt')].mods['ep9:url'] = {broken}"),
            )?;
            for (src, want) in [("({})", false), ("new URLPattern()", true)] {
                let v = eval(cx, src)?.as_object().expect("an object");
                assert_eq!(is_uncloneable(cx, &mut None, v)?, want, "{broken} {src}");
            }
        }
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
fn domain_functions_use_the_hostname_setter() {
    let cases: [(&str, &str, &str); 10] = [
        ("Example.COM", "example.com", "example.com"),
        ("fa\u{df}.example", "xn--fa-hia.example", "fa\u{df}.example"),
        ("xn--d-iga7r", "xn--d-iga7r", "\u{131}\u{ed}d"),
        ("", "", ""),
        ("a:80", "", ""),
        ("a b", "", ""),
        ("a/b", "a", "a"),
        ("0x7f.1", "127.0.0.1", "127.0.0.1"),
        ("[::1]", "[::1]", "[::1]"),
        // (a lone surrogate comes as this)
        ("a\u{fffd}", "", ""),
    ];
    for (input, ascii, unicode) in cases {
        let of = |unicode| super::domain_to(input.as_bytes(), unicode);
        assert_eq!(of(false), ascii, "domainToASCII({input:?})");
        assert_eq!(of(true), unicode, "domainToUnicode({input:?})");
    }
}

#[test]
fn origin_of_a_url_string() {
    with_k(|cx, _k| {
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
            let i = cx.new_string(input)?;
            assert_eq!(super::origin_of(cx, i)?.as_deref(), want, "{input}");
        }
        Ok(())
    });
}

#[test]
fn node_url_object_and_a_broken_record() {
    with_k(|cx, k| {
        let o = make_node_url(cx, k)?;
        let keys = eval(cx, "(o) => Object.keys(o).join()")?;
        let keys = cx.call(keys, Local::undefined(), &[o.into()])?;
        assert_eq!(text(cx, keys)?, NODE_URL.join(","));
        let g = cx.global();
        let url = cx.get(g, "URL")?;
        let mine = cx.get(o, "URL")?;
        assert!(mine.is_same_bits(&url), "the class of the global");
        // A broken record: a TypeError, never a panic.
        for broken in [
            "['ep9:url'].URLPattern = 1",
            "['ep9:url'].URL = 1",
            "['ep9:url'] = 0",
        ] {
            eval(
                cx,
                &format!("globalThis[Symbol.for('ep9.rt')].mods{broken}"),
            )?;
            let r = make_node_url(cx, k).map(Into::into);
            assert!(threw(cx, r)?, "{broken}");
        }
        Ok(())
    });
}

#[cfg(not(feature = "url-bench"))]
#[test]
fn the_default_build_has_no_bench_global() {
    // R39 ticket A-1: the global ep9UrlBench is only in a build with the url-bench feature.
    with_k(|cx, _k| {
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
/// `url-bench` (`bench.rs`): its 4 steps, and the A-3 entry
/// `parseNoNumbers` (R39 ticket A-3, mode s4n).
#[cfg(feature = "url-bench")]
mod bench {
    use ep9_vm::{Cx, JsObject, JsResult, Local};

    use super::super::bench::GLOBAL;
    use super::{eval, expected, text, with_k};

    fn holder<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        let holder = eval(cx, "[0, 0, 0, 0, 0, 0, 0, 0, 0]")?;
        Ok(holder.as_object().expect("an array"))
    }

    /// `ep9UrlBench[name](input, undefined, out)`
    fn call<'s>(
        cx: &mut Cx<'s>,
        name: &str,
        input: Local<'s>,
        out: Local<'s, JsObject>,
    ) -> JsResult<Local<'s>> {
        let bench = eval(cx, "ep9UrlBench")?;
        let bench = bench.as_object().expect("the bench global");
        let f = cx.get(bench, name)?;
        let no = Local::undefined();
        cx.call(f, no, &[input, no, out.into()])
    }

    /// The 9 values of the holder.
    fn values<'s>(cx: &mut Cx<'s>, out: Local<'s, JsObject>) -> JsResult<Vec<f64>> {
        let mut v = Vec::new();
        for i in 0..9 {
            v.push(cx.get_index(out, i)?.as_number().expect("a number"));
        }
        Ok(v)
    }

    /// [`expected`], an omitted part as the largest number of ada.
    fn numbers(href: &str) -> Vec<f64> {
        let of = |n: i32| f64::from(n.cast_unsigned());
        expected(href).into_iter().map(of).collect::<Vec<f64>>()
    }

    #[test]
    fn the_bench_global_holds_5_entries() {
        with_k(|cx, _k| {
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
        with_k(|cx, _k| {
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
        with_k(|cx, _k| {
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
        with_k(|cx, _k| {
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

    /// `parse` gives the href and writes the 9 numbers; `parseNoNumbers` (R39 ticket A-3, mode s4n) gives
    /// the same and leaves its holder as it was; undefined for a bad input; a `TypeError` for an input
    /// that is not a string.
    #[test]
    fn parse_gives_the_href_and_the_numbers() {
        with_k(|cx, _k| {
            for input in SPLIT_SMOKE {
                let (h1, h2) = (holder(cx)?, holder(cx)?);
                let v = cx.new_string(input)?.into();
                let a = call(cx, "parseNoNumbers", v, h1)?;
                let b = call(cx, "parse", v, h2)?;
                let href = text(cx, a)?;
                assert_eq!(href, text(cx, b)?, "{input}");
                assert_eq!(values(cx, h1)?, vec![0.0; 9], "{input}: the holder stays");
                assert_eq!(values(cx, h2)?, numbers(&href), "{input}");
                assert_eq!(a.is_same_bits(&v), b.is_same_bits(&v), "{input}: reuse");
                assert_eq!(a.is_same_bits(&v), href == input, "{input}: reuse");
            }
            let h = holder(cx)?;
            let bad = cx.new_string("not a url")?.into();
            assert!(call(cx, "parseNoNumbers", bad, h)?.is_undefined());
            assert_eq!(values(cx, h)?, vec![0.0; 9]);
            let r = eval(
                cx,
                "(() => {
                   try { ep9UrlBench.parseNoNumbers(1); return 'none'; } catch (e) {
                     return (e instanceof TypeError ? 'TypeError' : 'other') + ': ' + e.message;
                   }
                 })()",
            )?;
            assert_eq!(text(cx, r)?, "TypeError: ep9_rt: n.parse needs a string");
            Ok(())
        });
    }

    #[test]
    fn the_step_loops_run() {
        // The loop bodies of the modes s1-s4 of tools/url-ref/url-new.js (passSplit).
        with_k(|cx, _k| {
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

/// The 22 lines of `wrong_receiver_texts_of_null_and_undefined`: a member of node's class whose first
/// private op is a private method call reads `URL` (toString, toJSON, get href, get search), get
/// searchParams reads `#searchParams`, and the others read `#context` (set href converts its value first).
const WRONG_RECEIVER_TEXTS: &str = "\
toString undefined: TypeError: Cannot read properties of undefined (reading 'URL')
toJSON undefined: TypeError: Cannot read properties of undefined (reading 'URL')
get href undefined: TypeError: Cannot read properties of undefined (reading 'URL')
set href undefined: TypeError: Cannot read properties of undefined (reading '#context')
get search undefined: TypeError: Cannot read properties of undefined (reading 'URL')
set search undefined: TypeError: Cannot read properties of undefined (reading '#context')
get searchParams undefined: TypeError: Cannot read properties of undefined (reading '#searchParams')
get protocol undefined: TypeError: Cannot read properties of undefined (reading '#context')
set protocol undefined: TypeError: Cannot read properties of undefined (reading '#context')
get origin undefined: TypeError: Cannot read properties of undefined (reading '#context')
get hash undefined: TypeError: Cannot read properties of undefined (reading '#context')
toString null: TypeError: Cannot read properties of null (reading 'URL')
toJSON null: TypeError: Cannot read properties of null (reading 'URL')
get href null: TypeError: Cannot read properties of null (reading 'URL')
set href null: TypeError: Cannot read properties of null (reading '#context')
get search null: TypeError: Cannot read properties of null (reading 'URL')
set search null: TypeError: Cannot read properties of null (reading '#context')
get searchParams null: TypeError: Cannot read properties of null (reading '#searchParams')
get protocol null: TypeError: Cannot read properties of null (reading '#context')
set protocol null: TypeError: Cannot read properties of null (reading '#context')
get origin null: TypeError: Cannot read properties of null (reading '#context')
get hash null: TypeError: Cannot read properties of null (reading '#context')";

/// The TypeError of a URL member on an undefined or null receiver: node's text (V8 names the class for a
/// private method, and the field for a private get). tests/e2e/web/url_short_calls.js asks node for it.
#[test]
fn wrong_receiver_texts_of_null_and_undefined() {
    with_k(|cx, _k| {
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

/// `constructor_of` in `util.inspect` of URL and TextDecoder uses `prototype_walk_step`: a cyclic
/// proxy prototype ends with a RangeError (node loops forever there).
#[test]
fn inspect_stops_on_a_cyclic_proxy_prototype() {
    let out = Arc::new(Mutex::new(Vec::<u8>::new()));
    let opts = RuntimeOptions {
        entry: Entry::Eval {
            code: r#"
                const { inspect } = require('node:util');
                for (const [o, proto] of [
                  [new URL('http://a/'), URL.prototype],
                  [new TextDecoder(), TextDecoder.prototype],
                ]) {
                  const p = new Proxy(Object.create(null), { getPrototypeOf() { return p; } });
                  Object.setPrototypeOf(o, p);
                  o[inspect.custom] = proto[inspect.custom];
                  try { inspect(o); console.log('no throw'); }
                  catch (e) { console.log(`${e.name}: ${e.message}`); }
                }
            "#
            .to_string(),
            kind: EntryKind::Auto,
        },
        stdio: Stdio::Capture(Arc::clone(&out)),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    assert_eq!(rt.run_main(), 0);
    let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
    assert_eq!(
        text,
        "RangeError: Maximum call stack size exceeded\n\
         RangeError: Maximum call stack size exceeded\n"
    );
}
