//! JSON.parse, the fast build (route JSON-PARSE-FAST: `src/json/parse/fast.rs` and ep9_vm
//! `abi/json_parse.rs`): each script runs with the human fast paths on (the fast build) and
//! off (the loop of `src/json/parse.rs`), with and without GC stress, and the 4 runs must give
//! the expected lines. The runs with the fast paths on must take the fast build (its FASTDIFF
//! hit counter `json-parse`), the others never.
//!
//! The expected lines are node v26.13.1's output for the same script (`print` = the
//! arguments' ToString joined by spaces; `show` prints a value with its own keys in
//! `[[OwnPropertyKeys]]` order, `!` for a property that is not {w, e, c}, `-0`, and each unit
//! outside printable ASCII as `\hex;`), except `syntax_errors_keep_their_texts`: its lines are
//! the texts of base b4224644 (ep9 keeps V8's older texts; node v26 prints others).

use std::cell::RefCell;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `print(...args)`: ToString of each argument, joined by a space.
fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// The `show` function of the scripts.
const SHOW: &str = r##"
function show(v) {
  if (v === null) return 'null';
  if (typeof v === 'number') return Object.is(v, -0) ? '-0' : String(v);
  if (typeof v === 'string') {
    var o = '';
    for (var i = 0; i < v.length; i++) { var c = v.charCodeAt(i); o += c < 0x20 || c > 0x7e || c === 0x5c ? '\\' + c.toString(16) + ';' : v[i]; }
    return '"' + o + '"';
  }
  if (typeof v !== 'object') return String(v);
  if (Array.isArray(v)) return '[' + v.map(show).join(',') + ']';
  return '{' + Reflect.ownKeys(v).map(function (k) {
    var d = Object.getOwnPropertyDescriptor(v, k);
    return show(k) + (d.writable && d.enumerable && d.configurable ? ':' : '!:') + show(d.value);
  }).join(',') + '}' + (Object.getPrototypeOf(v) === Object.prototype ? '' : '^');
}
"##;

/// Runs `SHOW + src` on a fresh isolate with the human fast paths `fast` and a collection
/// before every `stress`-th allocation (0: none; then the heap verifier): the printed lines
/// or the uncaught exception, and the hits of the fast build. On a thread with a big stack.
fn run(src: &'static str, fast: bool, stress: u32) -> (Result<Vec<String>, String>, u64) {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let text = format!("{SHOW}{src}");
            let unit = ep9_frontend::compile(
                &text,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .expect("the script compiles");
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: stress,
                    verify_after_gc: stress != 0,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            OUT.with(|o| o.borrow_mut().clear());
            let _ = ep9_vm::internals::take_fastdiff_hits();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(fast);
                cx.run_script(unit, "test.js").map(|_| ())
            });
            let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
            let hits = ep9_vm::internals::take_fastdiff_hits()
                .into_iter()
                .find(|(n, _)| *n == "json-parse")
                .map_or(0, |(_, n)| n);
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            // The switch is process-wide and keyed by the isolate id: on again.
            let _ = iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            (r.map(|_| out).map_err(|e| e.message), hits)
        })
        .expect("a thread")
        .join()
        .expect("no panic")
}

/// Runs `src` with the fast paths on and off, without GC stress and with a collection before
/// every `stress`-th allocation: each run gives `want`; the fast build ran in the runs with
/// the fast paths on, never in the others.
fn check(src: &'static str, want: &[&str], stress: u32) {
    let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
    for s in [0, stress] {
        for fast in [true, false] {
            let (got, hits) = run(src, fast, s);
            assert_eq!(got.as_ref(), Ok(&want), "fast paths {fast}, gc stress {s}");
            assert_eq!(hits > 0, fast, "fast build hits {hits}: fast paths {fast}");
        }
    }
}

/// The grammar, the number edges (-0, 2^53 + 1, 1e400, the Clinger range and past it, 400 and 1,000 digits), the escapes and lone surrogates, whitespace, nested empty containers, a text that is not a string.
#[test]
fn values_numbers_and_strings() {
    check(
        r##"
print(show(JSON.parse(' {"a" : [1, -2.5e3, 0.25, 1E2, -0, true, false, null], "b": {"c": "d"}, "": 1} ')));
print(show(JSON.parse('"\\u0041\\u00e9\\ud83d\\ude00\\"\\\\\\/\\b\\f\\n\\r\\t"')));
print(show(JSON.parse('["\ud800", "\\uD800", "\\udc00\\ud800x", "a\\u0000b", "\\u004A\\u004a\\uABCD\\uabcd"]')));
print(show(JSON.parse('[-0, 0, -0.0, -0e5, 0e0, 1E+2, 1e-7, 5e-324, 2e-324, 2.2250738585072014e-308, 1.7976931348623157e308, 1.7976931348623159e308, 1e400, -1e400, -1e-400]')));
print(show(JSON.parse('[9007199254740993, 9007199254740992.5, 999999999999999, 9999999999999999, -999999999999999, 100000000000000000000, 0.1, 0.3, 123.456e10, 4.35, 1e21, 1e22, 1e23, 1e-22, 1e-23, 0.000123, 1.0000000000000000001, 12345678901234567890, 4503599627370497.5, 9007199254740993e1, 9007199254740993e-2, 9007199254740993e3]')));
print(show(JSON.parse('1' + '0'.repeat(400))), show(JSON.parse('0.' + '0'.repeat(500) + '1')), show(JSON.parse('3.' + '3'.repeat(1000) + 'e-1000')), show(JSON.parse('-' + '9'.repeat(16))));
print(show(JSON.parse('["", "a", "x\\ny", "\u00e9", "\u2028\u2029", "' + 'z'.repeat(40) + '", "\\u00e9\u00e9", "\u00ff\u0100", "tab\\there", "q\\"q"]')));
print(show(JSON.parse(' \t\r\n[ \t1 \n, 2\r, [[],{},[[]],[{}],{"a":[]},{"a":{}}], true,false,null]\n ')));
print(show(JSON.parse(12)), show(JSON.parse(true)), show(JSON.parse(null)), show(JSON.parse({ toString: function () { return '[3,{"a":4}]'; } })), show(JSON.parse('"x"')), show(JSON.parse('null')));
"##,
        &[
            "{\"a\":[1,-2500,0.25,100,-0,true,false,null],\"b\":{\"c\":\"d\"},\"\":1}",
            "\"A\\e9;\\d83d;\\de00;\"\\5c;/\\8;\\c;\\a;\\d;\\9;\"",
            "[\"\\d800;\",\"\\d800;\",\"\\dc00;\\d800;x\",\"a\\0;b\",\"JJ\\abcd;\\abcd;\"]",
            "[-0,0,-0,-0,0,100,1e-7,5e-324,0,2.2250738585072014e-308,1.7976931348623157e+308,Infinity,Infinity,-Infinity,-0]",
            "[9007199254740992,9007199254740992,999999999999999,10000000000000000,-999999999999999,100000000000000000000,0.1,0.3,1234560000000,4.35,1e+21,1e+22,1e+23,1e-22,1e-23,0.000123,1,12345678901234567000,4503599627370498,90071992547409940,90071992547409.94,9007199254740993000]",
            "Infinity 0 0 -10000000000000000",
            "[\"\",\"a\",\"x\\a;y\",\"\\e9;\",\"\\2028;\\2029;\",\"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz\",\"\\e9;\\e9;\",\"\\ff;\\100;\",\"tab\\9;here\",\"q\"q\"]",
            "[1,2,[[],{},[[]],[{}],{\"a\":[]},{\"a\":{}}],true,false,null]",
            "12 true null [3,{\"a\":4}] \"x\" null",
        ],
        1,
    );
}

/// `__proto__` is an own data property, a duplicate key keeps its first place and the last value (also through an escape), integer keys come first in ascending order (and an index key moves the object to dictionary mode in both paths), the empty key, keys that are names of `Object.prototype` methods.
#[test]
fn keys_duplicates_proto_and_integer_keys() {
    check(
        r##"
print(show(JSON.parse('{"__proto__": 1, "a": 2, "a": 3, "1": 4, "0": 5, "b": 6, "__proto__": [7]}')));
var p = JSON.parse('{"__proto__": {"x": 1}}'); print(Object.getPrototypeOf(p) === Object.prototype, p.x, Object.keys(p).join(), show(p));
print(show(JSON.parse('{"a":1,"\\u0061":2,"b":3}')));
print(show(JSON.parse('{"4294967295":1,"4294967294":2,"-1":3,"01":4,"1.5":5,"0":6,"a":7,"10":8,"2":9}')));
print(show(JSON.parse('{"":1,"":2,"x":{"":3}}')));
print(show(JSON.parse('{"constructor":1,"toString":2,"hasOwnProperty":3,"valueOf":4,"length":5,"prototype":6}')));
print(show(JSON.parse('{"a":{"a":{"a":{"a":1}}},"a":2}')));
print(show(JSON.parse('[{"x":1,"y":2},{"x":"s","y":2.5},{"x":null,"y":{}},{"y":1,"x":2},{"x":1},{"x":1,"y":2,"z":3},{"x":1,"y":2,"x":3},{"x":1,"0":2,"y":3}]')));
"##,
        &[
            "{\"0\":5,\"1\":4,\"__proto__\":[7],\"a\":3,\"b\":6}",
            "true undefined __proto__ {\"__proto__\":{\"x\":1}}",
            "{\"a\":2,\"b\":3}",
            "{\"0\":6,\"2\":9,\"10\":8,\"4294967294\":2,\"4294967295\":1,\"-1\":3,\"01\":4,\"1.5\":5,\"a\":7}",
            "{\"\":2,\"x\":{\"\":3}}",
            "{\"constructor\":1,\"toString\":2,\"hasOwnProperty\":3,\"valueOf\":4,\"length\":5,\"prototype\":6}",
            "{\"a\":2}",
            "[{\"x\":1,\"y\":2},{\"x\":\"s\",\"y\":2.5},{\"x\":null,\"y\":{}},{\"y\":1,\"x\":2},{\"x\":1},{\"x\":1,\"y\":2,\"z\":3},{\"x\":3,\"y\":2},{\"0\":2,\"x\":1,\"y\":3}]",
        ],
        1,
    );
}

