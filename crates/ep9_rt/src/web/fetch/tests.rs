//! Unit tests of the fetch classes (R40 W2-1): the host functions of `headers.rs` and
//! `request.rs` on a runtime, and `lib/fetch.js` through eval code, each JS case twice: plain
//! and with the heap of `ep9rt --gc-stress` (a collection before every allocation, the heap
//! verifier after each).
//! The expected texts are node v24.22.1's output of the same code (with `print` = node's
//! driver), except the cases of the lazy globals, the keep table and the parts that are not in
//! the MVP (their texts are ep9_rt's), which node does not have.
//! A watchdog thread stops a run after [`WATCHDOG`]; the test fails then. The broken keep-table
//! record of the global `performance` (R40 W2-2, `web/performance.rs`) has its case here too.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ep9_vm::{Cx, HostFn, JsArray, JsResult, Local};

use super::headers::{
    host_copy_list, host_find_pair, host_header_name, host_header_value, host_is_token,
    host_set_pair, host_well_formed, host_wide_at,
};
use super::request::host_request_url;
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// The time after which the watchdog stops a run.
const WATCHDOG: Duration = Duration::from_secs(300);

/// Runs `f` with a cx of a new runtime; the error text of an uncaught throw.
fn with_cx<T>(f: impl for<'s> FnOnce(&mut Cx<'s>) -> JsResult<T>) -> Result<T, String> {
    with_cx_of(false, f)
}

/// [`with_cx`], with `gc_stress` on the heap of `ep9rt --gc-stress`.
fn with_cx_of<T>(
    gc_stress: bool,
    f: impl for<'s> FnOnce(&mut Cx<'s>) -> JsResult<T>,
) -> Result<T, String> {
    let mut opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
        ..RuntimeOptions::default()
    };
    if gc_stress {
        opts.heap.gc_stress = 1;
        opts.heap.verify_after_gc = true;
    }
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate().with_cx(f).map_err(|e| e.message)
}

/// Calls the host function `f` with the string `input` (and `false`): `same` (the input string
/// itself), `s:<text>` (another string), `n:<number>` or `b:<bool>`.
fn call_host(f: HostFn, input: &[u16]) -> String {
    call_host_with(f, input, false)
}

/// [`call_host`] with `more` as the second argument.
fn call_host_with(f: HostFn, input: &[u16], more: bool) -> String {
    let input = input.to_vec();
    with_cx(move |cx| {
        let s = cx.new_string_utf16(&input)?;
        let func = cx.new_builtin_closure(f, "host", 2, Local::undefined());
        let r = cx.call(func, Local::undefined(), &[s.into(), Local::boolean(more)])?;
        if r.is_same_bits(&s) {
            return Ok("same".to_string());
        }
        if let Some(n) = r.as_number() {
            return Ok(format!("n:{n}"));
        }
        if let Some(b) = r.as_bool() {
            return Ok(format!("b:{b}"));
        }
        let text = cx.to_rust_string(r)?;
        Ok(format!("s:{text}"))
    })
    .unwrap_or_else(|e| format!("throws {e}"))
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect::<Vec<u16>>()
}

#[test]
fn host_functions_give_the_lib_contract() {
    let name: [(&str, &str); 8] = [
        ("content-type", "same"),
        ("Content-Type", "s:content-type"),
        ("X-ID", "s:x-id"),
        ("a b", "n:-1"),
        ("", "n:-1"),
        ("\u{e9}", "n:-1"),
        ("a b\u{100}", "n:3"),
        ("\u{ffff}", "n:0"),
    ];
    for (input, want) in name {
        assert_eq!(
            call_host(host_header_name, &units(input)),
            want,
            "headerName {input:?}"
        );
    }
    let value: [(&str, &str); 9] = [
        ("text/html", "same"),
        ("", "same"),
        (" x ", "s:x"),
        ("\t x \r\n", "s:x"),
        (" \t\r\n", "s:"),
        ("x\ny", "n:-1"),
        ("x\0y", "n:-1"),
        ("\u{e9} ", "s:\u{e9}"),
        ("x\u{100}", "n:1"),
    ];
    for (input, want) in value {
        assert_eq!(
            call_host(host_header_value, &units(input)),
            want,
            "headerValue {input:?}"
        );
    }
    // wideAt: the index of the first unit above 0xFF, or -1.
    let wide: [(&str, &str); 8] = [
        ("", "n:-1"),
        ("text/html", "n:-1"),
        ("\u{e9}\u{ff}", "n:-1"),
        ("\u{100}ab", "n:0"),
        ("ab\u{100}", "n:2"),
        ("a\u{e9}\u{20ac}\u{100}", "n:2"),
        ("\u{1f600}", "n:0"),
        ("\u{ff}\u{ffff}", "n:1"),
    ];
    for (input, want) in wide {
        assert_eq!(
            call_host(host_wide_at, &units(input)),
            want,
            "wideAt {input:?}"
        );
    }
    // A slice of a wide string can be a 2-byte string with no wide unit left.
    let r = with_cx(|cx| {
        let long = format!("\u{100}{}", "ab\u{e9}".repeat(20));
        let s = cx.new_string(&long)?;
        let slice = cx.get_v(s, "slice")?;
        let s = cx.call(slice, s, &[Local::number(1.0)])?;
        let func = cx.new_builtin_closure(host_wide_at, "host", 1, Local::undefined());
        let r = cx.call(func, Local::undefined(), &[s])?;
        Ok(r.as_number())
    });
    assert_eq!(r, Ok(Some(-1.0)));
    let token: [(&str, &str); 5] = [
        ("GET", "b:true"),
        ("patch", "b:true"),
        ("bad method", "b:false"),
        ("", "b:false"),
        ("G\u{100}", "b:false"),
    ];
    for (input, want) in token {
        assert_eq!(
            call_host(host_is_token, &units(input)),
            want,
            "isToken {input:?}"
        );
    }
    // requestUrl(s, any): the href (s itself when equal), 0 (no parse), 1 (credentials and
    // not `any`).
    let url: [(&str, bool, &str); 8] = [
        ("http://a.example/x?y#z", false, "same"),
        ("HTTP://A.EXAMPLE:80/p/../q", false, "s:http://a.example/q"),
        ("http://a/\u{e9}", false, "s:http://a/%C3%A9"),
        ("/x", false, "n:0"),
        ("", true, "n:0"),
        ("http://u:p@a/", false, "n:1"),
        ("http://:p@a/", false, "n:1"),
        ("http://u:p@a/", true, "same"),
    ];
    for (input, any, want) in url {
        assert_eq!(
            call_host_with(host_request_url, &units(input), any),
            want,
            "requestUrl {input:?} {any}"
        );
    }
    // A lone surrogate is U+FFFD (as node's USVString step before the parse).
    let mut lone = units("http://a/");
    lone.push(0xd800);
    assert_eq!(call_host(host_request_url, &lone), "s:http://a/%EF%BF%BD");
    // wellFormed: the string itself, or U+FFFD for each lone surrogate.
    for text in ["", "hi", "\u{e9}", "\u{20ac}", "\u{1f600}x"] {
        assert_eq!(
            call_host(host_well_formed, &units(text)),
            "same",
            "{text:?}"
        );
    }
    for (input, want) in [
        (&[0xd800][..], "s:\u{fffd}"),
        (&[0xdc00, 0xd83d, 0xde00], "s:\u{fffd}\u{1f600}"),
        (&[0x61, 0xd83d], "s:a\u{fffd}"),
        (&[0xd83d, 0xd83d, 0xde00], "s:\u{fffd}\u{1f600}"),
    ] {
        assert_eq!(call_host(host_well_formed, input), want, "{input:x?}");
    }
    // The lib passes strings only; another value is a TypeError, not a panic.
    for (f, text) in [
        (
            host_well_formed as HostFn,
            "TypeError: ep9_rt: n.wellFormed needs a string",
        ),
        (
            host_header_name as HostFn,
            "TypeError: ep9_rt: n.headerName needs a string",
        ),
        (
            host_wide_at as HostFn,
            "TypeError: ep9_rt: n.wideAt needs a string",
        ),
        (
            host_request_url as HostFn,
            "TypeError: ep9_rt: n.requestUrl needs a string",
        ),
    ] {
        let r = with_cx(|cx| {
            let func = cx.new_builtin_closure(f, "host", 1, Local::undefined());
            cx.call(func, Local::undefined(), &[Local::number(1.0)])
                .map(|_| ())
        });
        assert_eq!(r.err().as_deref(), Some(text));
    }
}

