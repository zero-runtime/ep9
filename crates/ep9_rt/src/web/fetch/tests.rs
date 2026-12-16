//! Unit tests of the fetch classes (R40 W2-1): the host functions of `headers.rs` on a runtime,
//! and `lib/fetch.js` through eval code, each JS case twice: plain and with the heap of
//! `ep9rt --gc-stress` (a collection before every allocation, the heap verifier after each).
//! The expected texts are node v24.22.1's output of the same code (with `print` = node's
//! driver), except the cases of the lazy globals and the keep table, which node does not have.
//! A watchdog thread stops a run after [`WATCHDOG`]; the test fails then.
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

use ep9_vm::{Cx, HostFn, JsResult, Local};

use super::headers::{host_header_name, host_header_value, host_is_token};
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
use crate::runtime::Runtime;

/// The time after which the watchdog stops a run.
const WATCHDOG: Duration = Duration::from_secs(300);

/// Runs `f` with a cx of a new runtime; the error text of an uncaught throw.
fn with_cx<T>(f: impl for<'s> FnOnce(&mut Cx<'s>) -> JsResult<T>) -> Result<T, String> {
    let opts = RuntimeOptions {
        stdio: Stdio::Capture(Arc::new(Mutex::new(Vec::new()))),
        ..RuntimeOptions::default()
    };
    let mut rt = Runtime::new(opts).expect("a runtime");
    rt.isolate().with_cx(f).map_err(|e| e.message)
}

/// Calls the host function `f` with the string `input`: `same` (the input string itself),
/// `s:<text>` (another string), `n:<number>` or `b:<bool>`.
fn call_host(f: HostFn, input: &[u16]) -> String {
    let input = input.to_vec();
    with_cx(move |cx| {
        let s = cx.new_string_utf16(&input)?;
        let func = cx.new_builtin_closure(f, "host", 1, Local::undefined());
        let r = cx.call(func, Local::undefined(), &[s.into()])?;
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
    // The lib passes strings only; another value is a TypeError, not a panic.
    let r = with_cx(|cx| {
        let func = cx.new_builtin_closure(host_header_name, "host", 1, Local::undefined());
        cx.call(func, Local::undefined(), &[Local::number(1.0)])
            .map(|_| ())
    });
    assert_eq!(
        r.err().as_deref(),
        Some("TypeError: ep9_rt: n.headerName needs a string")
    );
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

/// RT-PRIMORDIALS: lib/fetch.js runs at the first read of a fetch global, after user code; it
/// calls host functions, not these built-ins, so a patch of them before that read changes
/// nothing (node's output is that of the same code with no patch).
const PATCHED: &str = r#"TextDecoder.prototype.decode = function () { return 'patched'; };
Object.defineProperty(URL.prototype, 'href', { get() { return 'patched'; } });
Array.prototype.push = function () { throw new Error('push'); };
String.prototype.toLowerCase = function () { return 'patched'; };
String.prototype.slice = function () { return 'patched'; };
const h = new Headers({ 'X-Y': ' v ' });
h.append('Set-Cookie', 'a');
h.append('set-cookie', 'b');
h.append('Accept', 'x');
h.append('accept', 'y');
print(h.get('x-y'), JSON.stringify(h.getSetCookie()), JSON.stringify([...h]));
"#;

#[test]
fn patched_built_ins_do_not_change_results() {
    check(
        PATCHED,
        "v [\"a\",\"b\"] [[\"accept\",\"x, y\"],[\"set-cookie\",\"a\"],[\"set-cookie\",\"b\"],[\"x-y\",\"v\"]]\n",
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