/// Records with 109 distinct keys in one text, keys of 23, 24 and 25 units, 7 and 8 bytes, keys that differ only in a middle byte or the last byte.
#[test]
fn records_with_many_keys() {
    check(
        r##"
var recs = [];
for (var i = 0; i < 200; i++) recs.push('{"id":' + i + ',"name":"n' + i + '","k' + (i * 7919 % 97) + '":' + i + ',"' + 'L'.repeat(20 + i % 10) + '":' + i + '}');
var a = JSON.parse('[' + recs.join(',') + ']');
print(a.length, show(a[0]), show(a[123]), show(a[199]));
var keys = {}; a.forEach(function (o) { Object.keys(o).forEach(function (k) { keys[k] = 1; }); }); print(Object.keys(keys).length);
var t = '[' + Array.from({ length: 40 }, function (_, i) { return '{"' + 'k'.repeat(23) + '":1,"' + 'k'.repeat(24) + '":2,"' + 'k'.repeat(25) + '":3,"":' + i + ',"k":4,"' + 'k'.repeat(7) + '":5,"' + 'k'.repeat(8) + '":6}'; }).join(',') + ']';
var b = JSON.parse(t); print(show(b[39]));
var c = JSON.parse('[' + Array.from({ length: 40 }, function (_, i) { return '{"abcdefgh' + (i % 4) + 'ijklmnop":1,"abcdefghijklmnop' + (i % 3) + '":2,"abcd' + (i % 2) + 'efg":3,"ab":4,"ac":5,"a' + (i % 5) + 'bc":6}'; }).join(',') + ']');
print(show(c[0]), show(c[1]), show(c[5]), show(c[39]));
"##,
        &[
            "200 {\"id\":0,\"name\":\"n0\",\"k0\":0,\"LLLLLLLLLLLLLLLLLLLL\":0} {\"id\":123,\"name\":\"n123\",\"k60\":123,\"LLLLLLLLLLLLLLLLLLLLLLL\":123} {\"id\":199,\"name\":\"n199\",\"k19\":199,\"LLLLLLLLLLLLLLLLLLLLLLLLLLLLL\":199}",
            "109",
            "{\"kkkkkkkkkkkkkkkkkkkkkkk\":1,\"kkkkkkkkkkkkkkkkkkkkkkkk\":2,\"kkkkkkkkkkkkkkkkkkkkkkkkk\":3,\"\":39,\"k\":4,\"kkkkkkk\":5,\"kkkkkkkk\":6}",
            "{\"abcdefgh0ijklmnop\":1,\"abcdefghijklmnop0\":2,\"abcd0efg\":3,\"ab\":4,\"ac\":5,\"a0bc\":6} {\"abcdefgh1ijklmnop\":1,\"abcdefghijklmnop1\":2,\"abcd1efg\":3,\"ab\":4,\"ac\":5,\"a1bc\":6} {\"abcdefgh1ijklmnop\":1,\"abcdefghijklmnop2\":2,\"abcd1efg\":3,\"ab\":4,\"ac\":5,\"a0bc\":6} {\"abcdefgh3ijklmnop\":1,\"abcdefghijklmnop0\":2,\"abcd1efg\":3,\"ab\":4,\"ac\":5,\"a4bc\":6}",
        ],
        7,
    );
}

/// A text with a unit above 0xFF reads as UTF-16 units (the u16 form of the fast build): keys and values above and below 0xFF, escapes, a surrogate pair, keys of 9 to 11 Latin-1 units.
#[test]
fn two_byte_texts() {
    check(
        r##"
var r = [];
for (var i = 0; i < 60; i++) r.push('{"\u4e2d' + (i % 5) + '":"\u6587' + i + '","x":' + i + ',"\u00e9":"\ud83d\ude00","esc\\u4e2d":"a\\u00e9b","' + '\u00e9'.repeat(9 + i % 3) + '":1}');
var a = JSON.parse('[' + r.join(',') + ']'); print(a.length, show(a[0]), show(a[59]));
print(show(JSON.parse('{"\u4e2d":1,"a\u4e2d":2,"\u4e2d":3,"b":"\u4e2d\u6587","c":"\ud83d\ude00","d":[1.5,-0,"\u0100",1e5,-12.25e-1],"\u00e9t\u00e9":"\u00ff"}')));
print(show(JSON.parse('\u3000'.length ? '["\u3000", "\\u3000", 1]' : '')));
"##,
        &[
            "60 {\"\\4e2d;0\":\"\\6587;0\",\"x\":0,\"\\e9;\":\"\\d83d;\\de00;\",\"esc\\4e2d;\":\"a\\e9;b\",\"\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\":1} {\"\\4e2d;4\":\"\\6587;59\",\"x\":59,\"\\e9;\":\"\\d83d;\\de00;\",\"esc\\4e2d;\":\"a\\e9;b\",\"\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\\e9;\":1}",
            "{\"\\4e2d;\":3,\"a\\4e2d;\":2,\"b\":\"\\4e2d;\\6587;\",\"c\":\"\\d83d;\\de00;\",\"d\":[1.5,-0,\"\\100;\",100000,-1.225],\"\\e9;t\\e9;\":\"\\ff;\"}",
            "[\"\\3000;\",\"\\3000;\",1]",
        ],
        7,
    );
}

/// A SLICED text takes the loop of `parse.rs` (`Cx::json_parse_text` gives `None`: no copy), a rope is flattened and takes the fast build; a slice of a UTF-16 parent whose units fit Latin-1.
#[test]
fn sliced_and_rope_texts() {
    check(
        r##"
var big = '[' + Array.from({ length: 50 }, function (_, i) { return '{"id":' + i + ',"name":"n' + i + '"}'; }).join(',') + ']';
var s1 = JSON.parse(('x' + big).slice(1)), s2 = JSON.parse(('  ' + big + '  ').substring(1));
var r = ''; for (var i = 0; i < 30; i++) r += '{"k' + (i % 3) + '":' + i + '}' + (i < 29 ? ',' : '');
print(s1.length, show(s1[49]), s2.length, show(JSON.parse('[' + r + ']')[29]));
var u = ('\u4e2d' + big).slice(1); print(JSON.parse(u)[7].name, JSON.parse(('\u4e2d' + big + '\u4e2d').slice(1, -1)).length);
"##,
        &["50 {\"id\":49,\"name\":\"n49\"} 50 {\"k2\":29}", "n7 50"],
        1,
    );
}

/// The near-limit calls of the heap-limited isolates of `a_sliced_text_takes_no_heap_copy`.
static NEAR_LIMIT_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts the call and raises the limit by 1 GiB, so a request past the limit does not end the
/// process (a kept limit is the fatal "ep9: heap limit reached" panic).
fn count_and_raise(_committed: usize, limit: usize) -> usize {
    NEAR_LIMIT_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    limit.saturating_add(1 << 30)
}

