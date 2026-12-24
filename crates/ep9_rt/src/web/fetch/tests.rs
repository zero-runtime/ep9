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

use ep9_vm::{Args, Cx, HostFn, JsArray, JsKey, JsObject, JsResult, Local};

use super::headers::{
    host_copy_list, host_header_name, host_header_value, host_headers_methods, host_is_token,
    host_well_formed, host_wide_at,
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

/// An element of a test header list, or an argument.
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

/// The first and the last pair and the number of elements of an [`elements`] string.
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

/// Sentinel slow-path stub: records `"slow:<tag>:<argc>"` when the host fast path delegates.
fn stub_slow<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let tag = cx.to_rust_string(cx.closure_data(args.callee()))?;
    let argc = args.get(1).as_number().unwrap_or(-1.0) as i64;
    Ok(cx.new_string(&format!("slow:{tag}:{argc}"))?.into())
}

/// Sentinel `badThis`: throws `TypeError("bad-this")`.
fn stub_bad_this<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error("bad-this"))
}

/// The builtin methods of [`host_headers_methods`] with stubs for the functions of the lib, and the
/// private name of their Headers.
struct Stubs<'s> {
    methods: Local<'s, JsObject>,
    name: Local<'s, JsKey>,
}

impl<'s> Stubs<'s> {
    /// Calls the method `m` on a Headers with the state `s`.
    fn call(
        &self,
        cx: &mut Cx<'s>,
        m: Local<'s>,
        s: Local<'s, JsArray>,
        args: &[Local<'s>],
    ) -> JsResult<Local<'s>> {
        let headers = cx.new_private_object(self.methods, self.name, s);
        cx.call(m, headers, args)
    }
}

/// Builds the builtin methods from [`host_headers_methods`] wired to the stubs.
fn make_stub_methods<'s>(cx: &mut Cx<'s>) -> JsResult<Stubs<'s>> {
    let parts = cx.new_array();
    let proto = cx.new_object();
    let (name, iterator) = (cx.new_private_name("#s"), cx.new_private_name("#s"));
    for (i, name) in [(0, name), (1, iterator)] {
        let object = cx.new_private_object(proto, name, Local::null());
        cx.create_data_property_index_or_throw(parts, i, object)?;
    }
    for (i, tag) in [
        (2, "append"),
        (3, "delete"),
        (4, "get"),
        (5, "has"),
        (6, "set"),
        (7, "forEach"),
        (9, "sort"),
    ] {
        let label = cx.new_string(tag)?;
        let f = cx.new_builtin_closure(stub_slow, tag, 4, label);
        cx.create_data_property_index_or_throw(parts, i, f)?;
    }
    let bad = cx.new_builtin_closure(stub_bad_this, "badThis", 0, Local::undefined());
    cx.create_data_property_index_or_throw(parts, 8, bad)?;
    let factory = cx.new_builtin_closure(
        host_headers_methods,
        "headersMethods",
        1,
        Local::undefined(),
    );
    let out = cx.call(factory, Local::undefined(), &[parts.into()])?;
    Ok(Stubs {
        methods: out.as_object().expect("methods object"),
        name,
    })
}