/// An element of the list of [`set_pair`], or an argument.
#[derive(Clone, Copy)]
enum El {
    S(&'static str),
    N(f64),
    Undef,
}

fn local_of<'s>(cx: &mut Cx<'s>, el: El) -> JsResult<Local<'s>> {
    Ok(match el {
        El::S(s) => cx.new_string(s)?.into(),
        El::N(n) => Local::number(n),
        El::Undef => Local::undefined(),
    })
}

/// A new array of `list`.
fn array_of<'s>(cx: &mut Cx<'s>, list: &[El]) -> JsResult<Local<'s, JsArray>> {
    let a = cx.new_array();
    for (i, &el) in list.iter().enumerate() {
        let v = local_of(cx, el)?;
        cx.create_data_property_index_or_throw(a, i as u64, v)?;
    }
    Ok(a)
}

/// The elements of the array `a`: `[x | y]`.
fn elements<'s>(cx: &mut Cx<'s>, a: Local<'s, JsArray>) -> JsResult<String> {
    let end = cx.get(a, "length")?.as_number().unwrap_or(0.0) as u64;
    let mut text = String::new();
    for i in 0..end {
        let v = cx.get_index(a, i)?;
        let sep = if i == 0 { "" } else { " | " };
        text += &format!("{sep}{}", cx.to_rust_string(v)?);
    }
    Ok(format!("[{text}]"))
}

/// Calls `n.setPair(list, length, name, value)` on a new array of `list` (`length` `None`: the
/// real one): `<result> [<the elements after the call>]`.
fn set_pair(list: &[El], length: Option<El>, name: El, value: El) -> String {
    let list = list.to_vec();
    with_cx(move |cx| {
        let a = array_of(cx, &list)?;
        let args = [
            a.into(),
            local_of(cx, length.unwrap_or(El::N(list.len() as f64)))?,
            local_of(cx, name)?,
            local_of(cx, value)?,
        ];
        let func = cx.new_builtin_closure(host_set_pair, "host", 4, Local::undefined());
        let r = cx.call(func, Local::undefined(), &args)?.as_bool();
        let text = elements(cx, a)?;
        Ok(format!("{r:?} {text}"))
    })
    .unwrap_or_else(|e| format!("throws {e}"))
}

/// Names of 64 and 65 chars with 2 capitals, and the second one in lower case.
const NAME_64: &str = "AaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaZ";
const NAME_65: &str = "AaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaZ";
const LOWER_65: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaz";

/// A list of `pairs` pairs: a 1, then k v (a name of the same length as the others) and at the
/// end z 2.
fn long(pairs: usize) -> Vec<El> {
    let mut list = vec![El::S("a"), El::S("1")];
    for _ in 2..pairs {
        list.extend([El::S("k"), El::S("v")]);
    }
    list.extend([El::S("z"), El::S("2")]);
    list
}

/// The result, the first and the last pair and the number of elements of a [`set_pair`] text.
fn ends(text: &str) -> String {
    let parts = text.split(" | ").collect::<Vec<&str>>();
    let n = parts.len();
    format!(
        "{} | {} .. {} | {} {n}",
        parts[0],
        parts[1],
        parts[n - 2],
        parts[n - 1]
    )
}