/// A SLICED text makes no copy of itself on the JS heap (Codex review r1): the loop of
/// `parse.rs` reads it through a Rust `Vec<u16>`, as base b4224644 did, and the heap limit does
/// not count that. The setup makes `s`, a slice of 4 MiB spaces and `7`: `s` keeps its parent
/// (4 MiB) live, and `a` keeps the spaces (4 MiB). The heap limit is 2 MiB above what the
/// isolate commits after the setup and a full collection, so a copy of `s` (4 MiB) goes past it
/// and calls the near-limit callback (it counts the call and raises the limit, so the test
/// process goes on). With the fast paths on and off: `JSON.parse(s)` gives 7, with 0
/// near-limit calls (from the setup on) and no hit of the fast build.
#[test]
fn a_sliced_text_takes_no_heap_copy() {
    const N: usize = 4 << 20;
    const SETUP: &str = "var a = ' '.repeat(4194304); var s = (a + '7').slice(1);";
    fn limited(max_heap_bytes: usize) -> Isolate {
        Isolate::new(IsolateConfig {
            heap: HeapConfig {
                max_heap_bytes,
                near_limit: Some(count_and_raise),
                ..HeapConfig::default()
            },
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("an isolate")
    }
    let got = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            let unit = |src: &str| {
                ep9_frontend::compile(
                    src,
                    SourceOpts::script(Strictness::Sloppy),
                    CompileOptions::default(),
                )
                .expect("compiles")
            };
            let set_up = |iso: &mut Isolate| {
                iso.with_cx_checkpoint(|cx| cx.run_script(unit(SETUP), "setup.js").map(|_| ()))
                    .expect("the setup runs");
                iso.collect_garbage();
            };
            // The bytes that an isolate with no limit commits after the same setup.
            let committed = {
                let mut iso = limited(usize::MAX);
                set_up(&mut iso);
                iso.gc_stats().committed_bytes
            };
            let mut got = Vec::new();
            for fast in [true, false] {
                let mut iso = limited(committed + N / 2);
                let before = NEAR_LIMIT_CALLS.load(std::sync::atomic::Ordering::SeqCst);
                set_up(&mut iso);
                let _ = ep9_vm::internals::take_fastdiff_hits();
                iso.with_cx_checkpoint(|cx| {
                    cx.set_human_fast_paths(fast);
                    cx.run_script(unit("var r = JSON.parse(s);"), "parse.js")
                        .map(|_| ())
                })
                .expect("the parse runs");
                let hits = ep9_vm::internals::take_fastdiff_hits()
                    .into_iter()
                    .find(|(n, _)| *n == "json-parse")
                    .map_or(0, |(_, n)| n);
                let near = NEAR_LIMIT_CALLS.load(std::sync::atomic::Ordering::SeqCst) - before;
                let r = global_text(&mut iso, "r");
                let _ = iso.with_cx(|cx| {
                    cx.set_human_fast_paths(true);
                    Ok(())
                });
                iso.verify_heap().expect("a valid heap");
                got.push((fast, r, near, hits));
            }
            got
        })
        .expect("a thread")
        .join()
        .expect("no panic");
    let want = [true, false].map(|fast| (fast, Some("7".to_string()), 0, 0));
    assert_eq!(
        got, want,
        "(fast paths, JSON.parse(s), near-limit calls, fast build hits): a copy of the slice ran"
    );
}

/// Array elements and object members are CreateDataProperty: a proxy on the prototype chain of Array.prototype sees no trap (base b4224644 asked `has` and `set` for each element, with and without a reviver), no inherited setter runs, a read-only inherited element and a frozen Object.prototype change nothing.
#[test]
fn no_prototype_is_asked() {
    check(
        r##"
var log = '';
var P = new Proxy(Object.create(Object.prototype), {
  has: function (t, k) { log += 'has:' + String(k) + ','; return Reflect.has(t, k); },
  get: function (t, k, r) { if (typeof k === 'string') log += 'get:' + k + ','; return Reflect.get(t, k, r); },
  set: function (t, k, v, r) { log += 'set:' + String(k) + ','; return Reflect.set(t, k, v, r); },
  defineProperty: function (t, k, d) { log += 'def:' + String(k) + ','; return Reflect.defineProperty(t, k, d); },
  getOwnPropertyDescriptor: function (t, k) { log += 'gopd:' + String(k) + ','; return Reflect.getOwnPropertyDescriptor(t, k); },
});
Object.setPrototypeOf(Array.prototype, P);
var r1 = JSON.parse('[1,[2,3],{"a":[4]}]');
var r2 = JSON.parse('[1,[2,3],{"a":[4]}]', function (k, v) { return v; });
Object.setPrototypeOf(Array.prototype, Object.prototype);
print(JSON.stringify(r1), JSON.stringify(r2), '|' + log + '|');
Object.defineProperty(Object.prototype, 'x', { set: function (v) { print('setter ran'); }, configurable: true });
Object.defineProperty(Array.prototype, '0', { set: function (v) { print('index setter ran'); }, get: function () { return 'inh'; }, configurable: true });
Object.defineProperty(Array.prototype, '1', { value: 'ro', writable: false, configurable: true });
var t = JSON.parse('{"x":1,"y":[9,8,7]}');
print(Object.getOwnPropertyNames(t).join(), t.x, t.y.join(), Object.getOwnPropertyDescriptor(t.y, '1').writable);
delete Object.prototype.x; delete Array.prototype[0]; delete Array.prototype[1];
Object.freeze(Object.prototype);
var fz = JSON.parse('{"toString":1,"valueOf":2,"__proto__":3}');
print(fz.toString, fz.valueOf, fz.__proto__, Object.isFrozen(Object.prototype));
"##,
        &[
            "[1,[2,3],{\"a\":[4]}] [1,[2,3],{\"a\":[4]}] ||",
            "x,y 1 9,8,7 true",
            "1 2 3 true",
        ],
        1,
    );
}

/// The SyntaxError texts and positions of base b4224644 (V8's older texts, not node v26's), for 59 texts: ends, bad tokens, bad escapes and controls, numbers, literals, a UTF-16 text, a lone surrogate (U+FFFD in the text).
#[test]
fn syntax_errors_keep_their_texts() {
    check(
        r##"
var bad = ['', ' ', '{', '[1,]', '{"a":1,}', '01', '-', '1.', '.5', '+1', '1e', '"\t"', "'a'", '[1] 2', 'tru', 'nul',
  '{a:1}', '"\\x41"', '"\\u12"', '/*c*/1', ' 1', '"abc', '{"a"}', '{"a" 1}', '{"a":}', '{,}', '[,]', '[1 2]',
  '{"a":1 "b":2}', '{"a":1}}', '"\\', '"\\u', '"\\uG000"', '"\\u000G"', '"a\u0001b"', '{"a\u0001":1}', '{"\\q":1}',
  '{"a\\', '-a', '-01', '1.e5', '1E-x', 'true1', 'fals', '{"a":tru}', ' []', '"\ud800', '{"\ud800', '[1,2,',
  '{"a":"b"', '中', '"中', '[中]', '{"中":中}', '{"a":01}', '[-]', '[1e]', '["\ud800"x]', '{"k":1,\ud83d}'];
for (var i = 0; i < bad.length; i++) {
  try { JSON.parse(bad[i]); print(i, 'ok'); } catch (e) { print(i, e.name + ': ' + e.message); }
}
"##,
        &[
            "0 SyntaxError: Unexpected end of JSON input",
            "1 SyntaxError: Unexpected end of JSON input",
            "2 SyntaxError: Unexpected end of JSON input",
            "3 SyntaxError: Unexpected token ']' in JSON at position 3",
            "4 SyntaxError: Unexpected token '}' in JSON at position 7",
            "5 SyntaxError: Unexpected token '1' in JSON at position 1",
            "6 SyntaxError: Unexpected end of JSON input",
            "7 SyntaxError: Unexpected end of JSON input",
            "8 SyntaxError: Unexpected token '.' in JSON at position 0",
            "9 SyntaxError: Unexpected token '+' in JSON at position 0",
            "10 SyntaxError: Unexpected end of JSON input",
            "11 SyntaxError: Bad control character in string literal in JSON at position 1",
            "12 SyntaxError: Unexpected token ''' in JSON at position 0",
            "13 SyntaxError: Unexpected token '2' in JSON at position 4",
            "14 SyntaxError: Unexpected end of JSON input",
            "15 SyntaxError: Unexpected end of JSON input",
            "16 SyntaxError: Unexpected token 'a' in JSON at position 1",
            "17 SyntaxError: Bad escaped character in JSON at position 2",
            "18 SyntaxError: Bad escaped character in JSON at position 5",
            "19 SyntaxError: Unexpected token '/' in JSON at position 0",
            "20 SyntaxError: Unexpected token '\u{a0}' in JSON at position 0",
            "21 SyntaxError: Unterminated string in JSON at position 4",
            "22 SyntaxError: Unexpected token '}' in JSON at position 4",
            "23 SyntaxError: Unexpected token '1' in JSON at position 5",
            "24 SyntaxError: Unexpected token '}' in JSON at position 5",
            "25 SyntaxError: Unexpected token ',' in JSON at position 1",
            "26 SyntaxError: Unexpected token ',' in JSON at position 1",
            "27 SyntaxError: Unexpected token '2' in JSON at position 3",
            "28 SyntaxError: Unexpected token '\"' in JSON at position 7",
            "29 SyntaxError: Unexpected token '}' in JSON at position 7",
            "30 SyntaxError: Bad escaped character in JSON at position 2",
            "31 SyntaxError: Bad escaped character in JSON at position 3",
            "32 SyntaxError: Bad escaped character in JSON at position 3",
            "33 SyntaxError: Bad escaped character in JSON at position 6",
            "34 SyntaxError: Bad control character in string literal in JSON at position 2",
            "35 SyntaxError: Bad control character in string literal in JSON at position 3",
            "36 SyntaxError: Bad escaped character in JSON at position 3",
            "37 SyntaxError: Bad escaped character in JSON at position 4",
            "38 SyntaxError: Unexpected token 'a' in JSON at position 1",
            "39 SyntaxError: Unexpected token '1' in JSON at position 2",
            "40 SyntaxError: Unexpected token 'e' in JSON at position 2",
            "41 SyntaxError: Unexpected token 'x' in JSON at position 3",
            "42 SyntaxError: Unexpected token '1' in JSON at position 4",
            "43 SyntaxError: Unexpected end of JSON input",
            "44 SyntaxError: Unexpected token '}' in JSON at position 8",
            "45 SyntaxError: Unexpected token '\u{2028}' in JSON at position 0",
            "46 SyntaxError: Unterminated string in JSON at position 2",
            "47 SyntaxError: Unterminated string in JSON at position 3",
            "48 SyntaxError: Unexpected end of JSON input",
            "49 SyntaxError: Unexpected end of JSON input",
            "50 SyntaxError: Unexpected token '中' in JSON at position 0",
            "51 SyntaxError: Unterminated string in JSON at position 2",
            "52 SyntaxError: Unexpected token '中' in JSON at position 1",
            "53 SyntaxError: Unexpected token '中' in JSON at position 5",
            "54 SyntaxError: Unexpected token '1' in JSON at position 6",
            "55 SyntaxError: Unexpected token ']' in JSON at position 2",
            "56 SyntaxError: Unexpected token ']' in JSON at position 3",
            "57 SyntaxError: Unexpected token 'x' in JSON at position 4",
            "58 SyntaxError: Unexpected token '\u{fffd}' in JSON at position 7",
        ],
        1,
    );
}