/// Makes a 3-slot Headers state array `[list, sorted, flags]`.
fn make_state<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    flags: u32,
) -> JsResult<Local<'s, JsArray>> {
    let s = cx.new_array();
    cx.create_data_property_index_or_throw(s, 0, list)?;
    // Non-null marker in sorted slot so tests can verify invalidation on mutation vs preservation.
    let marker = cx.new_string("cached")?;
    cx.create_data_property_index_or_throw(s, 1, marker)?;
    cx.create_data_property_index_or_throw(s, 2, Local::number(f64::from(flags)))?;
    Ok(s)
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
fn headers_methods_host_contract() {
    use El::{N, S, Undef};
    in_time(|gc_stress| {
        with_cx_of(gc_stress, |cx| {
            let stubs = make_stub_methods(cx)?;
            // Wrong receiver throws badThis BEFORE touching arguments.
            for name in [
                "append", "delete", "get", "has", "set", "forEach", "keys", "values", "entries",
            ] {
                let m = cx.get(stubs.methods, name)?;
                let Err(t) = cx.call(m, Local::undefined(), &[]) else {
                    panic!("{name} of no Headers");
                };
                let e = cx.catch_exception(t)?;
                assert_eq!(cx.to_rust_string(e)?, "TypeError: bad-this", "{name}");
            }
            let methods = stubs.methods;
            let m_append = cx.get(methods, "append")?;
            let m_delete = cx.get(methods, "delete")?;
            let m_get = cx.get(methods, "get")?;
            let m_has = cx.get(methods, "has")?;
            let m_set = cx.get(methods, "set")?;
            let m_for_each = cx.get(methods, "forEach")?;

            // Non-constructor, exact name and length.
            for (m, name, len) in [
                (m_append, "append", 2.0),
                (m_delete, "delete", 1.0),
                (m_get, "get", 1.0),
                (m_has, "has", 1.0),
                (m_set, "set", 2.0),
                (m_for_each, "forEach", 1.0),
            ] {
                assert!(!cx.is_constructor(m), "{name} must not be a constructor");
                let obj = m.as_object().expect("fn obj");
                let got_name = cx.get(obj, "name")?;
                assert_eq!(cx.to_rust_string(got_name)?, name);
                assert_eq!(cx.get(obj, "length")?.as_number(), Some(len));
            }

            let abc = [S("a"), S("1"), S("b"), S("2"), S("c"), S("3")];
            let twice = [
                S("a"),
                S("1"),
                S("b"),
                S("2"),
                S("a"),
                S("3"),
                S("a"),
                S("4"),
            ];
            let odd = [S("a"), S("1"), N(5.0), S("2"), S("b"), S("3")];

            // ---- set: fast path (empty, insert, overwrite, multi-value delete, 64/65, >128) ----
            let set_rows: Vec<(&[El], El, El, &str, &str)> = vec![
                (&[], S("a"), S("1"), "undefined", "[a | 1]"),
                (&[], S("X-Id"), S(" \tv w\r\n"), "undefined", "[x-id | v w]"),
                (&abc, S("a"), S("9"), "undefined", "[a | 9 | b | 2 | c | 3]"),
                (&abc, S("B"), S(""), "undefined", "[a | 1 | b |  | c | 3]"),
                (
                    &abc,
                    S("c"),
                    S("\u{e9}"),
                    "undefined",
                    "[a | 1 | b | 2 | c | \u{e9}]",
                ),
                // Multi-value set overwrites first pair in place and removes extra duplicates.
                (&twice, S("A"), S("9"), "undefined", "[a | 9 | b | 2]"),
                (
                    &twice,
                    S("b"),
                    S("9"),
                    "undefined",
                    "[a | 1 | b | 9 | a | 3 | a | 4]",
                ),
                // 64-char stack buffer and 65-char heap fallback.
                (
                    &[],
                    S(NAME_64),
                    S("1"),
                    "undefined",
                    "[aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaz | 1]",
                ),
                (
                    &[],
                    S(NAME_65),
                    S("1"),
                    "undefined",
                    "[aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaz | 1]",
                ),
                // Invalid/wide/non-string/missing args delegate to slowSet with exact argc and no mutation.
                (
                    &abc,
                    S("a b"),
                    S("9"),
                    "slow:set:2",
                    "[a | 1 | b | 2 | c | 3]",
                ),
                (&abc, S(""), S("9"), "slow:set:2", "[a | 1 | b | 2 | c | 3]"),
                (
                    &abc,
                    S("a\u{100}"),
                    S("9"),
                    "slow:set:2",
                    "[a | 1 | b | 2 | c | 3]",
                ),
                (
                    &abc,
                    S("a"),
                    S("x\ny"),
                    "slow:set:2",
                    "[a | 1 | b | 2 | c | 3]",
                ),
                (
                    &abc,
                    S("a"),
                    S("x\0"),
                    "slow:set:2",
                    "[a | 1 | b | 2 | c | 3]",
                ),
                (
                    &abc,
                    S("a"),
                    S("\u{100}"),
                    "slow:set:2",
                    "[a | 1 | b | 2 | c | 3]",
                ),
                (
                    &abc,
                    S("a b"),
                    S("\u{100}"),
                    "slow:set:2",
                    "[a | 1 | b | 2 | c | 3]",
                ),
                (
                    &abc,
                    N(1.0),
                    S("9"),
                    "slow:set:2",
                    "[a | 1 | b | 2 | c | 3]",
                ),
                (&abc, S("a"), Undef, "slow:set:2", "[a | 1 | b | 2 | c | 3]"),
                (
                    &odd,
                    S("a"),
                    S("9"),
                    "slow:set:2",
                    "[a | 1 | 5 | 2 | b | 3]",
                ),
            ];
            for (i, (list, name, val, want_r, want_list)) in set_rows.into_iter().enumerate() {
                let a = array_of(cx, list)?;
                let s = make_state(cx, a, 0)?;
                let n = local_of(cx, name)?;
                let v = local_of(cx, val)?;
                let r = stubs.call(cx, m_set, s, &[n, v])?;
                assert_eq!(cx.to_rust_string(r)?, want_r, "set row {i}");
                let out = cx.get_index(s, 0)?.as_array().expect("list");
                assert_eq!(elements(cx, out)?, want_list, "set list row {i}");
            }
            // Exact argc forwarding: 0 and 1 arg.
            let a0 = array_of(cx, &abc)?;
            let s0 = make_state(cx, a0, 0)?;
            let r0 = stubs.call(cx, m_set, s0, &[])?;
            assert_eq!(cx.to_rust_string(r0)?, "slow:set:0");
            let k_a = local_of(cx, S("a"))?;
            let r1 = stubs.call(cx, m_set, s0, &[k_a])?;
            assert_eq!(cx.to_rust_string(r1)?, "slow:set:1");

            // Large lists (>128 pairs: 130 pairs) stay on the fast path.
            let big = array_of(cx, &long(130))?;
            let s_big = make_state(cx, big, 0)?;
            let kz = local_of(cx, S("Z"))?;
            let v9 = local_of(cx, S("9"))?;
            assert!(stubs.call(cx, m_set, s_big, &[kz, v9])?.is_undefined());
            assert_eq!(ends(&elements(cx, big)?), "[a | 1 .. z | 9] 260");
            let big_got = stubs.call(cx, m_get, s_big, &[kz])?;
            assert_eq!(cx.to_rust_string(big_got)?, "9");
            assert_eq!(stubs.call(cx, m_has, s_big, &[kz])?.as_bool(), Some(true));
            assert!(stubs.call(cx, m_delete, s_big, &[kz])?.is_undefined());
            assert_eq!(stubs.call(cx, m_has, s_big, &[kz])?.as_bool(), Some(false));
            // A delete makes a new list; the old one is as it was.
            let less = cx.get_index(s_big, 0)?.as_array().expect("list");
            assert_eq!(cx.array_length(less), Some(258));
            assert_eq!(cx.array_length(big), Some(260));

            // ---- get, has, delete, append ----
            let names = [
                S("x"),
                S("1"),
                S(&LOWER_65[1..]),
                S("2"),
                S(LOWER_65),
                S("3"),
            ];
            let a_names = array_of(cx, &names)?;
            let s_names = make_state(cx, a_names, 0)?;
            let n64 = local_of(cx, S(NAME_64))?;
            let n65 = local_of(cx, S(NAME_65))?;
            let r64 = stubs.call(cx, m_get, s_names, &[n64])?;
            assert_eq!(cx.to_rust_string(r64)?, "2");
            let r65 = stubs.call(cx, m_get, s_names, &[n65])?;
            assert_eq!(cx.to_rust_string(r65)?, "3");
            assert_eq!(
                stubs.call(cx, m_has, s_names, &[n64])?.as_bool(),
                Some(true)
            );
            assert_eq!(
                stubs.call(cx, m_has, s_names, &[n65])?.as_bool(),
                Some(true)
            );

            // Duplicate key: get delegates to slowGet, has returns true directly, delete removes all.
            let a_dup = array_of(cx, &twice)?;
            let s_dup = make_state(cx, a_dup, 0)?;
            let k_up = local_of(cx, S("A"))?;
            let r_dup = stubs.call(cx, m_get, s_dup, &[k_up])?;
            assert_eq!(cx.to_rust_string(r_dup)?, "slow:get:1");
            assert_eq!(stubs.call(cx, m_has, s_dup, &[k_up])?.as_bool(), Some(true));
            assert!(stubs.call(cx, m_delete, s_dup, &[k_up])?.is_undefined());
            let dup_list = cx.get_index(s_dup, 0)?.as_array().expect("list");
            assert_eq!(elements(cx, dup_list)?, "[b | 2]");

            // Absent delete preserves sorted cache AND does not detach a shared list.
            let shared_orig = array_of(cx, &abc)?;
            let s_shared = make_state(cx, shared_orig, 1)?;
            let k_miss = local_of(cx, S("X-Missing"))?;
            assert!(
                stubs
                    .call(cx, m_delete, s_shared, &[k_miss])?
                    .is_undefined()
            );
            assert!(cx.get_index(s_shared, 0)?.is_same_bits(&shared_orig));
            let sorted_marker = cx.get_index(s_shared, 1)?;
            assert_eq!(cx.to_rust_string(sorted_marker)?, "cached");
            assert_eq!(cx.get_index(s_shared, 2)?.as_number(), Some(1.0));

            // Mutating a shared list detaches, updates flags, clears sorted, leaves orig intact.
            let k_b = local_of(cx, S("B"))?;
            let v_empty = local_of(cx, S("  "))?;
            assert!(
                stubs
                    .call(cx, m_set, s_shared, &[k_b, v_empty])?
                    .is_undefined()
            );
            let detached = cx.get_index(s_shared, 0)?.as_array().expect("detached");
            assert!(!detached.is_same_bits(&shared_orig));
            // FLAG_SHARED cleared, FLAG_HAS_EMPTY set (= 2), generation counter bumped (>= 4).
            let got_flags = cx.get_index(s_shared, 2)?.as_number().expect("flags") as u32;
            assert_eq!(got_flags & 3, 2);
            assert!(got_flags >= 4);
            assert!(cx.get_index(s_shared, 1)?.is_null());
            assert_eq!(elements(cx, shared_orig)?, "[a | 1 | b | 2 | c | 3]");
            assert_eq!(elements(cx, detached)?, "[a | 1 | b |  | c | 3]");

            // append fast path on a shared list detaches and appends normalized pair.
            let orig2 = array_of(cx, &[S("set-cookie"), S("a=1")])?;
            let s_app = make_state(cx, orig2, 1)?;
            let k_sc = local_of(cx, S("Set-Cookie"))?;
            let v_sc = local_of(cx, S(" b=2 "))?;
            assert!(
                stubs
                    .call(cx, m_append, s_app, &[k_sc, v_sc])?
                    .is_undefined()
            );
            let app_list = cx.get_index(s_app, 0)?.as_array().expect("list");
            assert!(!app_list.is_same_bits(&orig2));
            assert_eq!(elements(cx, orig2)?, "[set-cookie | a=1]");
            assert_eq!(
                elements(cx, app_list)?,
                "[set-cookie | a=1 | set-cookie | b=2]"
            );

            // n.copyList copies <= 64 and > 64 elements cleanly (35 pairs = 70 elements).
            let cp = cx.new_builtin_closure(host_copy_list, "copyList", 1, Local::undefined());
            let big2 = array_of(cx, &long(35))?;
            let big2_cp = cx
                .call(cp, Local::undefined(), &[big2.into()])?
                .as_array()
                .expect("copy");
            assert!(!big2_cp.is_same_bits(&big2));
            assert_eq!(elements(cx, big2_cp)?, elements(cx, big2)?);
            Ok(())
        })?;

        // Invalid inputs to copyList and headersMethods throw cleanly (separate cx per throw).
        let err = with_cx_of(gc_stress, |cx| {
            let cp = cx.new_builtin_closure(host_copy_list, "copyList", 1, Local::undefined());
            cx.call(cp, Local::undefined(), &[Local::number(1.0)])
                .map(|_| ())
        });
        assert!(err.is_err());
        let err = with_cx_of(gc_stress, |cx| {
            let cp = cx.new_builtin_closure(host_copy_list, "copyList", 1, Local::undefined());
            let odd_len = array_of(cx, &[S("a")])?;
            cx.call(cp, Local::undefined(), &[odd_len.into()])
                .map(|_| ())
        });
        assert!(err.is_err());
        let err = with_cx_of(gc_stress, |cx| {
            let factory = cx.new_builtin_closure(
                host_headers_methods,
                "headersMethods",
                1,
                Local::undefined(),
            );
            cx.call(factory, Local::undefined(), &[Local::number(1.0)])
                .map(|_| ())
        });
        assert!(err.is_err());
        let err = with_cx_of(gc_stress, |cx| {
            let factory = cx.new_builtin_closure(
                host_headers_methods,
                "headersMethods",
                1,
                Local::undefined(),
            );
            let bad_env = array_of(cx, &[N(1.0)])?;
            cx.call(factory, Local::undefined(), &[bad_env.into()])
                .map(|_| ())
        });
        assert!(err.is_err());
        Ok(())
    });
}