#[test]
fn set_pair_gives_the_lib_contract() {
    // A walk that does not end fails after 60 s (its thread is then left).
    let (done, wait) = mpsc::channel::<Vec<(String, &'static str)>>();
    std::thread::spawn(move || {
        use El::{N, S, Undef};
        let abc = [S("a"), S("1"), S("b"), S("2"), S("c"), S("3")];
        let same = "Some(false) [a | 1 | b | 2 | c | 3]";
        let twice = [S("a"), S("1"), S("b"), S("2"), S("a"), S("3")];
        let odd = [S("a"), S("1"), N(5.0), S("2"), S("b"), S("3")];
        let rows = vec![
            // Done: a new pair at the end, or the value in its place.
            (set_pair(&[], None, S("a"), S("1")), "Some(true) [a | 1]"),
            (
                set_pair(&[], None, S("X-Id"), S(" \tv w\r\n")),
                "Some(true) [x-id | v w]",
            ),
            (
                set_pair(&abc, None, S("a"), S("9")),
                "Some(true) [a | 9 | b | 2 | c | 3]",
            ),
            (
                set_pair(&abc, None, S("B"), S("")),
                "Some(true) [a | 1 | b |  | c | 3]",
            ),
            (
                set_pair(&abc, None, S("c"), S("\u{e9}")),
                "Some(true) [a | 1 | b | 2 | c | \u{e9}]",
            ),
            (
                set_pair(&abc, None, S("3"), S("9")),
                "Some(true) [a | 1 | b | 2 | c | 3 | 3 | 9]",
            ),
            (
                set_pair(&twice, None, S("b"), S("9")),
                "Some(true) [a | 1 | b | 9 | a | 3]",
            ),
            // Not changed: a bad or a wide name or value, also with a good other one.
            (set_pair(&abc, None, S("a b"), S("9")), same),
            (set_pair(&abc, None, S(""), S("9")), same),
            (set_pair(&abc, None, S("a\u{100}"), S("9")), same),
            (set_pair(&abc, None, S("a"), S("x\ny")), same),
            (set_pair(&abc, None, S("a"), S("x\0")), same),
            (set_pair(&abc, None, S("a"), S("\u{100}")), same),
            (set_pair(&abc, None, S("new"), S("\u{20ac}")), same),
            (set_pair(&abc, None, S("a b"), S("\u{100}")), same),
            // Not changed: arguments of another type, a length that is no even whole number.
            (set_pair(&abc, None, N(1.0), S("9")), same),
            (set_pair(&abc, None, S("a"), N(9.0)), same),
            (set_pair(&abc, None, S("a"), Undef), same),
            (set_pair(&abc, Some(Undef), S("a"), S("9")), same),
            (set_pair(&abc, Some(S("6")), S("a"), S("9")), same),
            (set_pair(&abc, Some(N(5.0)), S("a"), S("9")), same),
            (set_pair(&abc, Some(N(0.5)), S("a"), S("9")), same),
            (set_pair(&abc, Some(N(-2.0)), S("a"), S("9")), same),
            (set_pair(&abc, Some(N(f64::NAN)), S("a"), S("9")), same),
            (set_pair(&abc, Some(N(f64::INFINITY)), S("a"), S("9")), same),
            // Not changed: a length that is not the real one.
            (set_pair(&abc, Some(N(0.0)), S("a"), S("9")), same),
            (set_pair(&abc, Some(N(4.0)), S("a"), S("9")), same),
            (set_pair(&abc, Some(N(4.0)), S("new"), S("9")), same),
            (set_pair(&abc, Some(N(8.0)), S("a"), S("9")), same),
            (
                set_pair(&abc, Some(N(4_294_967_294.0)), S("a"), S("9")),
                same,
            ),
            // Not changed: the name 2 times, a name that is no string.
            (
                set_pair(&twice, None, S("A"), S("9")),
                "Some(false) [a | 1 | b | 2 | a | 3]",
            ),
            (
                set_pair(&odd, None, S("a"), S("9")),
                "Some(false) [a | 1 | 5 | 2 | b | 3]",
            ),
            (
                set_pair(&odd, None, S("new"), S("9")),
                "Some(false) [a | 1 | 5 | 2 | b | 3]",
            ),
            // A name of 64 chars gets its lower case in the buffer, one of 65 in a String.
            (
                set_pair(&[], None, S(NAME_64), S("1")),
                "Some(true) [aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaz | 1]",
            ),
            (
                set_pair(&[], None, S(NAME_65), S("1")),
                "Some(true) [aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaz | 1]",
            ),
            // 128 pairs are read; 129 are not, and then nothing is changed.
            (
                ends(&set_pair(&long(128), None, S("Z"), S("9"))),
                "Some(true) [a | 1 .. z | 9] 256",
            ),
            (
                ends(&set_pair(&long(128), None, S("new"), S("9"))),
                "Some(true) [a | 1 .. new | 9] 258",
            ),
            (
                ends(&set_pair(&long(129), None, S("z"), S("9"))),
                "Some(false) [a | 1 .. z | 2] 258",
            ),
            (
                ends(&set_pair(&long(129), None, S("new"), S("9"))),
                "Some(false) [a | 1 .. z | 2] 258",
            ),
        ];
        let _ = done.send(rows);
    });
    let rows = wait
        .recv_timeout(Duration::from_secs(60))
        .expect("the calls of n.setPair end in 60 s");
    for (i, (got, want)) in rows.iter().enumerate() {
        assert_eq!(got, want, "row {i}");
    }
    // A list that is no object, and one that is no Array: nothing is changed.
    let r = with_cx(|cx| {
        let s = cx.new_string("a")?;
        let func = cx.new_builtin_closure(host_set_pair, "host", 4, Local::undefined());
        let args = [Local::number(1.0), Local::number(0.0), s.into(), s.into()];
        let number = cx.call(func, Local::undefined(), &args)?.as_bool();
        let like = cx.new_object();
        cx.create_data_property_or_throw(like, "0", s)?;
        cx.create_data_property_or_throw(like, "1", Local::number(5.0))?;
        cx.create_data_property_or_throw(like, "length", Local::number(2.0))?;
        let args = [like.into(), Local::number(2.0), s.into(), s.into()];
        let object = cx.call(func, Local::undefined(), &args)?.as_bool();
        Ok((number, object, cx.get(like, "1")?.as_number()))
    });
    assert_eq!(r, Ok((Some(false), Some(false), Some(5.0))));
}

/// Runs `f` on a thread, plain and under GC stress; each run must end in [`WATCHDOG`] (else its
/// thread is left and the test fails).
fn in_time(f: fn(bool) -> Result<(), String>) {
    for gc_stress in [false, true] {
        let (done, wait) = mpsc::channel::<Result<(), String>>();
        std::thread::spawn(move || {
            let _ = done.send(f(gc_stress));
        });
        let r = wait.recv_timeout(WATCHDOG);
        assert_eq!(r, Ok(Ok(())), "gc_stress {gc_stress}");
    }
}

#[test]
fn find_pair_gives_the_lib_contract() {
    use El::{N, S, Undef};
    in_time(|gc_stress| {
        with_cx_of(gc_stress, |cx| {
            let abc = [S("a"), S("1"), S("b"), S("2"), S("c"), S("a b")];
            let twice = [S("a"), S("1"), S("b"), S("2"), S("a"), S("3")];
            let odd = [S("a"), S("1"), N(5.0), S("2"), S("b"), S("3")];
            let names = [
                S("x"),
                S("1"),
                S(&LOWER_65[1..]),
                S("2"),
                S(LOWER_65),
                S("3"),
            ];
            let rows: Vec<(&[El], Option<El>, El, f64)> = vec![
                // The place of the only pair, or -1.
                (&abc, None, S("a"), 0.0),
                (&abc, None, S("B"), 2.0),
                (&abc, None, S("c"), 4.0),
                (&abc, None, S("new"), -1.0),
                (&abc, None, S("1"), -1.0),
                (&[], None, S("a"), -1.0),
                (&twice, None, S("b"), 2.0),
                (&names, None, S(NAME_64), 2.0),
                (&names, None, S(NAME_65), 4.0),
                // -2: the name 2 times, a name that is no string.
                (&twice, None, S("A"), -2.0),
                (&odd, None, S("a"), -2.0),
                (&odd, None, S("new"), -2.0),
                // -2: a bad or a wide name, an argument of another type.
                (&abc, None, S("a b"), -2.0),
                (&abc, None, S(""), -2.0),
                (&abc, None, S("\u{e9}"), -2.0),
                (&abc, None, S("a\u{100}"), -2.0),
                (&abc, None, N(1.0), -2.0),
                (&abc, None, Undef, -2.0),
                // -2: a length that is not the real one, or is no even whole number.
                (&abc, Some(N(0.0)), S("a"), -2.0),
                (&abc, Some(N(4.0)), S("a"), -2.0),
                (&abc, Some(N(8.0)), S("a"), -2.0),
                (&abc, Some(N(5.0)), S("a"), -2.0),
                (&abc, Some(N(-2.0)), S("a"), -2.0),
                (&abc, Some(N(f64::NAN)), S("a"), -2.0),
                (&abc, Some(N(f64::INFINITY)), S("a"), -2.0),
                (&abc, Some(S("6")), S("a"), -2.0),
                (&abc, Some(Undef), S("a"), -2.0),
            ];
            let func = cx.new_builtin_closure(host_find_pair, "host", 3, Local::undefined());
            for (i, (list, length, name, want)) in rows.into_iter().enumerate() {
                let a = array_of(cx, list)?;
                let before = elements(cx, a)?;
                let length = local_of(cx, length.unwrap_or(N(list.len() as f64)))?;
                let name = local_of(cx, name)?;
                let r = cx.call(func, Local::undefined(), &[a.into(), length, name])?;
                assert_eq!(r.as_number(), Some(want), "row {i}");
                assert_eq!(elements(cx, a)?, before, "row {i}: the list changed");
            }
            // 128 pairs are read; 129 are not.
            for (pairs, want) in [(128, 254.0), (129, -2.0)] {
                let a = array_of(cx, &long(pairs))?;
                let args = [
                    a.into(),
                    Local::number(2.0 * pairs as f64),
                    local_of(cx, S("Z"))?,
                ];
                let r = cx.call(func, Local::undefined(), &args)?;
                assert_eq!(r.as_number(), Some(want), "{pairs} pairs");
            }
            // A list that is no object, and one that is no Array.
            let like = cx.new_object();
            cx.create_data_property_or_throw(like, "length", Local::number(0.0))?;
            for list in [Local::number(1.0), like.into()] {
                let args = [list, Local::number(0.0), local_of(cx, S("a"))?];
                let r = cx.call(func, Local::undefined(), &args)?;
                assert_eq!(r.as_number(), Some(-2.0));
            }
            Ok(())
        })
    });
}

#[test]
fn copy_list_gives_the_lib_contract() {
    use El::{N, S, Undef};
    in_time(|gc_stress| {
        with_cx_of(gc_stress, |cx| {
            let abc = [S("a"), S("1"), S("b"), S("a b"), S("a"), S("\u{e9}")];
            let rows: Vec<(&[El], Option<El>, bool)> = vec![
                // A copy.
                (&abc, None, true),
                (&abc[..4], None, true),
                (&abc[..2], None, true),
                (&[], None, true),
                // An empty value at each place.
                (&[S("a"), S(""), S("b"), S("2")], None, false),
                (
                    &[S("a"), S("1"), S("b"), S(""), S("c"), S("3")],
                    None,
                    false,
                ),
                (&[S("a"), S("1"), S("b"), S("")], None, false),
                // An element that is no string.
                (&[N(1.0), S("1"), S("b"), S("2")], None, false),
                (&[S("a"), S("1"), S("b"), Undef], None, false),
                // A length that is not the real one, or is no even whole number.
                (&abc, Some(N(0.0)), false),
                (&abc, Some(N(4.0)), false),
                (&abc, Some(N(8.0)), false),
                (&abc, Some(N(5.0)), false),
                (&abc, Some(N(-2.0)), false),
                (&abc, Some(N(f64::NAN)), false),
                (&abc, Some(N(f64::INFINITY)), false),
                (&abc, Some(S("6")), false),
                (&abc, Some(Undef), false),
            ];
            let func = cx.new_builtin_closure(host_copy_list, "host", 2, Local::undefined());
            for (i, (list, length, copied)) in rows.into_iter().enumerate() {
                let a = array_of(cx, list)?;
                let before = elements(cx, a)?;
                let length = local_of(cx, length.unwrap_or(N(list.len() as f64)))?;
                let r = cx.call(func, Local::undefined(), &[a.into(), length])?;
                if copied {
                    // Another array with the same elements: a change of one is not in the other.
                    let c = r.as_array().expect("an array");
                    assert_eq!(elements(cx, c)?, before, "row {i}");
                    cx.create_data_property_index_or_throw(c, 0, Local::number(7.0))?;
                } else {
                    assert_eq!(r.as_number(), Some(0.0), "row {i}");
                }
                assert_eq!(elements(cx, a)?, before, "row {i}: the list changed");
            }
            // 32 pairs are copied; 33 and 129 are not.
            for (pairs, copied) in [(32, true), (33, false), (129, false)] {
                let a = array_of(cx, &long(pairs))?;
                let args = [a.into(), Local::number(2.0 * pairs as f64)];
                let r = cx.call(func, Local::undefined(), &args)?;
                match r.as_array() {
                    Some(c) if copied => assert_eq!(elements(cx, c)?, elements(cx, a)?),
                    _ => assert_eq!((r.as_number(), copied), (Some(0.0), false), "{pairs} pairs"),
                }
            }
            // A list that is no object, and one that is no Array.
            let like = cx.new_object();
            cx.create_data_property_or_throw(like, "length", Local::number(0.0))?;
            for list in [Local::number(1.0), like.into()] {
                let r = cx.call(func, Local::undefined(), &[list, Local::number(0.0)])?;
                assert_eq!(r.as_number(), Some(0.0));
            }
            Ok(())
        })
    });
}

/// Runs the eval code `code` on a runtime of a thread with a large stack (with `gc_stress`,
/// the heap of `ep9rt --gc-stress`) under the watchdog; the output and the exit status.
fn run(code: &str, gc_stress: bool) -> (String, u8) {
    let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let mut opts = RuntimeOptions {
        entry: Entry::Eval {
            code: code.to_string(),
            kind: EntryKind::Auto,
        },
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    };
    if gc_stress {
        opts.heap.gc_stress = 1;
        opts.heap.verify_after_gc = true;
    }
    let fired = Arc::new(AtomicBool::new(false));
    let fired_in = Arc::clone(&fired);
    let (done, wait) = mpsc::channel::<()>();
    let joined = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(opts).ok()?;
            let handle = rt.isolate().terminate_handle();
            let watchdog = std::thread::spawn(move || {
                if let Err(RecvTimeoutError::Timeout) = wait.recv_timeout(WATCHDOG) {
                    fired_in.store(true, Ordering::SeqCst);
                    handle.terminate();
                }
            });
            let status = rt.run_main();
            drop(done);
            let _ = watchdog.join();
            Some(status)
        })
        .ok()
        .and_then(|t| t.join().ok())
        .flatten();
    let text =
        String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner)).into_owned();
    assert!(
        !fired.load(Ordering::SeqCst),
        "the watchdog stopped the run after {} s:\n{text}",
        WATCHDOG.as_secs()
    );
    let status = joined.unwrap_or_else(|| panic!("the runtime did not run:\n{text}"));
    (text, status)
}

