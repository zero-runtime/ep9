//! Unit tests of the fetch classes (R40 W2-1): the string steps of `headers.rs` and `request.rs` on a
//! runtime, and the classes through eval code, each JS case twice: plain and with the heap of
//! `ep9rt --gc-stress` (a collection before every allocation, the heap verifier after each).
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

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ep9_vm::{Args, Cx, HostFn, JsResult, JsString, Local, TerminateHandle};

use super::headers::{Normal, is_token, normal_name, normal_value, well_formed};
use super::request::{RequestHref, href_of};
use super::webidl::{ArgPlace, byte_string};
use super::{Take, lib, serve_request, take_response};
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// The time after which the watchdog stops a run.
const WATCHDOG: Duration = Duration::from_secs(300);

/// Runs `f` on the string `input` with a cx of a new runtime: `same` (it gave the input string itself), the
/// text that it gave, or the text of the uncaught throw.
fn with_string(
    input: &[u16],
    f: impl for<'s> FnOnce(&mut Cx<'s>, Local<'s, JsString>) -> JsResult<Given<'s>>,
) -> String {
    let opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    let r = rt.isolate().with_cx(|cx| {
        let s = cx.new_string_utf16(input)?;
        Ok(match f(cx, s)? {
            Given::Text(t) if t.is_same_bits(&s) => "same".to_string(),
            Given::Text(t) => format!("s:{}", cx.to_rust_string(t)?),
            Given::Other(text) => text,
        })
    });
    r.unwrap_or_else(|e| format!("throws {}", e.message))
}

enum Given<'s> {
    Text(Local<'s, JsString>),
    Other(String),
}