/// Runs the eval code `code` on a runtime of a thread with a large stack (with `gc_stress`,
/// the heap of `ep9rt --gc-stress`) under the watchdog; the output and the exit status.
fn run(code: &str, gc_stress: bool) -> (String, u8) {
    run_with(code, u32::from(gc_stress), true)
}

/// [`run`], with a collection before each `gc_stress`-th allocation (0: none), and the fast paths of
/// the engine (`Cx::set_human_fast_paths`) on or off.
fn run_with(code: &str, gc_stress: u32, fast: bool) -> (String, u8) {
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
    if gc_stress > 0 {
        opts.heap.gc_stress = gc_stress;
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
            let set = |rt: &mut Runtime, on: bool| {
                let set = rt.isolate().with_cx(|cx| {
                    cx.set_human_fast_paths(on);
                    Ok(())
                });
                assert!(set.is_ok());
            };
            set(&mut rt, fast);
            let status = rt.run_main();
            set(&mut rt, true);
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

/// Each way of `new Response` and `new Headers` in Rust (`class.rs`), and each way out of them to the
/// steps of the lib, gives what the steps alone give (the fast paths off): the same results, and the
/// same reads of the user's getters in the same order.
#[test]
fn the_ways_of_the_constructors_give_what_the_steps_give() {
    let (code, want) = (
        include_str!("testdata/ways.js"),
        include_str!("testdata/ways.txt"),
    );
    for (gc_stress, fast) in [(0, true), (0, false), (29, true)] {
        let (out, status) = run_with(code, gc_stress, fast);
        // The last line is of index setters on Array.prototype: some steps run them (node's too).
        let lines = want.lines().count() - usize::from(!fast);
        for (i, (got, want)) in out.lines().zip(want.lines()).take(lines).enumerate() {
            assert_eq!(
                got,
                want,
                "line {}, gc_stress {gc_stress}, fast {fast}",
                i + 1
            );
        }
        assert_eq!((out.lines().count(), status), (want.lines().count(), 0));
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
/// setter at `Array.prototype[0]`, only a set on an empty Headers is run: the stores of the JS
/// steps (convertRecord) call such a setter.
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
Object.defineProperty(Array.prototype, 0, { get: patched, set: patched, configurable: true });
h.set('X-A', ' 1 ');
delete Array.prototype[0];
print(calls, JSON.stringify([...h]));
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
            "0 true\n[{lists},\"{wide}\",\"{name}\",\"{wide}\",\"{symbol}\"]\n0 [[\"x-a\",\"1\"]]\n"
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

/// CoW isolation across Headers, Response, Request, clones, auto content-type, re-entrant getters,
/// empty-value flags, multi-value set, and argument-count vs explicit `undefined` checks.
const COW_AND_ARGS: &str = r#"const show = (v) => JSON.stringify(v);
const { takeResponse } = (Response, globalThis[Symbol.for('ep9.rt')].mods['ep9:fetch']);
const t = (f) => { try { return f(); } catch (e) { return `${e.name}: ${e.message}`; } };

// 1. new Response(body, res): mutating original OR copy isolates both Headers and takeResponse.hlist.
{
  const r1 = new Response('hi', { headers: { a: '1', b: '2' } });
  const r2 = new Response(r1.body, r1);
  r2.headers.set('a', '2');
  r2.headers.append('c', '3');
  r1.headers.delete('b');
  print('res-copy', show([...r1.headers]), show([...r2.headers]));
  const r3 = new Response(null, { headers: { x: '1', y: '2' } });
  const r4 = new Response(null, r3);
  r4.headers.set('z', '3');
  print('res-hlist', show(takeResponse(r3).hlist), show(takeResponse(r4).hlist));
}

// 2. Response.clone() isolation before AND after .headers access.
{
  const a = new Response('x', { headers: { k: '1' } });
  const b = a.clone();
  b.headers.set('k', '2');
  a.headers.append('m', '3');
  print('clone-before', show(takeResponse(a).hlist), show(takeResponse(b).hlist));

  const c = new Response('y', { headers: { k: '1' } });
  void c.headers;
  const d = c.clone();
  c.headers.set('k', '9');
  print('clone-after', show(takeResponse(c).hlist), show(takeResponse(d).hlist));
}

// 3. Request.clone() and new Request(req) isolation + auto content-type detach.
{
  const h = new Headers({ a: '1' });
  const r = new Response('txt', { headers: h });
  const q = new Request('http://a/', { method: 'POST', body: 'txt', headers: h });
  const j = Response.json({ ok: 1 }, { headers: h });
  print('auto-ct', h.has('content-type'), r.headers.get('content-type'), q.headers.get('content-type'), j.headers.get('content-type'));

  const q1 = new Request('http://a/', { headers: { a: '1', b: '2' } });
  const q2 = q1.clone();
  const q3 = new Request(q1);
  q2.headers.delete('a');
  q3.headers.set('b', '9');
  q1.headers.append('c', '3');
  print('req-cow', show([...q1.headers]), show([...q2.headers]), show([...q3.headers]));
}

// 4. 3-way Headers chain + re-entrant getters + toString sharing during slowSet.
{
  const a = new Headers({ k: '1' });
  const b = new Headers(a);
  const c = new Headers(b);
  b.set('k', '2');
  c.append('k', '3');
  print('chain3', a.get('k'), b.get('k'), c.get('k'));

  const src = new Headers({ a: '1' });
  const other = new Headers({ o: '9' });
  const res = new Response('body', {
    headers: src,
    get status() {
      src.set('a', 'mut');
      new Headers(other);
      return 200;
    },
  });
  res.headers.set('b', '2');
  print('getter-reent', src.get('a'), src.has('b'), res.headers.get('a'), res.headers.get('b'));

  print('record-reent', t(() => new Headers({
    get a() { new Headers(other); return '1'; },
    'bad name': '2',
  })));

  const h = new Headers({ a: '1' });
  let snap;
  h.set('a', { toString() { snap = new Headers(h); return '2'; } });
  print('tostring-share', snap.get('a'), h.get('a'));
}

// 5. Empty-value flag propagation across clone() and clearing after delete.
{
  const r1 = new Response('x');
  r1.headers.append('x', 'a');
  r1.headers.append('x', '');
  const r2 = r1.clone();
  const fromClone = new Headers(r2.headers);
  print('empty-clone', show([r1.headers.get('x'), r2.headers.get('x'), fromClone.get('x')]));
  r2.headers.delete('x');
  const afterDel = new Headers(r2.headers);
  afterDel.set('y', '1');
  print('empty-cleared', r2.headers.has('y'), afterDel.get('y'));
}

// 6. Argument-count vs explicit `undefined` + non-constructor checks.
{
  const h = new Headers();
  print('set-1arg', t(() => h.set('x')));
  h.set('x', undefined);
  print('set-undef', show(h.get('x')));
  print('append-1arg', t(() => h.append('x')));
  h.append('x', undefined);
  print('append-undef', show(h.get('x')));
  print('get-0', t(() => h.get()));
  print('has-0', t(() => h.has()));
  print('del-0', t(() => h.delete()));
  h.set(undefined, 'u');
  print('undef-key', h.has(undefined), show(h.get(undefined)));
  h.delete(undefined);
  print('undef-del', h.has(undefined));
  print('forEach-0', t(() => h.forEach()));
  print('forEach-undef', t(() => h.forEach(undefined)));
  print('non-ctor', ['append', 'delete', 'get', 'has', 'set', 'forEach'].map((k) => {
    const hasProto = 'prototype' in Headers.prototype[k];
    const threw = t(() => new Headers.prototype[k]()).startsWith('TypeError:');
    return `${k}:${hasProto}:${threw}`;
  }).join(','));
}

// 7. Multi-value set removing duplicates + set-cookie + large header counts (130 pairs).
{
  const h = new Headers([['a', '1'], ['b', '2'], ['a', '3'], ['c', '4'], ['a', '5'], ['set-cookie', 'c1'], ['set-cookie', 'c2']]);
  h.set('A', '9');
  h.set('Set-Cookie', 'only');
  print('multi-set', show([...h]), show(h.getSetCookie()));

  const big = new Headers();
  for (let i = 0; i < 130; i++) big.append(`H-${i}`, `v${i}`);
  big.set('h-0', 'zero');
  big.set('H-129', 'last');
  big.delete('H-75');
  const bigCopy = new Headers(big);
  bigCopy.set('h-0', 'copy-zero');
  print('big', big.get('h-0'), bigCopy.get('h-0'), big.get('h-129'), big.has('h-75'), [...big].length);
}

// 8. Request.headers accessed before clone() / new Request(req) preserves headers and isolation.
{
  const q1 = new Request('http://a/', { headers: { a: '1' } });
  q1.headers.set('b', '2');
  const q2 = q1.clone();
  const q3 = new Request(q1);
  q2.headers.set('b', 'clone');
  q3.headers.set('b', 'copy');
  print('req-after-headers', q1.headers.get('b'), q2.headers.get('b'), q3.headers.get('b'));
}
"#;

const COW_AND_ARGS_OUT: &str = r#"res-copy [["a","1"],["content-type","text/plain;charset=UTF-8"]] [["a","2"],["b","2"],["c","3"],["content-type","text/plain;charset=UTF-8"]]
res-hlist ["x","1","y","2"] ["x","1","y","2","z","3"]
clone-before ["k","1","content-type","text/plain;charset=UTF-8","m","3"] ["k","2","content-type","text/plain;charset=UTF-8"]
clone-after ["k","9","content-type","text/plain;charset=UTF-8"] ["k","1","content-type","text/plain;charset=UTF-8"]
auto-ct false text/plain;charset=UTF-8 text/plain;charset=UTF-8 application/json
req-cow [["a","1"],["b","2"],["c","3"]] [["b","2"]] [["a","1"],["b","9"]]
chain3 1 2 1, 3
getter-reent mut false 1 2
record-reent TypeError: Headers.append: "bad name" is an invalid header name.
tostring-share 1 2
empty-clone ["a, ","a, ","a,"]
empty-cleared false 1
set-1arg TypeError: Headers.set: 2 arguments required, but only 1 found.
set-undef "undefined"
append-1arg TypeError: Headers.append: 2 arguments required, but only 1 found.
append-undef "undefined, undefined"
get-0 TypeError: Headers.get: 1 argument required, but 0 found.
has-0 TypeError: Headers.has: 1 argument required, but 0 found.
del-0 TypeError: Headers.delete: 1 argument required, but 0 found.
undef-key true "u"
undef-del false
forEach-0 TypeError: Headers.forEach: 1 argument required, but 0 found.
forEach-undef TypeError: Failed to execute 'forEach' on 'Headers': parameter 1 is not of type 'Function'.
non-ctor append:false:true,delete:false:true,get:false:true,has:false:true,set:false:true,forEach:false:true
multi-set [["a","9"],["b","2"],["c","4"],["set-cookie","only"]] ["only"]
big zero copy-zero last false 129
req-after-headers 2 clone copy
"#;

#[test]
fn cow_isolation_and_argument_checks() {
    check(COW_AND_ARGS, COW_AND_ARGS_OUT);
}

/// Holding `res.headers` or `req.headers` must not retain the `Response`/`Request` or its body.
/// 1 of 10 may stay under conservative stack scanning; retaining them keeps all 10.
const NO_RETENTION: &str = r#"(async () => {
  const make = (n) => {
    const hs = [];
    const refs = [];
    for (let i = 0; i < n; i++) {
      const r = new Response('body-' + i, { headers: { a: String(i) } });
      hs[hs.length] = r.headers;
      refs[refs.length] = new WeakRef(r);
    }
    return [hs, refs];
  };
  const [hs, refs] = make(10);
  let left = 10;
  for (let i = 0; i < 40 && left > 1; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
    gc();
    left = refs.filter((r) => r.deref() !== undefined).length;
  }
  print(left <= 1 || left, hs.length, hs[0].get('a'), hs[9].get('a'));
})();
"#;

#[test]
fn headers_do_not_retain_response_or_request() {
    let (out, status) = run(NO_RETENTION, false);
    assert_eq!(out, "true 10 0 9\n");
    assert_eq!(status, 0);
}

/// Re-entrancy via `Array.prototype[k]` hole getters during scan, CoW detach, compaction, and
/// empty-value scan must preserve CoW isolation, `sorted` coherence, and `kFlagHasEmpty`. The host
/// functions stop at a hole before they change a thing, so each getter runs in the steps of the lib.
const HOLE_REENTRANCY: &str = r#"const show = (v) => JSON.stringify(v);

// 1. Scan hole getter mutates & detaches shared list before delete / set (At, Absent).
for (const op of ['delete', 'set-at', 'set-absent']) {
  let mode = 'init', h, h2;
  Object.defineProperty(Array.prototype, 0, {
    set() {},
    get() {
      if (mode === 'attack') { mode = 'done'; h.append('c', '3'); }
      return 'a';
    },
    configurable: true,
  });
  h = new Headers([['a', '1'], ['b', '2']]);
  h2 = new Headers(h);
  mode = 'attack';
  if (op === 'delete') h.delete('b');
  else if (op === 'set-at') h.set('b', 'MUTATED');
  else h.set('d', '4');
  delete Array.prototype[0];
  print(op, h.has('b'), h.get('b'), h.get('c'), h.get('d'), h2.has('b'), h2.get('b'), h2.has('c'), h2.has('d'));
}

// 2. Hole getter shares list mid-compaction during multi-value set (both non-empty and empty).
for (const [label, val] of [['mid-compact-shared', 'Z'], ['mid-compact-empty', '']]) {
  let reads = 0, h, h2;
  Object.defineProperty(Array.prototype, 4, {
    set() { if (this.length < 5) this.length = 5; },
    get() {
      reads++;
      if (reads === 1) h2 = new Headers(h);
      return 'a';
    },
    configurable: true,
  });
  h = new Headers([['a', '1'], ['b', '2'], ['a', '3']]);
  reads = 0;
  h.set('a', val);
  delete Array.prototype[4];
  h.set('b', 'AFTER');
  print(label, h.get('b'), h2.get('b'), show(h.get('a')));
}

// 3. Throwing hole getter during multi-value compaction leaves list & sorted completely untouched.
{
  let armed = false;
  Object.defineProperty(Array.prototype, 2, {
    set() {},
    get() {
      if (armed) throw new Error('boom');
      return 'b';
    },
    configurable: true,
  });
  const h = new Headers([['a', '1'], ['b', '2'], ['a', '3']]);
  [...h];
  armed = true;
  try { h.set('a', ''); } catch {}
  delete Array.prototype[2];
  const entries = [...h];
  const aEntry = entries.find(([k]) => k === 'a')[1];
  print('throw-compact', h.get('a') === aEntry, show(h.get('a')));
}

// 4. Hole getter mutates h during detach copy_array (must not drop inner append).
{
  let mode = 'init', hh, hh2;
  Object.defineProperty(Array.prototype, 0, {
    set() {},
    get() {
      if (mode === 'attack') { mode = 'done'; hh.append('inner', '999'); }
      return 'a';
    },
    configurable: true,
  });
  hh = new Headers([['a', '1']]);
  hh2 = new Headers(hh);
  mode = 'attack';
  hh.append('outer', '888');
  delete Array.prototype[0];
  print('detach-reent', hh.get('inner'), hh.get('outer'), hh2.has('inner'), hh2.has('outer'));
}

// 5. Hole getter detaches h during convertHeadersInit empty-value scan (must keep kFlagHasEmpty).
{
  let mode = 'init', h;
  Object.defineProperty(Array.prototype, 1, {
    set() { if (this.length < 2) this.length = 2; },
    get() {
      if (mode === 'init') return '';
      if (mode === 'attack') {
        mode = 'done';
        h.append('x', 'a');
        h.append('x', '');
      }
      return 'not-empty';
    },
    configurable: true,
  });
  const r = new Response(null, { headers: [['a', ''], ['b', '2']] });
  const rClone = r.clone();
  h = r.headers;
  mode = 'attack';
  const c1 = new Headers(h);
  delete Array.prototype[1];
  const c2 = new Headers(h);
  print('empty-scan-reent', show(c2.get('x')), rClone.headers.has('x'), c1.has('b'));
}

// 6. Unshared hole getter shrinks/grows list during delete compaction (no undefined corruption or truncation).
{
  let mode = 'init', h;
  Object.defineProperty(Array.prototype, 2, {
    set() {},
    get() {
      if (mode === 'shrink') { mode = 'done'; h.delete('c'); }
      else if (mode === 'grow') { mode = 'done'; h.append('new', '999'); }
      return 'b';
    },
    configurable: true,
  });
  h = new Headers([['a', '1'], ['b', '2'], ['c', '3']]);
  mode = 'shrink';
  h.delete('a');
  delete Array.prototype[2];
  print('compact-shrink', show([...h]));

  Object.defineProperty(Array.prototype, 2, {
    set(v) {
      if (mode !== 'init') Object.defineProperty(this, 2, { value: v, writable: true, enumerable: true, configurable: true });
    },
    get() {
      if (mode === 'grow') { mode = 'done'; h.append('new', '999'); }
      return 'b';
    },
    configurable: true,
  });
  mode = 'init';
  h = new Headers([['a', '1'], ['b', '2'], ['c', '3']]);
  mode = 'grow';
  h.delete('a');
  delete Array.prototype[2];
  print('compact-grow', show([...h]));
}

// 7. Hole getter shares+detaches during delete/multi-set compaction (must still finish op).
{
  let mode = 'init', h, h2;
  Object.defineProperty(Array.prototype, 2, {
    set() {},
    get() {
      if (mode === 'attack') { mode = 'done'; h2 = new Headers(h); h.append('x', '9'); }
      return 'b';
    },
    configurable: true,
  });
  h = new Headers([['a', '1'], ['b', '2'], ['c', '3']]);
  mode = 'attack';
  h.delete('a');
  delete Array.prototype[2];
  print('compact-detach-del', h.has('a'), h.get('x'), h2.get('a'));
}

// 8. Hole getter reads [...h] during delete compaction (must not leave stale sorted cache).
{
  let mode = 'init', h;
  Object.defineProperty(Array.prototype, 2, {
    set() {},
    get() {
      if (mode === 'attack') { mode = 'done'; [...h]; }
      return 'b';
    },
    configurable: true,
  });
  h = new Headers([['a', '1'], ['b', '2']]);
  mode = 'attack';
  h.delete('a');
  delete Array.prototype[2];
  print('compact-read-sorted', h.has('a'), show([...h]));
}

// 9. Net-zero length mutation during scan (delete + append keeps same list & len) caught by generation counter.
{
  let mode = 'init', h;
  Object.defineProperty(Array.prototype, 2, {
    set() {},
    get() {
      if (mode === 'attack') { mode = 'done'; h.delete('b'); h.append('x', '9'); }
      return 'c';
    },
    configurable: true,
  });
  h = new Headers([['b', '1'], ['c', '2']]);
  mode = 'attack';
  h.set('b', 'NEW');
  delete Array.prototype[2];
  print('net-zero-set', h.get('b'), h.get('c'), h.get('x'));
}

// 10. Unshared hole getter appends "" at <= i during convertHeadersInit scan.
{
  let mode = 'init', h;
  Object.defineProperty(Array.prototype, 5, {
    set() { if (this.length < 6) this.length = 6; },
    get() {
      if (mode === 'init') return '';
      if (mode === 'attack') { mode = 'done'; h.delete('b'); h.append('x', ''); }
      return 'not-empty';
    },
    configurable: true,
  });
  h = new Headers([['x', '1'], ['x', '2'], ['b', '']]);
  mode = 'attack';
  const copy = new Headers(h);
  delete Array.prototype[5];
  print('empty-scan-inplace', show(copy.get('x')));
}

// 11. JS slowAppend detach(s) re-entrancy via hole getter (must not drop inner append).
{
  let mode = 'init', h, h2;
  Object.defineProperty(Array.prototype, 0, {
    set() {},
    get() {
      if (mode === 'attack') { mode = 'done'; h.append('inner', '999'); }
      return 'a';
    },
    configurable: true,
  });
  h = new Headers([['a', '1']]);
  h2 = new Headers(h);
  mode = 'attack';
  h.append('outer', 888);
  delete Array.prototype[0];
  print('slow-detach-reent', h.get('inner'), h.get('outer'), h2.has('inner'), h2.has('outer'));
}

// 12. JS slowSet mid-loop CoW isolation when a hole getter shares h via new Headers(h).
{
  let reads = 0, h, h2;
  Object.defineProperty(Array.prototype, 4, {
    set() { if (this.length < 5) this.length = 5; },
    get() {
      reads++;
      if (reads === 1) h2 = new Headers(h);
      return 'a';
    },
    configurable: true,
  });
  h = new Headers([['a', '1'], ['b', '2'], ['a', '3']]);
  reads = 0;
  h.set('a', 0);
  h.set('b', 'AFTER');
  const h2a = h2.get('a');
  const h2b = h2.get('b');
  delete Array.prototype[4];
  print('slow-set-cow', h.get('a'), h.get('b'), h2a, h2b);
}

// 13. Object.prototype.get/set pollution does not break defineEl in slow paths or large compaction.
{
  const h = new Headers();
  for (let i = 0; i < 40; i++) h.append('k' + i, 'v' + i);
  h.append('k0', 'dup');
  Object.prototype.get = undefined;
  Object.prototype.set = undefined;
  try {
    h.append('extra', 1);
    h.set('k0', 'replaced');
    h.delete('k1');
    print('obj-proto-pollute', h.get('extra'), h.get('k0'), h.has('k1'), h.get('k39'));
  } finally {
    delete Object.prototype.get;
    delete Object.prototype.set;
  }
}

// 14. JS slowDelete/slowSet read list[r] only once (stateful hole getter cannot sneak target key through).
{
  let count = 0;
  Object.defineProperty(Array.prototype, 2, {
    set() { if (this.length < 3) this.length = 3; },
    get() {
      count++;
      return count % 2 === 1 ? 'b' : 'a';
    },
    configurable: true,
  });
  const h = new Headers([['a', '1'], ['b', '2'], ['c', '3']]);
  count = 0;
  h.delete({ toString() { return 'a'; } });
  const h2 = new Headers([['a', '1'], ['b', '2'], ['c', '3']]);
  count = 0;
  h2.set('a', 0);
  delete Array.prototype[2];
  const afterDel = [...h];
  const afterSet = [...h2];
  print('single-read', JSON.stringify(afterDel), JSON.stringify(afterSet));
}
"#;

const HOLE_REENTRANCY_OUT: &str = r#"delete false null 3 null true 2 false false
set-at true MUTATED 3 null true 2 false false
set-absent true 2 3 4 true 2 false false
mid-compact-shared AFTER 2 "Z"
mid-compact-empty AFTER 2 ""
throw-compact true "1, 3"
detach-reent 999 888 false false
empty-scan-reent "a," false true
compact-shrink [["b","2"]]
compact-grow [["b","2"],["c","3"],["new","999"]]
compact-detach-del false 9 1
compact-read-sorted false [["b","2"]]
net-zero-set NEW 2 9
empty-scan-inplace "1, 2,"
slow-detach-reent 999 888 false false
slow-set-cow 0 AFTER 1, 3 2
obj-proto-pollute 1 replaced false v39
single-read [["b","2"],["c","3"]] [["a","0"],["b","2"],["c","3"]]
"#;

#[test]
fn hole_getter_reentrancy_preserves_invariants() {
    check(HOLE_REENTRANCY, HOLE_REENTRANCY_OUT);
}