/// Runs `code` plain and under GC stress; both give `want` and exit status 0.
fn check(code: &str, want: &str) {
    for gc_stress in [false, true] {
        let (out, status) = run(code, gc_stress);
        assert_eq!(out, want, "gc_stress {gc_stress}");
        assert_eq!(status, 0, "gc_stress {gc_stress}: {out}");
    }
}

const CLASSES: &str = r#"const show = (v) => JSON.stringify(v);
const h = new Headers([['b', '1'], ['a', '2'], ['B', '3'], ['set-cookie', 'x'], ['set-cookie', 'y']]);
print(show([...h]));
print(h.get('b'), h.get('set-cookie'), h.has('A'), h.get('zz'), show(h.getSetCookie()));
h.set('a', ' 9 ');
h.delete('B');
print([...h.keys()].join(','), show(h.get('a')));
const c = new Headers(h);
c.append('C', 'z');
print([...c.keys()].join(','), [...h.keys()].join(','));
print(new Headers({ 'X-A': '\t v \r\n', b: 'é' }).get('x-a'), show(new Headers({ b: 'é' }).get('b')));
const seen = [];
c.forEach((v, k) => { seen[seen.length] = k + '=' + v; });
print(seen.join(';'));
for (const [n, v] of [['a b', 'x'], ['a', 'x\ny'], ['aĀ', 'x']]) {
  try { c.append(n, v); } catch (e) { print(e.name, show(e.message)); }
}
try { Headers.prototype.get.call({}, 'a'); } catch (e) { print(e.name, e.code, e.message); }
try { c.keys().next.call({}); } catch (e) { print(e.name, e.message); }
print(Object.prototype.toString.call(h), Object.prototype.toString.call(h.entries()));
"#;