/// 400 generated texts (nesting, duplicate, index and escaped keys, every number and string form) and one array of 300 of them: the count and an FNV-1a hash of the `show` text of each result.
#[test]
fn generated_texts_match_node() {
    check(
        r##"
var seed = 7;
function rnd(n) { seed = (seed * 1103515245 + 12345) % 2147483648; return seed % n; }
var KEYS = ['id', 'name', 'url', 'line', 'column', '__proto__', '0', '17', '', 'ké', '中', 'long_key_' + 'x'.repeat(20), 'esc\\"q', 'a\\u0062c'];
var STRS = ['', 'plain', 'with \\"escape\\"', '\\u00e9t\\u00e9', 'ÿþ', '中文', '\\ud800', 'x'.repeat(30), 'tab\\t', '\\/'];
var NUMS = ['0', '-0', '1', '-17', '3.25', '1e21', '-2.5E-3', '123456789012345678', '0.1', '9007199254740993', '1e400'];
function gen(d) {
  var r = rnd(d > 4 ? 6 : 9);
  if (r < 2) return NUMS[rnd(NUMS.length)];
  if (r < 4) return '"' + STRS[rnd(STRS.length)] + '"';
  if (r === 4) return ['true', 'false', 'null'][rnd(3)];
  if (r === 5) return ' ' + NUMS[rnd(NUMS.length)] + '\n';
  if (r < 8) { var n = rnd(6), a = []; for (var i = 0; i < n; i++) a.push(gen(d + 1)); return '[' + a.join(',') + ']'; }
  var m = rnd(7), o = [];
  for (var i = 0; i < m; i++) o.push('"' + KEYS[rnd(KEYS.length)] + '"' + (rnd(4) ? ':' : ' : ') + gen(d + 1));
  return '{' + o.join(',') + '}';
}
var h = 0x811c9dc5, count = 0;
function fnv(s) { for (var i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; } }
for (var i = 0; i < 400; i++) {
  var text = gen(0);
  var v; try { v = show(JSON.parse(text)); } catch (e) { v = e.name; }
  fnv(v); count++;
  // the same texts as records: one array of 20 of them
}
var recs = []; for (var i = 0; i < 300; i++) recs.push(gen(3));
fnv(show(JSON.parse('[' + recs.join(',') + ']')));
print(count, h.toString(16));
"##,
        &["400 dbc07bee"],
        101,
    );
}

/// Big and deep texts: 100,000 nested arrays and 20,000 nested objects (no Rust recursion in
/// either loop: the open containers are in a list), 200,001 elements, an object of
/// 1,100 keys (past the 1,020 fast properties: dictionary mode in both paths), 100 objects
/// that give one shape 100 transitions. GC stress: a collection every 16,384th allocation (a
/// collection at each one would make the 100,000 open arrays quadratic).
#[test]
fn big_deep_and_wide_texts() {
    check(
        r##"
var n = 100000; var deep = JSON.parse('['.repeat(n) + ']'.repeat(n)); var d = 1, x = deep; while (x.length) { x = x[0]; d++; }
var dobj = JSON.parse('{"a":'.repeat(20000) + '1' + '}'.repeat(20000)); var dd = 0, y = dobj; while (typeof y === 'object') { y = y.a; dd++; }
var arr = JSON.parse('[' + '1,'.repeat(200000) + '2]');
var w = JSON.parse('{' + Array.from({ length: 1100 }, function (_, i) { return '"w' + i + '":' + i; }).join(',') + '}');
var f = JSON.parse('[' + Array.from({ length: 100 }, function (_, i) { return '{"a":1,"b' + i + '":' + i + '}'; }).join(',') + ']');
print(d, dd, y, arr.length, arr[200000], Object.keys(w).length, w.w1099, Object.keys(w)[1050], show(f[99]), Object.keys(f[70]).join());
"##,
        &["100000 20000 1 200001 2 1100 1099 w1050 {\"a\":1,\"b99\":99} a,b70"],
        1 << 14,
    );
}

/// Texts made from 2 seeds (Latin-1 and UTF-16) by cutting them at each position (then a
/// space, so the text is not SLICED: a SLICED text takes the spec loop) and by
/// putting one of 12 units at each position (in place of the unit there, or before it): the
/// fast build and the spec loop give the same result or the same SyntaxError text for each
/// of the 2,080 texts.
#[test]
fn fast_and_spec_paths_agree_on_cut_and_changed_texts() {
    const SRC: &str = r##"
var seeds = ['[{"id":1,"n":"x\\"y","t":["a",-2.5e3],"v":{"k":null}},{"id":2,"n":"\\u00e9","t":[],"v":{}}]',
             '{"\u4e2d":["\\u4e2d",1.5,true],"\u00e9":{"a":"\u0100"}}'];
var subs = ['', '"', '\\', ':', ',', '{', ']', 'x', '0', '-', '\u0001', '\u4e2d'];
var n = 0, out = [];
function run(s) {
  var r;
  try { r = show(JSON.parse(s)); } catch (e) { r = e.name + ': ' + e.message; }
  out.push(r); n++;
}
for (var si = 0; si < seeds.length; si++) {
  var s = seeds[si];
  for (var i = 0; i <= s.length; i++) {
    run(s.slice(0, i) + ' ');
    for (var j = 0; j < subs.length; j++) run(s.slice(0, i) + subs[j] + s.slice(i + 1));
    for (var j = 0; j < subs.length; j += 4) run(s.slice(0, i) + subs[j] + s.slice(i));
  }
}
print(n);
for (var i = 0; i < out.length; i++) print(out[i]);
"##;
    let (on, hits) = run(SRC, true, 0);
    let (off, none) = run(SRC, false, 0);
    let on = on.expect("runs");
    assert_eq!(on[0], "2080");
    assert_eq!(Ok(&on), off.as_ref());
    assert!(hits > 2000 && none == 0, "hits {hits}, {none}");
}

/// Route JSON-SIMD-READ: texts whose white space, strings, escapes and numbers have every length
/// around the steps of 8, 16 and 64 units, and the lines of one depth that are not the same (another
/// length, another unit at any place, an error in them, the end of the text): the fast build and the
/// spec loop give the same result or the same SyntaxError text for each one, as one-byte and as
/// two-byte texts.
#[test]
fn fast_and_spec_paths_agree_on_every_length() {
    const SRC: &str = r##"
var n = 0, h = 0x811c9dc5, bad = 0, out = [];
function one(s) {
  var r, m = '';
  try { r = show(JSON.parse(s)); } catch (e) { r = e.name; m = ': ' + e.message; bad++; }
  for (var i = 0; i < r.length; i++) { h ^= r.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; }
  out.push(r.slice(0, 90) + m); n++;
}
function run(s) { one(s); one('["\u4e2d",' + s + ' ]'); }
var L = [0, 1, 2, 5, 7, 8, 9, 15, 16, 17, 23, 24, 25, 31, 32, 33, 40, 63, 64, 65, 80, 127, 128, 129, 130, 144, 192, 200, 260];
// Strings: a run of n units, what ends it, and more after it.
var ENDS = ['', '\\n', '\\"', '\\\\', '\\/', '\\u00e9', '\\u4e2d', '\\ud83d\\ude00', '\u00ff', '\u0100', '\u4e2d', '\\x', '\\u12', '\\u12g4', '\\', '\n', '\u0000', '\u001f', '"', '" "'];
for (var a of L) for (var e of ENDS) {
  var s = 'k'.repeat(a) + e;
  run('"' + s + '"');
  run('{"' + s + '":["' + s + 'tail' + e + 'x'.repeat(a % 19) + '"]}');
  run('["' + s);
}
// Lines: 3 of one depth, one of them with a change at the place p.
var WS = [' ', '\t', '\r', '\n', 'x', '\u0001', '\u00a0', '\u2028', ','];
for (var a of [0, 1, 2, 4, 6, 7, 8, 9, 12, 16, 17, 24, 33, 70]) {
  var ws = '\n' + ' '.repeat(a);
  for (var p of [0, 1, 3, 7, 8, 9, 15, 16, a - 1, a]) if (p >= 0 && p <= a) for (var c of WS) {
    var other = ws.slice(0, p) + c + ws.slice(p + 1);
    run('[' + ws + '1,' + ws + '{"a":' + ws + '2,' + ws + '"b":  3' + ws + '},' + other + '4,' + ws + '5' + other + ']');
  }
  for (var b of [0, 1, a, a + 1, a + 8]) {
    var more = '\n' + ' '.repeat(b);
    run('{' + ws + '"a": [' + more + '1' + ws + '],' + ws + '"b" :' + more + '{' + more + '}' + ws + '}');
    run('[' + ws + '1,' + ws + '2,' + more);
  }
}
// Containers in containers, past the depths that have a line of their own.
for (var w of [1, 2, 3, 4, 9]) {
  var v = 1; for (var i = 0; i < 24; i++) v = i % 3 ? { k: v, l: [v === 1 ? 'x' : 1, 2] } : [v, 3];
  var t = JSON.stringify(v, null, w);
  run(t); run(JSON.stringify(v, null, '\t'.repeat(w)));
  // Other line ends, empty lines, one space after each `,`, and lines that change their form.
  for (var e of ['\r\n', '\r', '\n\n', '\n\t', ' ', '']) run(t.replace(/\n/g, e));
  run(JSON.stringify(v).replace(/,/g, ', '));
  run('[' + t + ',' + t.replace(/\n/g, '\r\n') + ',\n' + t + ',' + JSON.stringify(v, null, w + 1) + ']');
}
// Numbers of every count of digits before and after the point, at the end of a text and in it.
var D = '1234567890987654321012345';
for (var a = 0; a <= 21; a++) for (var b = 0; b <= 21; b++) for (var x of ['', 'e5', 'E-3', '.', 'e', '-', '\u0131']) {
  var t = D.slice(0, a) + (b ? '.' + D.slice(3, 3 + b) : '') + x;
  one(t); one('-' + t); one('[0.' + t.replace('.', '') + ',' + t + ']');
}
print(n, bad, h.toString(16));
for (var i = 0; i < out.length; i++) print(out[i]);
"##;
    let (on, hits) = run(SRC, true, 0);
    let (off, none) = run(SRC, false, 0);
    let on = on.expect("runs");
    let off = off.expect("runs");
    for (i, (a, b)) in on.iter().zip(&off).enumerate().skip(1) {
        assert_eq!(a, b, "text {i}");
    }
    assert_eq!(on, off);
    // The texts, the errors, and a hash of the results with the names of the errors: as node v24.
    assert_eq!(on[0], "15806 9340 7b678e74");
    assert!(hits > 10_000 && none == 0, "hits {hits}, {none}");
}

