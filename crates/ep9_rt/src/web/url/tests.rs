//! Unit tests of the 3 host functions of `lib/url.js` (research 38 phase U4), each on a fresh
//! runtime: the host functions are called as `lib/url.js` calls them, with a holder array of 9
//! numbers, and their results are checked against `ep9_url` itself.
//!
//! - `parse_*`: the href and the 9 numbers; the input string itself back when the href equals
//!   its ASCII text (0 allocations, node's `reuse_input`); the Latin-1 and UTF-16 paths (a lone
//!   surrogate becomes U+FFFD, as node's `Utf8Value`); undefined for a bad input or a bad base,
//!   with the holder left as it was.
//! - `can_parse_*`: with and without a base, on each string path.
//! - `update_*`: each of the 10 actions; `false` for a refused value and for an href that does
//!   not parse; a `TypeError` for an action outside 0..9.
//! - `scratch_*`: a huge input does not keep its scratch memory.
//! - `record_*`: the record's brand checks and `is_uncloneable`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::{Arc, Mutex};

use ep9_vm::{Cx, JsObject, JsResult, Local};

use super::{SCRATCH, SCRATCH_KEEP, TABLE, is_uncloneable};
use crate::node::object_of;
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
            let n = object_of(cx, &TABLE, k.into())?;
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
                    call_n(cx, n, "canParse", &[i, b])?
                }
                None => call_n(cx, n, "canParse", &[i])?,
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
        let r = call_n(cx, n, "canParse", &[i])?;
        assert!(r.is_same_bits(&Local::boolean(true)));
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
            ("[]", false),
        ] {
            let v = eval(cx, src)?.as_object().expect("an object");
            assert_eq!(is_uncloneable(cx, k, v)?, want, "{src}");
        }
        // A broken record is a TypeError, never a panic.
        eval(
            cx,
            "globalThis[Symbol.for('ep9.rt')].mods['ep9:url'] = { isURL: 1 }",
        )?;
        let v = eval(cx, "({})")?.as_object().expect("an object");
        let r = is_uncloneable(cx, k, v).map(Local::boolean);
        assert!(threw(cx, r)?);
        Ok(())
    });
}