const CLASSES_OUT: &str = r#"[["a","2"],["b","1, 3"],["set-cookie","x"],["set-cookie","y"]]
1, 3 x, y true null ["x","y"]
a,set-cookie,set-cookie "9"
a,c,set-cookie,set-cookie a,set-cookie,set-cookie
v "é"
a=9;c=z;set-cookie=x;set-cookie=y
TypeError "Headers.append: \"a b\" is an invalid header name."
TypeError "Headers.append: \"x\ny\" is an invalid header value."
TypeError "Cannot convert argument to a ByteString because the character at index 1 has a value of 256 which is greater than 255."
TypeError ERR_INVALID_THIS Illegal invocation
TypeError 'next' called on an object that does not implement interface Headers Iterator.
[object Headers] [object Headers Iterator]
"#;

#[test]
fn headers_give_node_results() {
    check(CLASSES, CLASSES_OUT);
}

/// A Headers as the HeadersInit of a Headers, Request or Response (codex review r1, F2):
/// undici copies one joined value per name (`entriesList`), which the fill then trims, so a
/// join that ends in an empty value loses its last space. The copies that are not a
/// HeadersInit (a Request as the input, a clone) keep the joined value as it is.
const COPY: &str = r#"const show = (v) => JSON.stringify(v);
// A Headers as HeadersInit gives one joined value per name (each set-cookie value its own),
// which the fill then trims: a join that ends in an empty value loses its last space.
const ends = new Headers();
ends.append('x', 'a');
ends.append('x', '');
ends.append('cookie', 'c');
ends.append('cookie', ' ');
ends.append('set-cookie', 's');
ends.append('set-cookie', '');
const endsCopy = new Headers(ends);
print('copy empty last', show([endsCopy.get('x'), endsCopy.get('cookie'), endsCopy.getSetCookie(), [...endsCopy]]));
print('copy and iterable copy', show([new Headers(ends).get('x'), new Headers([...ends]).get('x')]));
endsCopy.append('x', 'b');
print('copy empty last append', show(endsCopy.get('x')));
print('copy empty last init', show([new Response('b', { headers: ends }).headers.get('x'), new Request('http://a/', { headers: ends }).headers.get('x')]));
print('copy empty middle', show(new Headers(new Headers([['x', 'a'], ['x', ''], ['x', 'b']])).get('x')));
print('copy empty 2 last', show(new Headers(new Headers([['x', 'a'], ['x', ''], ['x', '']])).get('x')), show(new Headers(new Headers([['x', ''], ['x', '']])).get('x')));
// The copies that are not a HeadersInit keep the joined value as it is.
const rq = new Request('http://a/');
rq.headers.append('x', 'a');
rq.headers.append('x', '');
const rs = new Response('b', { headers: ends });
rs.headers.append('y', '1');
rs.headers.append('y', '');
print('copy no init', show([new Request(rq).headers.get('x'), new Request(rq, { method: 'PUT' }).headers.get('x'), rq.clone().headers.get('x'), rs.clone().headers.get('y')]));
print('copy init headers', show([new Request(rq, { headers: rq.headers }).headers.get('x'), new Response(null, rs).headers.get('y')]));
"#;

const COPY_OUT: &str = r#"copy empty last ["a,","c;",["s",""],[["cookie","c;"],["set-cookie","s"],["set-cookie",""],["x","a,"]]]
copy and iterable copy ["a,","a,"]
copy empty last append "a,, b"
copy empty last init ["a,","a,"]
copy empty middle "a, , b"
copy empty 2 last "a, ," ","
copy no init ["a, ","a, ","a, ","1, "]
copy init headers ["a,","1,"]
"#;

#[test]
fn a_headers_copy_joins_then_trims() {
    check(COPY, COPY_OUT);
}

const BODIES: &str = r#"const show = (v) => JSON.stringify(v);
(async () => {
  const r = new Response('\ufeffhi', { status: 201, statusText: 'Made', headers: { 'X-A': '1' } });
  print(r.status, r.ok, r.statusText, r.type, show(r.url), r.redirected, show([...r.headers]));
  const c = r.clone();
  print(await r.text(), r.bodyUsed, c.bodyUsed, show(await c.json().catch((e) => e.name)));
  const b = new Response(new Uint8Array([0xef, 0xbb, 0xbf, 0x7b, 0x7d]));
  print(show(await b.json()), b.headers.get('content-type'));
  const j = Response.json({ a: [1, 'x'] }, { status: 202 });
  print(j.status, j.headers.get('content-type'), show(await j.json()));
  const u = new Response(new URLSearchParams('a=1&b=é'));
  print(u.headers.get('content-type'), new Uint8Array(await u.arrayBuffer()).length);
  const s = new Response('abc');
  const h = s.body;
  print(String(h), h.locked, s.body === h, s.bodyUsed);
  const s2 = new Response(h, s);
  print(await s2.text(), s.bodyUsed, s2.bodyUsed, h.locked);
  try { await s.text(); } catch (e) { print(e.name, e.message); }
  try { new Response(h); } catch (e) { print(e.name, e.message); }
  const q = new Request('http://a.example/p?q#f', { method: 'post', body: 'x=1', headers: [['Accept', 'a']] });
  print(q.method, q.url, q.mode, q.bodyUsed, show([...q.headers]));
  const q2 = new Request(q, { headers: { b: '2' } });
  print(q.bodyUsed, q2.bodyUsed, await q2.text(), show([...q2.headers]));
  try { new Request(q); } catch (e) { print(e.name, e.message); }
  print(await new Response(null).text() === '', new Response(null).body, (await new Response().bytes()).length);
})();
"#;