fn given(normal: Normal<'_>) -> Given<'_> {
    match normal {
        Normal::Text(s) => Given::Text(s),
        Normal::Bad => Given::Other("bad".to_string()),
        Normal::Wide(i) => Given::Other(format!("wide {i}")),
    }
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect::<Vec<u16>>()
}

#[test]
fn the_normal_form_of_a_name_and_of_a_value() {
    let name: [(&str, &str); 8] = [
        ("content-type", "same"),
        ("Content-Type", "s:content-type"),
        ("X-ID", "s:x-id"),
        ("a b", "bad"),
        ("", "bad"),
        ("\u{e9}", "bad"),
        ("a b\u{100}", "wide 3"),
        ("\u{ffff}", "wide 0"),
    ];
    for (input, want) in name {
        let got = with_string(&units(input), |cx, s| normal_name(cx, s).map(given));
        assert_eq!(got, want, "name {input:?}");
    }
    let value: [(&str, &str); 9] = [
        ("text/html", "same"),
        ("", "same"),
        (" x ", "s:x"),
        ("\t x \r\n", "s:x"),
        (" \t\r\n", "s:"),
        ("x\ny", "bad"),
        ("x\0y", "bad"),
        ("\u{e9} ", "s:\u{e9}"),
        ("x\u{100}", "wide 1"),
    ];
    for (input, want) in value {
        let got = with_string(&units(input), |cx, s| normal_value(cx, s).map(given));
        assert_eq!(got, want, "value {input:?}");
    }
    let token: [(&str, bool); 5] = [
        ("GET", true),
        ("patch", true),
        ("bad method", false),
        ("", false),
        ("G\u{100}", false),
    ];
    for (input, want) in token {
        let got = with_string(&units(input), |cx, s| {
            Ok(Given::Other(is_token(cx, s)?.to_string()))
        });
        assert_eq!(got, want.to_string(), "token {input:?}");
    }
}

/// The ByteString step gives the string itself, or the index and the value of the first unit above 0xFF.
#[test]
fn a_byte_string_has_no_wide_unit() {
    let wide: [(&str, Option<(usize, u32)>); 8] = [
        ("", None),
        ("text/html", None),
        ("\u{e9}\u{ff}", None),
        ("\u{100}ab", Some((0, 256))),
        ("ab\u{100}", Some((2, 256))),
        ("a\u{e9}\u{20ac}\u{100}", Some((2, 8364))),
        ("\u{1f600}", Some((0, 55357))),
        ("\u{ff}\u{ffff}", Some((1, 65535))),
    ];
    let step = |input: &[u16]| {
        with_string(input, |cx, s| {
            byte_string(cx, s.into(), ArgPlace::new("p", "a")).map(Given::Text)
        })
    };
    for (input, want) in wide {
        let want = want.map_or("same".to_string(), |(i, unit)| {
            format!(
                "throws TypeError: Cannot convert argument to a ByteString because the character \
                 at index {i} has a value of {unit} which is greater than 255."
            )
        });
        assert_eq!(step(&units(input)), want, "{input:?}");
    }
    // A slice of a wide string can be a 2-byte string with no wide unit left.
    let long = format!("\u{100}{}", "ab\u{e9}".repeat(20));
    let got = with_string(&units(&long), |cx, s| {
        let slice = cx.get_v(s, "slice")?;
        let part = cx.call(slice, s, &[Local::number(1.0)])?;
        let given = byte_string(cx, part, ArgPlace::new("p", "a"))?;
        Ok(Given::Other(given.is_same_bits(&part).to_string()))
    });
    assert_eq!(got, "true");
}

/// The URL step: the href (the string itself when equal), no parse, or credentials.
#[test]
fn the_url_of_a_request() {
    let step = |input: &[u16], any: bool| {
        with_string(input, move |cx, s| {
            Ok(match href_of(cx, s, any)? {
                RequestHref::Text(s) => Given::Text(s),
                RequestHref::Bad => Given::Other("bad".to_string()),
                RequestHref::Credentials => Given::Other("credentials".to_string()),
            })
        })
    };
    let url: [(&str, bool, &str); 8] = [
        ("http://a.example/x?y#z", false, "same"),
        ("HTTP://A.EXAMPLE:80/p/../q", false, "s:http://a.example/q"),
        ("http://a/\u{e9}", false, "s:http://a/%C3%A9"),
        ("/x", false, "bad"),
        ("", true, "bad"),
        ("http://u:p@a/", false, "credentials"),
        ("http://:p@a/", false, "credentials"),
        ("http://u:p@a/", true, "same"),
    ];
    for (input, any, want) in url {
        assert_eq!(step(&units(input), any), want, "{input:?} {any}");
    }
    // A lone surrogate is U+FFFD (as node's USVString step before the parse).
    let mut lone = units("http://a/");
    lone.push(0xd800);
    assert_eq!(step(&lone, false), "s:http://a/%EF%BF%BD");
}

/// The USVString step: the string itself, or U+FFFD for each lone surrogate.
#[test]
fn a_well_formed_string_stays() {
    let step = |input: &[u16]| with_string(input, |cx, s| well_formed(cx, s).map(Given::Text));
    for text in ["", "hi", "\u{e9}", "\u{20ac}", "\u{1f600}x"] {
        assert_eq!(step(&units(text)), "same", "{text:?}");
    }
    for (input, want) in [
        (&[0xd800][..], "s:\u{fffd}"),
        (&[0xdc00, 0xd83d, 0xde00], "s:\u{fffd}\u{1f600}"),
        (&[0x61, 0xd83d], "s:a\u{fffd}"),
        (&[0xd83d, 0xd83d, 0xde00], "s:\u{fffd}\u{1f600}"),
    ] {
        assert_eq!(step(input), want, "{input:x?}");
    }
}

/// The entries of the module for `Ep9.serve`, as the globals `serveRequest(method, url, body, rid)` and
/// `takeResponse(v)`: `{ status, src, hlist, textOnly }`, or null for a value that is no Response.
fn define_entries(cx: &mut Cx<'_>) -> JsResult<()> {
    fn serve<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let lib = lib(cx)?;
        serve_request(cx, lib, args.get(0), args.get(1), args.get(2), args.get(3))
    }
    fn take<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let lib = lib(cx)?;
        match take_response(cx, lib, args.get(0)) {
            Take::NoResponse => Ok(Local::null()),
            Take::Unusable => Err(cx.throw_type_error("unusable")),
            Take::Taken(taken) => {
                let o = cx.new_object();
                let list = taken.list.as_array().expect("a header list");
                let copy = super::list::copy(cx, list, &[])?;
                cx.create_data_property_or_throw(o, "status", taken.status)?;
                cx.create_data_property_or_throw(o, "src", taken.src)?;
                cx.create_data_property_or_throw(o, "hlist", copy)?;
                let text_only = Local::boolean(taken.text_only);
                cx.create_data_property_or_throw(o, "textOnly", text_only)?;
                Ok(o.into())
            }
        }
    }
    let g = cx.global();
    for (name, f) in [("serveRequest", serve as HostFn), ("takeResponse", take)] {
        let f = cx.new_builtin_closure(f, name, 1, Local::undefined());
        cx.create_data_property_or_throw(g, name, f)?;
    }
    Ok(())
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
            rt.isolate().with_cx(define_entries).ok()?;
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