/// Route JSON-SIMD-READ: lists of integers with one other value at places around the room of the stack
/// of values and the polls of a scan: a number that goes another way, an error, the end of the text,
/// and an object or a text where a list is not. The fast build and the spec loop give the same result
/// or SyntaxError text.
#[test]
fn lists_of_integers_with_one_other_value() {
    const SRC: &str = r##"
var n = 0, h = 0x811c9dc5, bad = 0, out = [];
function one(s) {
  var r, m = '';
  try { r = show(JSON.parse(s)); } catch (e) { r = e.name; m = ': ' + e.message; bad++; }
  for (var i = 0; i < r.length; i++) { h ^= r.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; }
  out.push(r.slice(-90) + m); n++;
}
function run(s) { one(s); one('["\u4e2d",' + s + ']'); }
var OTHER = ['7', '-7', '0', '-0', '01', '-', '-a', '1.5', '-0.25', '1.', '1e3', '1E', '12345', '123456', '1234567',
  '12345678', '123456789', '-123456789', '1234567890', '123456789.5', '12345678901234567890', ' 5', '5 ', '\n5',
  '"s"', '[1,2]', '{"a":1,"b":2}', '{"a":1,2}', 'true', 'nul', '', ',', '}', ']', '1]', '\u0131', '1\u0131'];
for (var a of [0, 1, 2, 30, 61, 62, 63, 64, 65, 66, 127, 128, 254, 255, 256, 257, 258, 700]) {
  var list = []; for (var i = 0; i < a; i++) list.push(i * 37 % 1009 - 9);
  for (var x of OTHER) {
    var before = list.concat([x]).join(',');
    run('[' + before + ']'); run('[' + before + ',1,2,3]'); run('[' + before);
  }
  run(list.join(',')); run('{"a":' + list.join(',') + '}'); run('{"a":[' + list + '],"b":[' + list + ']}');
}
print(n, bad, h.toString(16));
for (var i = 0; i < out.length; i++) print(out[i]);
"##;
    let (on, hits) = run(SRC, true, 0);
    let (off, none) = run(SRC, false, 0);
    let on = on.expect("runs");
    let off = off.expect("runs");
    for (i, (a, b)) in on.iter().zip(&off).enumerate().skip(1) {
        assert_eq!(a, b, "text {i}");
    }
    assert_eq!(on, off);
    // As node v24.
    assert_eq!(on[0], "4104 2352 b779091d");
    assert!(hits > 1_000 && none == 0, "hits {hits}, {none}");
}

/// The fast build takes one interrupt budget unit per value, as the spec loop does (DL
/// M2-P2-POLL): a termination requested after a setup script made a text of 50,001 values
/// stops `JSON.parse` of it (the second script has no loop and no other call that polls), with
/// the fast paths on and off; the isolate works again. With the poll gone, the parse ends and
/// `stage` is "reached 50001".
#[test]
fn termination_stops_a_long_parse() {
    for fast in [true, false] {
        let got = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let unit = |src: &str| {
                    ep9_frontend::compile(
                        src,
                        SourceOpts::script(Strictness::Sloppy),
                        CompileOptions::default(),
                    )
                    .expect("compiles")
                };
                let mut iso = Isolate::new(IsolateConfig {
                    builtins: Some(&ep9_builtins::TABLE),
                    ..IsolateConfig::default()
                })
                .expect("an isolate");
                iso.with_cx_checkpoint(|cx| {
                    cx.set_human_fast_paths(fast);
                    let setup = "var stage = 'setup'; var t = '[' + '1,'.repeat(50000) + '1]';";
                    cx.run_script(unit(setup), "setup.js").map(|_| ())
                })
                .expect("the setup runs");
                let _ = ep9_vm::internals::take_fastdiff_hits();
                iso.terminate_handle().terminate();
                let r = iso.with_cx_checkpoint(|cx| {
                    let call =
                        "stage = 'before'; var r = JSON.parse(t).length; stage = 'reached ' + r;";
                    cx.run_script(unit(call), "call.js").map(|_| ())
                });
                let hits = ep9_vm::internals::take_fastdiff_hits()
                    .into_iter()
                    .find(|(n, _)| *n == "json-parse")
                    .map_or(0, |(_, n)| n);
                let terminated = r.is_err_and(|e| e.terminated);
                let stage = global_text(&mut iso, "stage");
                iso.with_cx_checkpoint(|cx| {
                    cx.run_script(unit("stage = 'again'"), "again.js")
                        .map(|_| ())
                })
                .expect("runs");
                let again = global_text(&mut iso, "stage");
                let _ = iso.with_cx(|cx| {
                    cx.set_human_fast_paths(true);
                    Ok(())
                });
                (terminated, stage, again, hits)
            })
            .expect("a thread")
            .join()
            .expect("no panic");
        assert_eq!(
            got,
            (
                true,
                Some("before".to_string()),
                Some("again".to_string()),
                u64::from(fast)
            ),
            "fast paths {fast}"
        );
    }
}

/// The global binding `name` as text, or `None`.
fn global_text(iso: &mut Isolate, name: &str) -> Option<String> {
    iso.with_cx(|cx| Ok(cx.global_binding(name)?.map(|v| cx.display(v))))
        .expect("the read does not throw")
}

/// The key tree (ep9_vm `abi/json_object.rs`), each key that it does not take, at each place of an
/// object, in texts parsed twice (the second time the tree knows the keys before it): a duplicate,
/// an index key, a key with an escape (also one that spells a known key), and `__proto__`, which it
/// does take. The members before, at and after such a key keep their order and values.
#[test]
fn the_keys_that_leave_the_key_tree() {
    check(
        r##"
var odd = ['"a":9', '"b":9', '"0":9', '"4294967294":9', '"4294967295":9', '"\\u0061":9', '"\\n":9', '"q\\"q":9', '"__proto__":{"a":1}', '"":9'];
var base = ['"a":1', '"b":[2]', '"c":{"a":3}', '"d":"4"'];
for (var i = 0; i < odd.length; i++) {
  var out = [];
  for (var at = 0; at <= base.length; at++) {
    var m = base.slice(); m.splice(at, 0, odd[i]);
    var t = '{' + m.join(',') + '}', one = show(JSON.parse(t)), two = show(JSON.parse('[' + t + ',' + t + ']'));
    out.push(one, two === '[' + one + ',' + one + ']');
  }
  print(out.join(' '));
}
print(show(JSON.parse('{"a":1,"a":2,"a":3}')), show(JSON.parse('{"a":1,"b":2,"a":{"a":1,"a":2},"b":[{"b":1,"b":2}]}')), show(JSON.parse('{"0":{"0":1,"x":{"1":2}},"x":{"0":3}}')));
print(show(JSON.parse('{ "a" : 1 , "b" :2,"c": 3 ,"a"  :4}')), show(JSON.parse('{"a" :1}')), show(JSON.parse('{\n"a"\t:\r1}')));
"##,
        &[
            "{\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true",
            "{\"b\":[2],\"a\":1,\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":9,\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":9,\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":9,\"c\":{\"a\":3},\"d\":\"4\"} true",
            "{\"0\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"0\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"0\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"0\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"0\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true",
            "{\"4294967294\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"4294967294\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"4294967294\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"4294967294\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"4294967294\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true",
            "{\"4294967295\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"4294967295\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"4294967295\":9,\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"4294967295\":9,\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\",\"4294967295\":9} true",
            "{\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true",
            "{\"\\a;\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"\\a;\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"\\a;\":9,\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"\\a;\":9,\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\",\"\\a;\":9} true",
            "{\"q\"q\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"q\"q\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"q\"q\":9,\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"q\"q\":9,\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\",\"q\"q\":9} true",
            "{\"__proto__\":{\"a\":1},\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"__proto__\":{\"a\":1},\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"__proto__\":{\"a\":1},\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"__proto__\":{\"a\":1},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\",\"__proto__\":{\"a\":1}} true",
            "{\"\":9,\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"\":9,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"\":9,\"c\":{\"a\":3},\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"\":9,\"d\":\"4\"} true {\"a\":1,\"b\":[2],\"c\":{\"a\":3},\"d\":\"4\",\"\":9} true",
            "{\"a\":3} {\"a\":{\"a\":2},\"b\":[{\"b\":2}]} {\"0\":{\"0\":1,\"x\":{\"1\":2}},\"x\":{\"0\":3}}",
            "{\"a\":4,\"b\":2,\"c\":3} {\"a\":1} {\"a\":1}",
        ],
        13,
    );
}