const BODIES_OUT: &str = r#"201 true Made default "" false [["content-type","text/plain;charset=UTF-8"],["x-a","1"]]
hi true false "SyntaxError"
{} null
202 application/json {"a":[1,"x"]}
application/x-www-form-urlencoded;charset=UTF-8 12
[object ReadableStream] false true false
abc true true true
TypeError Body is unusable: Body has already been read
TypeError Response body object should not be disturbed or locked
POST http://a.example/p?q#f cors false [["accept","a"],["content-type","text/plain;charset=UTF-8"]]
true false x=1 [["b","2"]]
TypeError Cannot construct a Request with a Request object that has already been used.
true null 0
"#;

#[test]
fn requests_and_responses_give_node_results() {
    check(BODIES, BODIES_OUT);
}

/// The parts that are not in the MVP: ep9_rt's TypeErrors (node has them all).
const STUBS: &str = r#"const r = new Response('x');
for (const f of [() => Response.error(), () => Response.redirect('http://a/'), () => new Request('http://a/').signal, () => new Request('http://a/', { signal: {} }), () => r.body.getReader(), () => r.body.tee(), () => new Response({ [Symbol.asyncIterator]() {} }), () => new r.body.constructor()]) {
  try { f(); print('no throw'); } catch (e) { print(e.name, e.message); }
}
(async () => {
  for (const p of [r.blob(), r.formData(), new Request('http://a/').blob(), new Request('http://a/').formData()]) {
    try { await p; } catch (e) { print(e.name, e.message); }
  }
  print(r.bodyUsed, r.body.locked, await r.text());
})();
"#;

#[test]
fn the_parts_not_in_the_mvp_throw() {
    check(
        STUBS,
        "TypeError ep9_rt: Response.error is not in the MVP\n\
         TypeError ep9_rt: Response.redirect is not in the MVP\n\
         TypeError ep9_rt: Request.prototype.signal is not in the MVP\n\
         TypeError ep9_rt: Request.prototype.signal is not in the MVP\n\
         TypeError ep9_rt: ReadableStream is not in the MVP\n\
         TypeError ep9_rt: ReadableStream is not in the MVP\n\
         TypeError ep9_rt: ReadableStream is not in the MVP\n\
         TypeError ep9_rt: ReadableStream is not in the MVP\n\
         TypeError ep9_rt: Response.prototype.blob is not in the MVP\n\
         TypeError ep9_rt: Response.prototype.formData is not in the MVP\n\
         TypeError ep9_rt: Request.prototype.blob is not in the MVP\n\
         TypeError ep9_rt: Request.prototype.formData is not in the MVP\n\
         false false x\n",
    );
}

/// Many Headers kept across collections: each keeps its own list (no cross-talk after a GC).
fn many(rounds: u32) -> String {
    format!(
        r#"const ROUNDS = {rounds};
const keep = [];
for (let r = 0; r < ROUNDS; r++) {{
  const h = new Headers({{ a: String(r) }});
  h.append('B', 'v' + r);
  h.append('set-cookie', 'c' + r);
  h.append('set-cookie', 'd' + r);
  keep[keep.length] = h;
  if (r % 25 === 0) gc();
}}
gc();
let bad = 0;
let sum = 0;
for (let r = 0; r < ROUNDS; r++) {{
  const h = keep[r];
  const cookies = h.getSetCookie();
  if (h.get('a') !== String(r) || h.get('b') !== 'v' + r || cookies[1] !== 'd' + r) bad++;
  for (const [k, v] of h) sum += k.length + v.length;
}}
print('rounds', ROUNDS, 'bad', bad, 'sum', sum);
"#
    )
}

#[test]
fn many_headers_keep_their_lists_across_collections() {
    // 500 rounds plain; 30 under GC stress (a collection before every allocation).
    let (out, status) = run(&many(500), false);
    assert_eq!(out, "rounds 500 bad 0 sum 18060\n");
    assert_eq!(status, 0);
    let (out, status) = run(&many(30), true);
    assert_eq!(out, "rounds 30 bad 0 sum 950\n");
    assert_eq!(status, 0);
}

/// Many Headers with sets and copies kept across collections: each copy has its own list.
fn many_sets(rounds: u32) -> String {
    format!(
        r#"const ROUNDS = {rounds};
const keep = [];
for (let r = 0; r < ROUNDS; r++) {{
  const h = new Headers({{ a: String(r) }});
  h.set('X-B', ' v' + r + ' ');
  h.set('A', 'n' + r);
  for (let j = 0; j < 4; j++) h.set('K-' + j, r + '-' + j);
  const c = new Headers(h);
  c.set('x-b', 'w' + r);
  c.set('only-c', 'c' + r);
  keep[keep.length] = [h, new Response('b', {{ headers: c }}).headers];
  if (r % 25 === 0) gc();
}}
gc();
let bad = 0;
let sum = 0;
for (let r = 0; r < ROUNDS; r++) {{
  const [h, c] = keep[r];
  if (h.get('a') !== 'n' + r || c.get('a') !== 'n' + r) bad++;
  if (h.get('x-b') !== 'v' + r || c.get('x-b') !== 'w' + r) bad++;
  if (h.has('only-c') || c.get('only-c') !== 'c' + r) bad++;
  for (let j = 0; j < 4; j++) if (h.get('k-' + j) !== r + '-' + j || c.get('k-' + j) !== r + '-' + j) bad++;
  for (const [k, v] of h) sum += k.length + v.length;
  for (const [k, v] of c) sum += k.length + v.length;
}}
print('rounds', ROUNDS, 'bad', bad, 'sum', sum);
"#
    )
}

#[test]
fn many_sets_and_copies_keep_their_lists() {
    // 500 rounds plain; 30 under GC stress (a collection before every allocation).
    let (out, status) = run(&many_sets(500), false);
    assert_eq!(out, "rounds 500 bad 0 sum 65570\n");
    assert_eq!(status, 0);
    let (out, status) = run(&many_sets(30), true);
    assert_eq!(out, "rounds 30 bad 0 sum 3500\n");
    assert_eq!(status, 0);
}