/// Each short way of `new Response` and `new Headers` (the fields of an init at once, the list of another
/// object), and each way out of it, gives what the steps alone give (the fast paths off): the same
/// results, and the same reads of the user's getters in the same order.
#[test]
fn the_ways_of_the_constructors_give_what_the_steps_give() {
    let (code, want) = (
        include_str!("testdata/ways.js"),
        include_str!("testdata/ways.txt"),
    );
    for (gc_stress, fast) in [(0, true), (0, false), (29, true)] {
        let (out, status) = run_with(code, gc_stress, fast);
        for (i, (got, want)) in out.lines().zip(want.lines()).enumerate() {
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

/// Random calls on Headers and on copies of them against a model in JS (its texts are right in node
/// v24.22.1 too).
#[test]
fn headers_follow_a_model() {
    let model = include_str!("testdata/model.js");
    for (gc_stress, fast, sizes, rounds) in [
        (0, true, "0, 1, 4, 5, 32, 33, 129", 40),
        (0, false, "0, 4, 5, 33", 20),
        (97, true, "4, 5, 33", 10),
        (1, true, "3", 6),
    ] {
        let code = format!("const SIZES = [{sizes}], ROUNDS = {rounds};\n{model}");
        let (out, status) = run_with(&code, gc_stress, fast);
        let calls = rounds * sizes.split(',').count();
        assert_eq!((out, status), (format!("calls {calls}\n"), 0), "{sizes}");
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

/// RT-PRIMORDIALS: the classes are made at the first read of a fetch global, after user code; no step
/// calls these built-ins, so a patch of them changes nothing (node's output is that of the same code with
/// no patch).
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
/// copy: `go` gives the same texts before and after the patches, and no patch is called, also not a setter
/// at `Array.prototype[0]`.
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

/// A write before the first read: the global is the written value; no class is made.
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

/// The classes need no export: the brand check of a URLSearchParams is from the bootstrap, and a record
/// that is made again has the same classes.
const NO_EXPORTS: &str = r#"const K = globalThis[Symbol.for('ep9.rt')];
K.mods['ep9:url'] = { isURLSearchParams() { throw 1; } };
const Q = Request;
delete K.mods['ep9:url'];
delete K.mods['ep9:fetch'];
const r = new Q('http://a/', { method: 'POST', body: new URLSearchParams({ a: 'b' }), headers: new Headers({ c: 'd' }) });
print(K.mods['ep9:fetch'].Request === Q, new Q(r.clone()) instanceof Q, r.headers instanceof Headers);
r.text().then((text) => print(text, r.headers.get('c'), r.headers.get('content-type')));
K.mods['ep9:fetch'] = 5;
try { Response; } catch (e) { print(e.name, e.message); }
delete K.mods['ep9:fetch'];
print(Response === K.mods['ep9:fetch'].Response, K.mods['ep9:fetch'].Headers === Headers);
"#;

#[test]
fn the_classes_need_no_export() {
    check(
        NO_EXPORTS,
        "true true true\n\
         TypeError ep9_rt: an internal record is not an object\n\
         true true\n\
         a=b d application/x-www-form-urlencoded;charset=UTF-8\n",
    );
}

thread_local! {
    static STOP: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
}

/// `__stop()`: a termination that comes right behind a poll, so the next poll is a whole interrupt budget
/// away.
fn stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.poll_interrupt_now()?;
    STOP.with_borrow(|stop| stop.as_ref().expect("a handle").terminate());
    Ok(Local::undefined())
}

/// The output of `code`, which calls `__stop()`.
fn run_to_a_stop(code: &str) -> String {
    let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let opts = RuntimeOptions {
        entry: Entry::Eval {
            code: code.to_string(),
            kind: EntryKind::Auto,
        },
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        ..RuntimeOptions::default()
    };
    let ran = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut rt = Runtime::new(opts).expect("a runtime");
            STOP.set(Some(rt.isolate().terminate_handle()));
            rt.isolate().register_host_function("__stop", 0, stop);
            rt.run_main()
        })
        .expect("a thread")
        .join();
    assert!(ran.is_ok());
    let out = buf.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8_lossy(&out).into_owned()
}

/// A program can make a list with no limit: the work on it takes units of the interrupt budget, so a
/// termination ends it. In each case the loops over the pairs alone take less than one budget.
#[test]
fn a_termination_ends_the_work_on_a_list() {
    for (what, prepare, work) in [
        (
            "the comparisons of many names",
            "const h = new Headers(Array.from({ length: 2000 }, (_, i) => [`x-${(i * 37) % 2000}`, '1']));",
            "h.keys().next();",
        ),
        (
            "the comparisons of long names",
            "const n = 'n'.repeat(1 << 17);
             const h = new Headers(Array.from({ length: 64 }, (_, i) => [n + (i * 37) % 64, '1']));",
            "h.keys().next();",
        ),
        (
            "the comparisons of a few long names",
            "const n = 'n'.repeat(1 << 17);
             const h = new Headers(Array.from({ length: 32 }, (_, i) => [n + (31 - i), '1']));",
            "h.keys().next();",
        ),
        (
            "the search for a long name",
            "const n = 'n'.repeat(1 << 17);
             const h = new Headers(Array.from({ length: 90 }, (_, i) => [n + (i + 10), '1']));",
            "h.get(n + '05');",
        ),
        (
            "the names of a view with an empty value",
            "const h = new Headers(Array.from({ length: 2000 }, (_, i) => [`x-${(i * 37) % 2000}`, '']));",
            "new Headers(h);",
        ),
        (
            "the check of long names",
            "const n = 'n'.repeat(1 << 20); const h = new Headers();",
            "for (let i = 0; i < 8; i++) h.append(n, '1');",
        ),
        (
            "the check of long values",
            "const n = 'n'.repeat(1 << 20); const h = new Headers();",
            "for (let i = 0; i < 8; i++) h.append('a', n);",
        ),
        (
            "the values of one name",
            "const h = new Headers(Array.from({ length: 30_000 }, () => ['a', '1']));",
            "h.get('a');",
        ),
        (
            "the values of set-cookie",
            "const h = new Headers(Array.from({ length: 30_000 }, () => ['set-cookie', '1']));",
            "h.getSetCookie();",
        ),
    ] {
        let out = run_to_a_stop(&format!(
            "{prepare} print('before'); __stop(); {work} print('after');"
        ));
        assert!(
            out.starts_with("before\n") && !out.contains("after"),
            "{what}: {out}"
        );
    }
}

/// R40 W4-4: the 2 entries for `Ep9.serve` ([`define_entries`]). A Request of `serveRequest` is a full
/// Request (its header list comes from the server at the first read: `src/serve.rs`; here the
/// request is closed, so each place that reads it throws). `takeResponse` gives the record of a
/// Response once, and null for any other value, with no throw.
const SERVE_ENTRIES: &str = r#"const t = (f) => { try { print(f()); } catch (e) { print(e.name + ': ' + e.message); } };
const rid = 2 ** 26;
const q = serveRequest('POST', 'http://a.example/x', new Uint8Array([104, 105]), rid);
print(q instanceof Request, q.method, q.url, q.bodyUsed, q.mode, q.redirect, Object.keys(q).length);
t(() => q.headers);
t(() => q.clone());
t(() => new Request(q));
print(new Request(q, { headers: { a: 'b' } }).headers.get('a'), q.bodyUsed);
const r = new Response('body', { status: 201, headers: { 'X-A': 'b' } });
const s = takeResponse(r);
print(s.status, s.src, JSON.stringify(s.hlist), r.bodyUsed, s.textOnly, takeResponse(new Response('x')).textOnly);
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
t(() => takeResponse(new Proxy(new Response('x'), {})));
const locked = new Response('x');
locked.text();
t(() => takeResponse(locked));
"#;

#[test]
fn the_entries_for_the_server() {
    let closed = "TypeError: ep9: the request is closed\n";
    let used = "TypeError: unusable\n";
    check(
        SERVE_ENTRIES,
        &format!(
            "true POST http://a.example/x false cors follow 0\n\
             {closed}{closed}{closed}\
             b true\n\
             201 body [\"x-a\",\"b\",\"content-type\",\"text/plain;charset=UTF-8\"] true false true\n\
             {used}\
             null null false\n\
             sub\n\
             moved\n\
             handle true\n\
             null\n\
             null\n\
             {used}"
        ),
    );
}

/// CoW isolation across Headers, Response, Request, clones, auto content-type, re-entrant getters,
/// empty-value flags, multi-value set, and argument-count vs explicit `undefined` checks.
const COW_AND_ARGS: &str = r#"const show = (v) => JSON.stringify(v);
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

/// A header list has no hole and is written by definition only: index accessors on `Array.prototype` do
/// not run in any step, and each step gives what it gives without them.
const INDEX_ACCESSORS: &str = r#"const go = () => {
  const out = [];
  const add = (v) => { Object.defineProperty(out, out.length, { __proto__: null, value: JSON.stringify(v), writable: true, enumerable: true, configurable: true }); };
  const pairs = [['a', '1'], ['b', '2'], ['a', '3'], ['set-cookie', 'x'], ['Set-Cookie', '']];
  const h = new Headers(pairs);
  const shared = new Headers(h);
  add(h.get('a'));
  h.set('a', 'Z');
  h.append('c', '');
  h.delete('b');
  h.set('new', 0);
  const copy = new Headers(h);
  copy.append('d', '4');
  copy.delete({ toString: () => 'a' });
  for (const x of [h, shared, copy, new Headers({ q: '1', r: 2 }), new Headers(new Map(pairs)), new Response('t', { headers: h }).headers, new Request('http://a/', { headers: copy }).clone().headers]) {
    const seen = {};
    x.forEach((v, k) => { seen[k] = `${seen[k]},${v}`; });
    add(seen);
  }
  const more = new Headers();
  for (let i = 0; i < 40; i++) more.append('k' + (i % 35), 'v' + i);
  more.set('k0', 'one');
  add([more.get('k0'), more.get('k3'), more.has('k34')].join());
  let text = '';
  for (let i = 0; i < out.length; i++) text += out[i] + '\n';
  return text;
};
const before = go();
let calls = 0;
for (let i = 0; i < 12; i++) Object.defineProperty(Array.prototype, i, { get() { calls++; return 'odd'; }, set() { calls++; }, configurable: true });
const after = go();
const n = calls;
for (let i = 0; i < 12; i++) delete Array.prototype[i];
print(n, before === after);
print(before);
"#;

#[test]
fn index_accessors_do_not_reach_a_list() {
    let list =
        r#"{"a":"undefined,Z","c":"undefined,","new":"undefined,0","set-cookie":"undefined,x,"}"#;
    let typed = list.replace(
        r#","new""#,
        r#","content-type":"undefined,text/plain;charset=UTF-8","new""#,
    );
    check(
        INDEX_ACCESSORS,
        &format!(
            "0 true\n\"1, 3\"\n{list}\n\
             {{\"a\":\"undefined,1, 3\",\"b\":\"undefined,2\",\"set-cookie\":\"undefined,x,\"}}\n\
             {{\"c\":\"undefined,\",\"d\":\"undefined,4\",\"new\":\"undefined,0\",\"set-cookie\":\"undefined,x,\"}}\n\
             {{\"q\":\"undefined,1\",\"r\":\"undefined,2\"}}\n\
             {{\"a\":\"undefined,3\",\"b\":\"undefined,2\",\"set-cookie\":\"undefined,x,\"}}\n\
             {typed}\n\
             {{\"c\":\"undefined,\",\"d\":\"undefined,4\",\"new\":\"undefined,0\",\"set-cookie\":\"undefined,x,\"}}\n\
             \"one,v3, v38,true\"\n\n"
        ),
    );
}