/// Keys of 1 to 300 units in the key tree: for each length, keys that differ only in the first, a
/// middle or the last unit, and the prefix and the extension by one unit; each is read as itself,
/// also when another of them is the expected key, in a one-byte text and in a two-byte one. Keys of
/// 256 units are in the tree, of 257 not.
#[test]
fn keys_that_differ_in_one_unit() {
    check(
        r##"
var lens = [1, 2, 3, 7, 8, 9, 15, 16, 17, 23, 24, 25, 31, 32, 33, 40, 41, 255, 256, 257, 300], bad = 0, n = 0;
for (var li = 0; li < lens.length; li++) {
  var len = lens[li], keys = ['k'.repeat(len)];
  for (var at of [0, 1, 7, 8, len >> 1, len - 9, len - 8, len - 1]) if (at >= 0 && at < len) keys.push('k'.repeat(at) + 'X' + 'k'.repeat(len - at - 1));
  keys.push('k'.repeat(len - 1), 'k'.repeat(len + 1)); keys = Array.from(new Set(keys));
  for (var end of ['', ',"\u4e2d"']) for (var i = 0; i < keys.length; i++) for (var j = 0; j < keys.length; j++) {
    var o = JSON.parse('[{"' + keys[i] + '":1,"z":2},{"' + keys[j] + '":3,"z":4}' + end + ']'); n++;
    if (o[0][keys[i]] !== 1 || o[1][keys[j]] !== 3 || Object.keys(o[0]).join() !== keys[i] + ',z' || Object.keys(o[1]).join() !== keys[j] + ',z') bad++;
  }
}
print(n, bad);
var a = JSON.parse('[{"\u00e9":1},{"\u00e9\u00e9":1},{"\u00ff":2},{"e":3},{"\u00e9":4}]'); print(show(a));
var b = JSON.parse('[{"\u00e9":1},{"\u4e2d":1},{"\u00e9\u4e2d":2},{"e":3},{"\u00e9":4},{"\u4e2d":5},{"ab":6}]'); print(show(b));
var c = JSON.parse('[{"\u00e9":1},{"-":1},{"N":2},{"ab":3},{"a":4,"b":5}]'); print(show(c));
"##,
        &[
            "3834 0",
            "[{\"\\e9;\":1},{\"\\e9;\\e9;\":1},{\"\\ff;\":2},{\"e\":3},{\"\\e9;\":4}]",
            "[{\"\\e9;\":1},{\"\\4e2d;\":1},{\"\\e9;\\4e2d;\":2},{\"e\":3},{\"\\e9;\":4},{\"\\4e2d;\":5},{\"ab\":6}]",
            "[{\"\\e9;\":1},{\"-\":1},{\"N\":2},{\"ab\":3},{\"a\":4,\"b\":5}]",
        ],
        101,
    );
}

/// A key of two-byte units stays that key: the hash of the first one is 0 and that of the second one
/// the bytes of `oJR`, and a later one-byte text with a key of the same length, at each place of an
/// object and at the end of the text, has its own key.
#[test]
fn a_two_byte_key_is_no_later_one_byte_key() {
    check(
        r##"
var wide = ['\u5f25\u5417\u714b\u6089\u5390', '\u7131\u1012\u658d'], plain = [['admin', 'hello', 'token'], ['oJR', 'abc', 'xyz']];
for (var i = 0; i < 2; i++) for (var t of ['{"K":true,"b":2}', '{"user":{"K":1}}', '{"x":1,"K":"abc"}', '{"K":1}', '[{"K":1},{"K":2}]']) {
  var w = JSON.parse(t.replaceAll('K', wide[i])); print(show(w), plain[i].map(function (k) { return JSON.stringify(JSON.parse(t.replaceAll('K', k))); }).join(' '));
}
"##,
        &[
            "{\"\\5f25;\\5417;\\714b;\\6089;\\5390;\":true,\"b\":2} {\"admin\":true,\"b\":2} {\"hello\":true,\"b\":2} {\"token\":true,\"b\":2}",
            "{\"user\":{\"\\5f25;\\5417;\\714b;\\6089;\\5390;\":1}} {\"user\":{\"admin\":1}} {\"user\":{\"hello\":1}} {\"user\":{\"token\":1}}",
            "{\"x\":1,\"\\5f25;\\5417;\\714b;\\6089;\\5390;\":\"abc\"} {\"x\":1,\"admin\":\"abc\"} {\"x\":1,\"hello\":\"abc\"} {\"x\":1,\"token\":\"abc\"}",
            "{\"\\5f25;\\5417;\\714b;\\6089;\\5390;\":1} {\"admin\":1} {\"hello\":1} {\"token\":1}",
            "[{\"\\5f25;\\5417;\\714b;\\6089;\\5390;\":1},{\"\\5f25;\\5417;\\714b;\\6089;\\5390;\":2}] [{\"admin\":1},{\"admin\":2}] [{\"hello\":1},{\"hello\":2}] [{\"token\":1},{\"token\":2}]",
            "{\"\\7131;\\1012;\\658d;\":true,\"b\":2} {\"oJR\":true,\"b\":2} {\"abc\":true,\"b\":2} {\"xyz\":true,\"b\":2}",
            "{\"user\":{\"\\7131;\\1012;\\658d;\":1}} {\"user\":{\"oJR\":1}} {\"user\":{\"abc\":1}} {\"user\":{\"xyz\":1}}",
            "{\"x\":1,\"\\7131;\\1012;\\658d;\":\"abc\"} {\"x\":1,\"oJR\":\"abc\"} {\"x\":1,\"abc\":\"abc\"} {\"x\":1,\"xyz\":\"abc\"}",
            "{\"\\7131;\\1012;\\658d;\":1} {\"oJR\":1} {\"abc\":1} {\"xyz\":1}",
            "[{\"\\7131;\\1012;\\658d;\":1},{\"\\7131;\\1012;\\658d;\":2}] [{\"oJR\":1},{\"oJR\":2}] [{\"abc\":1},{\"abc\":2}] [{\"xyz\":1},{\"xyz\":2}]",
        ],
        1,
    );
}

/// A text with no container (a number, a string, `true`, `false`, `null`), with whitespace around it,
/// with an escape, and each with something wrong before, in or after it.
#[test]
fn texts_with_no_container() {
    check(
        r##"
var ok = ['17', '-0', '0', '-1.5e3', '1234567890123', '"abc"', '""', '"a"', '"\u4e2d"', '"a\\nb"', '"\\u0041"', 'true', 'false', 'null'];
print(ok.map(function (t) { return show(JSON.parse(t)) + show(JSON.parse(' \n' + t + '\t\r ')); }).join(' '));
var bad = ['', ' ', '01', '-', '1.', '1e', '+1', '.5', '"abc', '"a\nb"', '"\\x"', '"\\u12"', "'a'", 'tru', 'trux', 'nul', 'falsey', 'nullnull', '1 2', '"a" "b"', 'true,', '1]', '"a"}', '\u00a01', '\u4e2d', '"a"\u4e2d', 'undefined', 'NaN'];
print(bad.map(function (t) { try { return 'value ' + show(JSON.parse(t)); } catch (e) { return e.name; } }).join(' '));
"##,
        &[
            "1717 -0-0 00 -1500-1500 12345678901231234567890123 \"abc\"\"abc\" \"\"\"\" \"a\"\"a\" \"\\4e2d;\"\"\\4e2d;\" \"a\\a;b\"\"a\\a;b\" \"A\"\"A\" truetrue falsefalse nullnull",
            "SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError SyntaxError",
        ],
        1,
    );
}