/// Many Responses and Requests kept across collections: each keeps its body, status, headers
/// and url (no cross-talk after a GC).
fn many_bodies(rounds: u32) -> String {
    format!(
        r#"const ROUNDS = {rounds};
const keep = [];
for (let r = 0; r < ROUNDS; r++) {{
  const res = new Response('b' + r, {{ status: 200 + (r % 4), headers: {{ a: String(r) }} }});
  const req = new Request('http://h.example/' + r, {{ method: 'POST', body: 'q' + r }});
  keep[keep.length] = [res, req];
  if (r % 25 === 0) gc();
}}
gc();
(async () => {{
  let bad = 0;
  let sum = 0;
  for (let r = 0; r < ROUNDS; r++) {{
    const [res, req] = keep[r];
    const t = await res.text();
    const u = await req.text();
    if (t !== 'b' + r || u !== 'q' + r || res.headers.get('a') !== String(r) || res.status !== 200 + (r % 4) || req.url !== 'http://h.example/' + r) bad++;
    sum += t.length + u.length + res.status;
  }}
  print('rounds', ROUNDS, 'bad', bad, 'sum', sum);
}})();
"#
    )
}

#[test]
fn many_bodies_keep_their_state_across_collections() {
    // 500 rounds plain; 30 under GC stress.
    let (out, status) = run(&many_bodies(500), false);
    assert_eq!(out, "rounds 500 bad 0 sum 104530\n");
    assert_eq!(status, 0);
    let (out, status) = run(&many_bodies(30), true);
    assert_eq!(out, "rounds 30 bad 0 sum 6203\n");
    assert_eq!(status, 0);
}

/// RT-PRIMORDIALS: lib/fetch.js runs at the first read of a fetch global, after user code; it
/// calls host functions, not these built-ins, so a patch of them before that read changes
/// nothing (node's output is that of the same code with no patch). A built-in that the lib takes
/// when it runs is not in this list: a patch of it before that read reaches the lib (gap G15),
/// such as `String.prototype.slice` on the path of a text with 2 leading BOMs.
const PATCHED: &str = r#"TextDecoder.prototype.decode = function () { return 'patched'; };
Object.defineProperty(URL.prototype, 'href', { get() { return 'patched'; } });
Array.prototype.push = function () { throw new Error('push'); };
String.prototype.toLowerCase = function () { return 'patched'; };
const h = new Headers({ 'X-Y': ' v ' });
h.append('Set-Cookie', 'a');
h.append('set-cookie', 'b');
h.append('Accept', 'x');
h.append('accept', 'y');
print(h.get('x-y'), JSON.stringify(h.getSetCookie()), JSON.stringify([...h]));
const res = new Response('body', { status: 201, headers: h });
const req = new Request('http://a.example/x', { method: 'post', body: new Uint8Array([104, 105]), headers: [['A', '1']] });
(async () => {
  print(await res.text(), res.status, JSON.stringify([...res.headers].length), await req.text(), req.url, req.method, JSON.stringify([...req.headers]));
  print(JSON.stringify(await new Response('﻿﻿hi').text()));
})();
"#;

#[test]
fn patched_built_ins_do_not_change_results() {
    check(
        PATCHED,
        "v [\"a\",\"b\"] [[\"accept\",\"x, y\"],[\"set-cookie\",\"a\"],[\"set-cookie\",\"b\"],[\"x-y\",\"v\"]]\n\
         body 201 5 hi http://a.example/x POST [[\"a\",\"1\"]]\n\
         \"hi\"\n",
    );
}

/// A patch of a built-in after the first read of `Headers` does not reach a set, a record or a
/// copy: `go` gives the same texts before and after the patches, and no patch is called. With a
/// setter at `Array.prototype[0]`, only a set on an empty Headers and a copy of 3 pairs are run:
/// the stores of the JS steps (convertRecord) call such a setter.
const PATCHED_LATER: &str = r#"const go = () => {
  const out = [];
  const add = (v) => { out[out.length] = v; };
  const h = new Headers({ 'X-Y': ' v ', b: '2' });
  h.set('X-Y', ' 9 ');
  h.set('C', '3');
  const c = new Headers(h);
  c.set('b', '');
  add([...h]);
  add([...c]);
  add([h.get('X-y'), h.get('zz'), c.get('B'), c.has('C'), c.has('zz')]);
  const five = new Headers({ a: '1', b: '2', d: '4', e: '5', f: '6' });
  const d = new Headers(five);
  d.delete('B');
  d.delete('zz');
  add([...five]);
  add([...d]);
  add([...new Response('x', { headers: c }).headers]);
  for (const f of [() => h.set('a', 'x\u0100'), () => h.set('a b', 'x'), () => new Headers({ 'a\u0100': '1' }), () => new Headers({ a: Symbol('v') })]) {
    try { f(); add('no throw'); } catch (e) { add(e.message); }
  }
  return JSON.stringify(out);
};
const before = go();
let calls = 0;
const patched = () => { calls++; throw new Error('patched'); };
String.prototype.charCodeAt = patched;
String.prototype.toLowerCase = patched;
Array.prototype.slice = patched;
Array.prototype.push = patched;
Object.defineProperty(Array, Symbol.species, { get: patched, configurable: true });
Object.defineProperty(Array.prototype, 'constructor', { get: patched, configurable: true });
const after = go();
print(calls, before === after);
print(after);
const h = new Headers();
const three = new Headers({ a: '1', b: '2', c: '3' });
Object.defineProperty(Array.prototype, 0, { get: patched, set: patched, configurable: true });
h.set('X-A', ' 1 ');
const copy = new Headers(three);
delete Array.prototype[0];
print(calls, JSON.stringify([...h]), JSON.stringify([...copy]));
"#;

#[test]
fn patched_built_ins_after_the_first_read() {
    let wide = "Cannot convert argument to a ByteString because the character at index 1 has a \
                value of 256 which is greater than 255.";
    let lists = r#"[["b","2"],["c","3"],["x-y","9"]],[["b",""],["c","3"],["x-y","9"]],["9",null,"",true,false],[["a","1"],["b","2"],["d","4"],["e","5"],["f","6"]],[["a","1"],["d","4"],["e","5"],["f","6"]],[["b",""],["c","3"],["content-type","text/plain;charset=UTF-8"],["x-y","9"]]"#;
    let name = r#"Headers.set: \"a b\" is an invalid header name."#;
    let symbol = r#"Headers constructor: init[\"a\"] is a symbol, which cannot be converted to a ByteString."#;
    check(
        PATCHED_LATER,
        &format!(
            "0 true\n[{lists},\"{wide}\",\"{name}\",\"{wide}\",\"{symbol}\"]\n0 [[\"x-a\",\"1\"]] [[\"a\",\"1\"],[\"b\",\"2\"],[\"c\",\"3\"]]\n"
        ),
    );
}

/// The lazy global (ep9's form; node's is a data property from the start): an accessor and no
/// record before the first read; the record and node's data property after it.
const LAZY: &str = r#"const K = globalThis[Symbol.for('ep9.rt')];
const d0 = Object.getOwnPropertyDescriptor(globalThis, 'Headers');
print(typeof d0.get, d0.get.name, typeof d0.set, d0.set.name, d0.enumerable, d0.configurable);
print('made', K.mods['ep9:fetch'] !== undefined);
const H = Headers;
const d1 = Object.getOwnPropertyDescriptor(globalThis, 'Headers');
print('value' in d1, d1.writable, d1.enumerable, d1.configurable, d1.value === H);
print('record', K.mods['ep9:fetch'].Headers === H, typeof H);
"#;

#[test]
fn the_global_is_lazy() {
    check(
        LAZY,
        "function get Headers function set Headers false true\n\
         made false\n\
         true true false true true\n\
         record true function\n",
    );
}

/// The 3 globals share one record: a read of one makes it; the others stay accessors until
/// their own read.
const LAZY_ALL: &str = r#"const K = globalThis[Symbol.for('ep9.rt')];
for (const n of ['Request', 'Response']) {
  const d = Object.getOwnPropertyDescriptor(globalThis, n);
  print(n, typeof d.get, d.get.name, d.set.name, d.enumerable, d.configurable);
}
print('made', K.mods['ep9:fetch'] !== undefined);
const R = Response;
print('made', K.mods['ep9:fetch'] !== undefined, typeof Object.getOwnPropertyDescriptor(globalThis, 'Request').get, K.mods['ep9:fetch'].Response === R);
const Q = Request;
print('value' in Object.getOwnPropertyDescriptor(globalThis, 'Request'), K.mods['ep9:fetch'].Request === Q);
"#;

#[test]
fn the_globals_share_one_record() {
    check(
        LAZY_ALL,
        "Request function get Request set Request false true\n\
         Response function get Response set Response false true\n\
         made false\n\
         made true function true\n\
         true true\n",
    );
}

/// A write before the first read: the global is the written value; the lib never runs.
const WRITE_FIRST: &str = r#"Headers = 5;
const K = globalThis[Symbol.for('ep9.rt')];
const d = Object.getOwnPropertyDescriptor(globalThis, 'Headers');
print(d.value, d.writable, d.enumerable, d.configurable, K.mods['ep9:fetch'] === undefined);
"#;

#[test]
fn a_write_first_keeps_the_value() {
    check(WRITE_FIRST, "5 true false true true\n");
}

/// H40 rule 9: a broken keep-table entry is a TypeError, not a panic.
const BROKEN: &str = r#"const K = globalThis[Symbol.for('ep9.rt')];
K.mods['ep9:fetch'] = 5;
try { Headers; } catch (e) { print(e.name, e.message); }
"#;

#[test]
fn a_broken_record_is_a_type_error() {
    check(
        BROKEN,
        "TypeError ep9_rt: an internal record is not an object\n",
    );
}

/// H40 rule 9 for the record of the global `performance` (`web/performance.rs`, R40 W2-2): a
/// broken entry is a TypeError, not a panic; a write keeps a new record.
const BROKEN_PERFORMANCE: &str = r#"const K = globalThis[Symbol.for('ep9.rt')];
K.mods['ep9:performance'] = 5;
try { performance; } catch (e) { print(e.name, e.message); }
performance = 7;
print(performance, typeof K.mods['ep9:performance']);
"#;

#[test]
fn a_broken_performance_record_is_a_type_error() {
    check(
        BROKEN_PERFORMANCE,
        "TypeError ep9_rt: the keep table entry ep9:performance is broken\n7 object\n",
    );
}

/// The record of lib/url.js gives n.isURLSearchParams: a broken entry is a TypeError too.
const BROKEN_URL: &str = r#"const K = globalThis[Symbol.for('ep9.rt')];
const keep = K.mods['ep9:url'];
K.mods['ep9:url'] = { isURLSearchParams: 5 };
try { Response; } catch (e) { print(e.name, e.message); }
K.mods['ep9:url'] = keep;
print(typeof Response, K.mods['ep9:fetch'].Response === Response);
"#;

#[test]
fn a_broken_url_record_is_a_type_error() {
    check(
        BROKEN_URL,
        "TypeError ep9_rt: the keep table entry ep9:url is broken\n\
         function true\n",
    );
}

/// R40 W4-4: the 2 entries of the record for `Ep9.serve`. A Request of `serveRequest` is a full
/// Request (its header list comes from the server at the first read: `src/serve.rs`; here the
/// request is closed, so each place that reads it throws). `takeResponse` gives the record of a
/// Response once, and null for any other value, with no throw.
const SERVE_ENTRIES: &str = r#"const { serveRequest, takeResponse } = (Response, globalThis[Symbol.for('ep9.rt')].mods['ep9:fetch']);
const t = (f) => { try { print(f()); } catch (e) { print(e.name + ': ' + e.message); } };
const rid = 2 ** 26;
const q = serveRequest('POST', 'http://a.example/x', new Uint8Array([104, 105]), rid);
print(q instanceof Request, q.method, q.url, q.bodyUsed, q.mode, q.redirect, Object.keys(q).length);
t(() => q.headers);
t(() => q.clone());
t(() => new Request(q));
print(new Request(q, { headers: { a: 'b' } }).headers.get('a'), q.bodyUsed);
const r = new Response('body', { status: 201, headers: { 'X-A': 'b' } });
const s = takeResponse(r);
print(s.status, s.src, JSON.stringify(s.hlist), r.bodyUsed);
t(() => takeResponse(r));
const empty = new Response(null);
print(takeResponse(empty).src, takeResponse(empty).src, empty.bodyUsed);
class Sub extends Response {}
print(takeResponse(new Sub('sub')).src);
const moved = new Response('moved');
Object.setPrototypeOf(moved, null);
print(takeResponse(moved).src);
const h = new Response('handle');
const copy = new Response(h.body, h);
print(takeResponse(copy).src, h.bodyUsed);
for (const v of [undefined, null, 1, 'x', {}, () => 1, Promise.resolve(1), { __proto__: Response.prototype }]) {
  if (takeResponse(v) !== null) print('not null', typeof v);
}
t(() => takeResponse(new Proxy({}, { getPrototypeOf() { throw new Error('trap'); } })));
const locked = new Response('x');
locked.text();
t(() => takeResponse(locked));
"#;

#[test]
fn the_entries_for_the_server() {
    let closed = "TypeError: ep9: the request is closed\n";
    let used = "TypeError: Response body object should not be disturbed or locked\n";
    check(
        SERVE_ENTRIES,
        &format!(
            "true POST http://a.example/x false cors follow 0\n\
             {closed}{closed}{closed}\
             b true\n\
             201 body [\"x-a\",\"b\",\"content-type\",\"text/plain;charset=UTF-8\"] true\n\
             {used}\
             null null false\n\
             sub\n\
             moved\n\
             handle true\n\
             Error: trap\n\
             {used}"
        ),
    );
}