/// The bounds of the key tree: objects of 127 to 300 keys (128 is the most on a path), 70 keys
/// after one key (64 is the most), 600 first keys (512), 2,500 keys in all (2,048 nodes), an object
/// of 1,100 keys (dictionary mode). After each the known texts still parse as before.
#[test]
fn more_keys_than_the_key_tree_takes() {
    check(
        r##"
function obj(n, p, v) { var a = []; for (var i = 0; i < n; i++) a.push('"' + p + i + '":' + v(i)); return '{' + a.join(',') + '}'; }
function ok(o, n, p, v) { var k = Object.keys(o); if (k.length !== n) return false; for (var i = 0; i < n; i++) if (k[i] !== p + i || JSON.stringify(o[p + i]) !== v(i)) return false; return true; }
var id = function (i) { return String(i); }, nest = function (i) { return i % 7 ? '"s' + i + '"' : '{"in":[' + i + ',{"d":' + i + '}]}'; };
var out = [];
for (var n of [1, 8, 9, 16, 17, 63, 64, 65, 127, 128, 129, 130, 300, 1100]) for (var f of [id, nest]) { var t = obj(n, 'k' + n + '_', f), a = JSON.parse('[' + t + ',' + t + ']'); out.push(ok(a[0], n, 'k' + n + '_', f) && ok(a[1], n, 'k' + n + '_', f)); }
print(out.join());
var after = JSON.parse('[' + Array.from({ length: 70 }, function (_, i) { return '{"same":' + i + ',"n' + i + '":[' + i + ']}'; }).join(',') + ']'); print(after.length, show(after[0]), show(after[63]), show(after[64]), show(after[69]));
var first = JSON.parse('[' + Array.from({ length: 600 }, function (_, i) { return '{"f' + i + '":' + i + ',"g":1}'; }).join(',') + ']'); print(first.length, show(first[0]), show(first[511]), show(first[512]), show(first[599]));
var many = JSON.parse('[' + Array.from({ length: 50 }, function (_, i) { return obj(50, 'm' + i + '_', id); }).join(',') + ']'); print(many.length, many.every(function (o, i) { return ok(o, 50, 'm' + i + '_', id); }));
print(show(JSON.parse('[{"same":1,"n0":2},{"same":1,"n69":2},{"f599":1,"g":{"f0":1}}]')));
"##,
        &[
            "true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true",
            "70 {\"same\":0,\"n0\":[0]} {\"same\":63,\"n63\":[63]} {\"same\":64,\"n64\":[64]} {\"same\":69,\"n69\":[69]}",
            "600 {\"f0\":0,\"g\":1} {\"f511\":511,\"g\":1} {\"f512\":512,\"g\":1} {\"f599\":599,\"g\":1}",
            "50 true",
            "[{\"same\":1,\"n0\":2},{\"same\":1,\"n69\":2},{\"f599\":1,\"g\":{\"f0\":1}}]",
        ],
        1009,
    );
}

/// The stack of values (64 on the native stack, older ones in cells, 32 at a time): arrays of each length
/// around these numbers, flat and with arrays, objects and wide objects at each place, and objects
/// whose values cross the window. Under GC stress the cells are the only holders of the older
/// values.
#[test]
fn more_values_than_the_window() {
    check(
        r##"
function item(i, k) { switch (k) { case 0: return String(i); case 1: return '"s' + i + '"'; case 2: return '{"a":"x' + i + '","b":[' + i + ',"y' + i + '"]}'; case 3: return '[[],["z' + i + '"],{}]'; default: return i % 5 ? i + '.5' : '{' + Array.from({ length: 70 }, function (_, j) { return '"w' + j + '":"v' + i + '_' + j + '"'; }).join(',') + '}'; } }
var out = [];
for (var n of [0, 1, 31, 32, 33, 64, 65, 96, 97, 129, 202]) for (var k = 0; k < (n % 32 === 1 ? 5 : 4); k++) {
  var t = '[' + Array.from({ length: n }, function (_, i) { return item(i, k); }).join(',') + ']', v = JSON.parse(t);
  out.push(v.length === n && JSON.stringify(v) === t && JSON.stringify(JSON.parse('{"p":"q","r":' + t + ',"s":[7,' + t + ']}')) === '{"p":"q","r":' + t + ',"s":[7,' + t + ']}');
}
print(out.length, out.every(Boolean));
var d = 40, s = '1'; for (var i = 0; i < d; i++) s = '["a' + i + '","b' + i + '",' + s + ',"c' + i + '"]'; print(JSON.stringify(JSON.parse(s)) === s);
s = '1'; for (var i = 0; i < d; i++) s = '{"x":"a' + i + '","y":"b' + i + '","0":' + i + ',"z":' + s + ',"w":"c' + i + '"}'; print(JSON.stringify(JSON.parse(s)) === s.replace(/"x":"a(\d+)","y":"b\d+","0":\d+/g, function (_, i) { return '"0":' + i + ',"x":"a' + i + '","y":"b' + i + '"'; }));
"##,
        &["49 true", "true", "true"],
        997,
    );
}

/// Arrays whose values go over the ends of the cells of the stack (a new cell comes with value 65, 97,
/// 129, ... 353, 417, 481, ... 3,937, 4,449): alone, and as the first values of an array with short
/// arrays and an object after them, compared with the values that a loop makes. The kinds: int32,
/// doubles, strings, some arrays and objects, all mixed.
#[test]
fn arrays_across_the_ends_of_the_cells() {
    check(
        r##"
function val(i, k) { switch (k) { case 0: return i; case 1: return i + 0.5; case 2: return 's' + i; case 3: return i % 3 ? i : i % 2 ? [i] : { a: i }; default: return [i, -i - 0.25, 't' + i, null, true, [i, 'u'], { b: 'v' + i, c: [] }][i % 7]; } }
function make(n, k) { var a = []; for (var i = 0; i < n; i++) a.push(val(i, k)); return a; }
function same(a, b) {
  if (typeof a !== 'object' || a === null || b === null) return a === b;
  var x = Object.keys(a), y = Object.keys(b);
  if (Array.isArray(a) !== Array.isArray(b) || a.length !== b.length || x.length !== y.length) return false;
  for (var i = 0; i < x.length; i++) if (x[i] !== y[i] || !same(a[x[i]], b[y[i]])) return false;
  return true;
}
function starts(v, n, k) { for (var i = 0; i < n; i++) if (!same(v[i], val(i, k))) return false; return true; }
function flat(n, k) { var v = JSON.parse(JSON.stringify(make(n, k))); return v.length === n && starts(v, n, k); }
function nested(n, k) {
  var rest = [{ x: make(33, k), y: [make(65, 4), make(n % 200, k)] }, 'end'], v;
  for (var m = 40; m <= 100; m += 12) { rest.push(make(m, (k + m) % 5)); if (m % 5) rest.push(m); }
  v = JSON.parse(JSON.stringify(make(n, k).concat(rest)));
  return v.length === n + rest.length && starts(v, n, k) && same(v.slice(n), rest);
}
var out = [], n, k;
for (n of [31, 32, 33, 63, 64, 65, 95, 96, 97, 127, 128, 129, 192, 193, 224, 225, 352, 353]) { for (k = 0; k < 5; k++) out.push(flat(n, k)); out.push(nested(n, n % 5), nested(n, (n + 2) % 5)); }
for (n of [1152, 1153, 3936, 3937, 4000, 4200, 4449]) out.push(flat(n, n % 5), nested(n, (n + 1) % 5));
print(out.length, out.every(Boolean), flat(100000, 4));
"##,
        &["140 true true"],
        30011,
    );
}

/// An array gets one elements cell of its final size and kind (int32, double, any): -0, doubles and
/// int32 mixed, a double among strings; then a push, a hole, a store of another kind, a sort and a
/// length change, on two arrays of one text, as for an array made one element at a time.
#[test]
fn arrays_have_the_kind_of_their_elements() {
    check(
        r##"
var ts = ['[]', '[0]', '[-0]', '[1,2,3]', '[1,-0,3]', '[1,2.5,3]', '[2147483647,2147483648]', '[1.5,"a",2]', '[1,null]', '["a",1.5]', '[[],1]', '[true,1.5,-0]', '[1e400,1]'];
for (var i = 0; i < ts.length; i++) {
  var a = JSON.parse(ts[i]), b = JSON.parse(ts[i]), c = JSON.parse(ts[i]), d = JSON.parse(ts[i]), out = [show(a), a.length];
  a.push(7); a.push(1.25); out.push(show(a)); b.push('s'); b[b.length + 2] = -0; out.push(b.length, (b.length - 2) in b, Object.is(b[b.length - 1], -0));
  c[0] = { x: 1 }; c.reverse(); out.push(show(c)); d.length = 1; d.sort(); out.push(show(d.concat([1])), Object.keys(d).join());
  print(out.join(' '));
}
"##,
        &[
            "[] 0 [7,1.25] 4 false true [{\"x\":1}] [,1] ",
            "[0] 1 [0,7,1.25] 5 false true [{\"x\":1}] [0,1] 0",
            "[-0] 1 [-0,7,1.25] 5 false true [{\"x\":1}] [-0,1] 0",
            "[1,2,3] 3 [1,2,3,7,1.25] 7 false true [3,2,{\"x\":1}] [1,1] 0",
            "[1,-0,3] 3 [1,-0,3,7,1.25] 7 false true [3,-0,{\"x\":1}] [1,1] 0",
            "[1,2.5,3] 3 [1,2.5,3,7,1.25] 7 false true [3,2.5,{\"x\":1}] [1,1] 0",
            "[2147483647,2147483648] 2 [2147483647,2147483648,7,1.25] 6 false true [2147483648,{\"x\":1}] [2147483647,1] 0",
            "[1.5,\"a\",2] 3 [1.5,\"a\",2,7,1.25] 7 false true [2,\"a\",{\"x\":1}] [1.5,1] 0",
            "[1,null] 2 [1,null,7,1.25] 6 false true [null,{\"x\":1}] [1,1] 0",
            "[\"a\",1.5] 2 [\"a\",1.5,7,1.25] 6 false true [1.5,{\"x\":1}] [\"a\",1] 0",
            "[[],1] 2 [[],1,7,1.25] 6 false true [1,{\"x\":1}] [[],1] 0",
            "[true,1.5,-0] 3 [true,1.5,-0,7,1.25] 7 false true [-0,1.5,{\"x\":1}] [true,1] 0",
            "[Infinity,1] 2 [Infinity,1,7,1.25] 6 false true [1,{\"x\":1}] [Infinity,1] 0",
        ],
        1,
    );
}

/// Objects of one place in the text share a shape and nothing else: a store of another
/// representation, a new property, a delete, a freeze, an accessor, a prototype change in one
/// leaves the others and the next parse as they are.
#[test]
fn objects_of_one_text_are_their_own() {
    check(
        r##"
var t = '[{"id":1,"v":1,"s":"x","o":{"p":1}},{"id":2,"v":2,"s":"y","o":{"p":2}},{"id":3,"v":2.5,"s":null,"o":{"p":"q"}}]';
var a = JSON.parse(t); a[0].v = 1.5; a[0].o.p = { deep: 1 }; a[1].extra = 'e'; delete a[1].v; a[1].v = 'again'; Object.freeze(a[2]); a[2].v = 0; print(show(a));
var b = JSON.parse(t); print(show(b)); Object.defineProperty(b[0], 'v', { get: function () { return 'got'; }, enumerable: true }); Object.setPrototypeOf(b[1], { inherited: 1 }); print(b[0].v, b[1].inherited, b[2].inherited, Object.isFrozen(b[2]));
var c = JSON.parse(t); print(show(c), c[0].v + c[1].v + c[2].v);
for (var i = 0; i < 6; i++) { var e = JSON.parse('{"n":' + [1, 1.5, '"s"', 'null', '[1]', '-0'][i] + ',"m":[{"n":' + ['"s"', 1, 2.5, 'true', '{}', 'null'][i] + '}]}'); e.n = i; print(show(e)); }
Object.defineProperty(Object.prototype, 'id', { set: function () { print('setter ran'); }, get: function () { return 'inherited'; }, configurable: true }); print(show(JSON.parse(t)[1]), JSON.parse('{}').id); delete Object.prototype.id;
"##,
        &[
            "[{\"id\":1,\"v\":1.5,\"s\":\"x\",\"o\":{\"p\":{\"deep\":1}}},{\"id\":2,\"s\":\"y\",\"o\":{\"p\":2},\"extra\":\"e\",\"v\":\"again\"},{\"id\"!:3,\"v\"!:2.5,\"s\"!:null,\"o\"!:{\"p\":\"q\"}}]",
            "[{\"id\":1,\"v\":1,\"s\":\"x\",\"o\":{\"p\":1}},{\"id\":2,\"v\":2,\"s\":\"y\",\"o\":{\"p\":2}},{\"id\":3,\"v\":2.5,\"s\":null,\"o\":{\"p\":\"q\"}}]",
            "got 1 undefined false",
            "[{\"id\":1,\"v\":1,\"s\":\"x\",\"o\":{\"p\":1}},{\"id\":2,\"v\":2,\"s\":\"y\",\"o\":{\"p\":2}},{\"id\":3,\"v\":2.5,\"s\":null,\"o\":{\"p\":\"q\"}}] 5.5",
            "{\"n\":0,\"m\":[{\"n\":\"s\"}]}",
            "{\"n\":1,\"m\":[{\"n\":1}]}",
            "{\"n\":2,\"m\":[{\"n\":2.5}]}",
            "{\"n\":3,\"m\":[{\"n\":true}]}",
            "{\"n\":4,\"m\":[{\"n\":{}}]}",
            "{\"n\":5,\"m\":[{\"n\":null}]}",
            "{\"id\":2,\"v\":2,\"s\":\"y\",\"o\":{\"p\":2}} inherited",
        ],
        1,
    );
}

/// The table of the last strings: texts of 0 to 300 units, each one many times, with strings of
/// equal ends and another middle, more strings than places, equal texts as key and value, one-byte
/// and two-byte texts in turn. Each string has its own text.
#[test]
fn strings_of_the_text_and_strings_kept() {
    check(
        r##"
var mids = 'abcdefgh'.split(''), bad = 0, n = 0;
for (var len of [0, 1, 2, 3, 7, 8, 9, 15, 16, 17, 18, 24, 25, 33, 100, 255, 256, 257, 300]) {
  var ss = mids.map(function (m) { return len < 3 ? (m + 'zz').slice(0, len) : 'h'.repeat((len - 1) >> 1) + m + 't'.repeat(len - 1 - ((len - 1) >> 1)); });
  for (var r = 0; r < 3; r++) { var t = JSON.stringify(ss.concat(ss)), v = JSON.parse(r === 1 ? t.replace(']', ',"\u4e2d"]') : t); for (var i = 0; i < 16; i++) { n++; if (v[i] !== ss[i % 8] || v[i].length !== len) bad++; } }
}
print(n, bad);
var all = Array.from({ length: 900 }, function (_, i) { return 'string ' + i % 700; }); print(JSON.parse(JSON.stringify(all)).join() === all.join(), JSON.parse(JSON.stringify(all.slice(0, 300).concat(all.slice(0, 300)))).join() === all.slice(0, 300).concat(all.slice(0, 300)).join());
var m = JSON.parse('[{"key1":"key1","key2":"key1"},{"key1":"key2","key2":"key2"}]'); print(show(m), m[0].key1 === Object.keys(m[0])[0], m[0][m[1].key1]);
print(show(JSON.parse('["\u00e9\u00e9","\u00e9\u00e9","\\u00e9\u00e9","\u4e2d","\u4e2d","-N","ab"]')), show(JSON.parse('["\u00e9\u00e9","-N","ab","\\u4e2d"]')));
"##,
        &[
            "912 0",
            "true true",
            "[{\"key1\":\"key1\",\"key2\":\"key1\"},{\"key1\":\"key2\",\"key2\":\"key2\"}] true key1",
            "[\"\\e9;\\e9;\",\"\\e9;\\e9;\",\"\\e9;\\e9;\",\"\\4e2d;\",\"\\4e2d;\",\"-N\",\"ab\"] [\"\\e9;\\e9;\",\"-N\",\"ab\",\"\\4e2d;\"]",
        ],
        53,
    );
}

/// Long strings and long keys that only the compare of all units tells apart: the first 8, the last 8
/// and the 8 units in the middle, which the parser looks at first, are equal.
#[test]
fn long_texts_that_differ_between_the_parts_compared_first() {
    check(
        r##"
var bad = 0, n = 0;
for (var len of [17, 25, 26, 40, 41, 64, 200, 256]) {
  var words = ['w'.repeat(len)];
  for (var at = 8; at < len - 8; at += len > 64 ? 7 : 1) words.push('w'.repeat(at) + '-' + 'w'.repeat(len - at - 1));
  var list = []; for (var r = 0; r < 40 / words.length + 2; r++) for (var w of words) list.push(w, w);
  for (var end of ['', ',"\u4e2d"']) {
    var v = JSON.parse(JSON.stringify(list).replace(']', end + ']'));
    for (var i = 0; i < list.length; i++) { n++; if (v[i] !== list[i]) bad++; }
    var o = JSON.parse('[' + list.map(function (w, i) { return '{"' + w + '":' + i + ',"z":0}'; }).join() + end + ']');
    for (var i = 0; i < list.length; i++) { n++; if (o[i][list[i]] !== i || Object.keys(o[i]).join() !== list[i] + ',z') bad++; }
  }
}
print(n, bad);
"##,
        &["6216 0"],
        211,
    );
}

/// A string that ends a scan (a new one, one with an escape, one with an error) at each depth, also where the
/// containers have no place in the parse: the scan names the start of the string and goes on behind it.
#[test]
fn strings_at_each_depth() {
    check(
        r##"
var bad = 0, n = 0;
for (var depth of [0, 1, 3, 4, 5, 6, 9, 40]) for (var p of [['new' + depth], ['a\\n' + depth, 'a\n' + depth], ['\\u4e2d', '\u4e2d'], ['\u00e9' + depth], ['long '.repeat(60)], [''], ['x']]) {
  var s = '"' + p[0] + '"', want = p[p.length - 1], t = '['.repeat(depth) + '{"k":' + s + ',"l":[' + s + ',1,' + s + ']}' + ']'.repeat(depth), v = JSON.parse(t); n++;
  for (var i = 0; i < depth; i++) v = v[0];
  if (v.k !== want || v.l.length !== 3 || v.l[0] !== want || v.l[1] !== 1 || v.l[2] !== want) bad++;
  var cut = t.slice(0, t.indexOf(s) + s.length - 1); try { JSON.parse(cut); bad++; } catch (e) { if (!(e instanceof SyntaxError)) bad++; }
}
print(n, bad);
"##,
        &["56 0"],
        7,
    );
}
