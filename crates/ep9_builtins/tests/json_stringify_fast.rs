//! JSON.stringify, the fast paths (routes JSON-STRINGIFY-FAST, JSON-KEY-FAST, JSON-NUM-DIRECT:
//! `src/json/stringify.rs` and ep9_vm `abi/json.rs`): every script runs with the human fast
//! paths on and off, with and without GC stress, and the 4 runs must give the same lines.
//!
//! ```text
//! fixed cases    the cases of ep9_cli tests/e2e/json/stringify_shapes.js (one script each) and
//!                their lines in its .out file, which are node's (the e2e test checks it); then
//!                EXTRA: a second realm, the error messages, objects with many keys
//! random values  the generator of ep9_cli tests/e2e/json/stringify_random.js with more seeds:
//!                the runs with the fast paths on and off must agree; a difference prints the
//!                seed, the call and both texts
//! ```
//!
//! A case can name the fast paths that its run must take (the FASTDIFF hit counters): they
//! count with the fast paths on, and no `json-*` row counts with them off. Each run has its own
//! thread and a time limit, so a loop that does not end is a failure with a name.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, HostFn, Isolate, IsolateConfig, JsResult, Local};

/// The fixed cases and node's lines.
const SHAPES: &str = include_str!("../../ep9_cli/tests/e2e/json/stringify_shapes.js");
const SHAPES_OUT: &str = include_str!("../../ep9_cli/tests/e2e/json/stringify_shapes.out");
/// The generator of random values (the text above its RUNS line).
const RANDOM: &str = include_str!("../../ep9_cli/tests/e2e/json/stringify_random.js");

/// One script and the lines that each of its runs must print.
struct Case {
    name: String,
    src: String,
    want: Vec<String>,
    /// The FASTDIFF rows that a run with the fast paths on and no GC stress must hit.
    hits: Vec<String>,
    /// Whether the script also runs under GC stress.
    stress: bool,
    /// Whether the rows of `hits` must count under GC stress too.
    stress_hits: bool,
}

/// A case that node does not run as a file: (name, script, lines, hits, GC stress, hits under
/// GC stress). The lines are node v24.22.2's (a second realm: a `node:vm` context; a message:
/// its first line).
type Extra = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    bool,
    bool,
);

/// The last three have node v24.22.1's lines.
const EXTRA: &[Extra] = &[
    (
        "objects and arrays of a second realm",
        r#"
var g = createRealm();
function make(i) { var o = new g.Object(), b = new g.Array(); b[0] = i; o.a = i; o.b = b; o['q"q'] = i / 2; return o; }
var v = many(make), w = many(function (i) { return { a: i, b: [i], 'q"q': i / 2 }; });
print(j(v) === j(w), j(v[3]));
g.Object.prototype.toJSON = function (k) { return 'other ' + k; };
print(j(v), j(w[2]), j([v[1], w[1]]));
delete g.Object.prototype.toJSON;
Object.prototype.toJSON = function (k) { return 'mine ' + k; };
print(j({ v: v }), j(w));
delete Object.prototype.toJSON;
g.Array.prototype.toJSON = function () { return 'array'; };
print(j([v[3], w[3]]), j(make(1)));
delete g.Array.prototype.toJSON;
print(g.JSON.stringify(v) === j(v), g.JSON.stringify(w) === j(w));
"#,
        &[
            r#"true {"a":3,"b":[3],"q\"q":1.5}"#,
            r#"["other 0","other 1","other 2","other 3"] {"a":2,"b":[2],"q\"q":1} ["other 0",{"a":1,"b":[1],"q\"q":0.5}]"#,
            r#""mine " "mine ""#,
            r#"[{"a":3,"b":"array","q\"q":1.5},{"a":3,"b":[3],"q\"q":1.5}] {"a":1,"b":"array","q\"q":0.5}"#,
            "true true",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        true,
        false,
    ),
    (
        // JSON.parse keeps its keys and shapes for the next text (ep9_vm `abi/json_object.rs`): a
        // text of another realm must not take them.
        "one text parsed by two realms in turn",
        r#"
var g = createRealm(), t = '{"a":1,"b":[{"a":2},{"a":"x"}],"c":{}}', out = [];
for (var i = 0; i < 6; i++) {
  var r = i % 2 ? g : globalThis, v = r.JSON.parse(t), P = Object.getPrototypeOf;
  out.push(P(v) === r.Object.prototype, P(v.b) === r.Array.prototype, P(v.b[1]) === r.Object.prototype, P(v.c) === r.Object.prototype, j(v) === t);
}
print(out.length, out.every(Boolean));
"#,
        &["30 true"],
        &["json-parse"],
        true,
        true,
    ),
    (
        "the messages of the errors",
        r#"
function m(f) { try { return JSON.stringify(f()); } catch (e) { return e.name + ': ' + e.message; } }
print(m(function () { return many(function (i) { return { i: i, b: i === 3 ? 1n : 1 }; }); }));
print(m(function () { return Object(1n); }));
print(m(function () { var v = many(function (i) { return { i: i, o: null }; }); v[3].o = v; return v; }));
print(m(function () { var a = []; a[0] = { a: a }; return a; }));
"#,
        &[
            "TypeError: Do not know how to serialize a BigInt",
            "TypeError: Do not know how to serialize a BigInt",
            "TypeError: Converting circular structure to JSON",
            "TypeError: Converting circular structure to JSON",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        true,
        false,
    ),
    (
        "objects with many keys, long keys and many shapes",
        r#"
function wide(n, len) { return many(function (i) { var o = {}; for (var k = 0; k < n; k++) o['k'.repeat(len) + k] = i + k; return o; }); }
[[40, 1], [256, 1], [257, 1], [300, 1], [80, 100], [90, 100], [2, 9000]].forEach(function (w) { var s = JSON.stringify(wide(w[0], w[1])); print(s.length, JSON.stringify(JSON.parse(s)) === s); });
var v = [];
for (var i = 0; i < 450; i++) { var o = { a: i }; o['s' + i] = 1; v.push(o, { ...o }); }
var s = JSON.stringify(v), t = JSON.stringify(v); print(s.length, s === t, JSON.stringify(JSON.parse(s)) === s);
"#,
        &[
            "1375 true",
            "10405 true",
            "10449 true",
            "12341 true",
            "34495 true",
            "38815 true",
            "72057 true",
            "16661 true true",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        false,
        false,
    ),
    (
        // No allocation between two objects of the walk, so a fact of a shape that lives until
        // the next collection is used under GC stress too.
        "one shape with no allocation in the walk",
        r#"
var v = []; for (var i = 0; i < 8; i++) v.push({ id: i, on: i % 2 === 0, 'q"q': null, n: -i });
print(j(v)); print(j(v));
"#,
        &[
            r#"[{"id":0,"on":true,"q\"q":null,"n":0},{"id":1,"on":false,"q\"q":null,"n":-1},{"id":2,"on":true,"q\"q":null,"n":-2},{"id":3,"on":false,"q\"q":null,"n":-3},{"id":4,"on":true,"q\"q":null,"n":-4},{"id":5,"on":false,"q\"q":null,"n":-5},{"id":6,"on":true,"q\"q":null,"n":-6},{"id":7,"on":false,"q\"q":null,"n":-7}]"#,
            r#"[{"id":0,"on":true,"q\"q":null,"n":0},{"id":1,"on":false,"q\"q":null,"n":-1},{"id":2,"on":true,"q\"q":null,"n":-2},{"id":3,"on":false,"q\"q":null,"n":-3},{"id":4,"on":true,"q\"q":null,"n":-4},{"id":5,"on":false,"q\"q":null,"n":-5},{"id":6,"on":true,"q\"q":null,"n":-6},{"id":7,"on":false,"q\"q":null,"n":-7}]"#,
        ],
        &[
            "json-members",
            "json-number",
            "json-key-text",
            "json-no-tojson",
        ],
        true,
        true,
    ),
    (
        // The stack of the cycle check (32 objects on the native stack, the others in a list): a value
        // nested 1 to 70 deep in objects and arrays gives its text, a cycle back to any level is the
        // TypeError, the same object twice side by side is none, and a stringify inside toJSON has its own
        // stack.
        "cycles and depths around the near stack",
        r##"
function nest(n, v) { for (var i = 0; i < n; i++) v = i % 3 ? { k: v, i: i } : [i, v]; return v; }
var out = [];
for (var n of [1, 30, 31, 32, 33, 34, 63, 64, 65, 70]) { var v = nest(n, 'x'), s = JSON.stringify(v), p = JSON.stringify(v, null, 1); out.push(s.length, p.length, JSON.stringify(JSON.parse(p)) === s); }
print(out.join());
var bad = 0, seen = 0;
for (var n of [1, 5, 31, 32, 33, 34, 50]) for (var to = 0; to <= n; to += n > 5 ? 3 : 1) {
  var leaf = { k: 1 }, v = nest(n, leaf), x = v; for (var i = 0; i < to; i++) x = Array.isArray(x) ? x[1] : x.k; leaf.back = x;
  for (var g of [undefined, 1]) { seen++; try { JSON.stringify(v, null, g); bad++; } catch (e) { if (!(e instanceof TypeError)) bad++; } }
}
print(seen, bad);
var same = { a: 1 }; print(JSON.stringify([same, same, { x: same, y: [same] }]), JSON.stringify(nest(40, [same, same])).length);
var inner = nest(35, 'in'), outer = nest(33, { toJSON: function () { return JSON.stringify(inner) + JSON.stringify(outer2); } }), outer2 = nest(33, 2); print(JSON.stringify(outer).length, JSON.stringify(outer) === JSON.stringify(outer));
"##,
        &[
            "7,12,true,303,1798,true,308,1898,true,321,2011,true,334,2127,true,339,2236,true,644,6902,true,649,7101,true,662,7313,true,711,8398,true",
            "142 0",
            "[{\"a\":1},{\"a\":1},{\"x\":{\"a\":1},\"y\":[{\"a\":1}]}] 415",
            "1200 true",
        ],
        &["json-members", "json-no-tojson"],
        false,
        false,
    ),
    (
        // The members and elements with a primitive value go into the text in one step; each other value
        // takes the spec steps between them, with what its user code changes seen by the later ones:
        // getters and toJSON that delete, add and change members and elements, undefined, functions,
        // symbols, wrappers, holes, inherited elements, long strings, ropes and slices, a BigInt.
        "members and elements written in one step",
        r##"
function make(i) { return { a: i, u: undefined, b: 'b' + i, f: function () {}, c: null, s: Symbol('x'), d: i % 2 === 0, e: i / 4, n: NaN, z: -0, w: new Number(i), t: { toJSON: function (k) { return k + i; } }, l: [i, undefined, 'x', [], {}], y: 1e21 }; }
for (var i = 0; i < 4; i++) print(JSON.stringify(make(i)));
for (var i = 0; i < 3; i++) print(JSON.stringify({ u: undefined, a: 1 }), JSON.stringify({ u: undefined }), JSON.stringify({ a: 1, u: undefined }), JSON.stringify([undefined, 1, function () {}, Symbol()]));
for (var i = 0; i < 3; i++) { var o = { a: 1, get g() { delete this.b; this.c = 'late'; this.x = 'new'; return 'G'; }, b: 2, c: 3, d: 4 }; print(JSON.stringify(o), JSON.stringify(o)); }
for (var i = 0; i < 3; i++) { var a = [1, { toJSON: function () { a.length = 3; a[2] = 'changed'; a.push('ignored?'); return 'T'; } }, 3, 4, 5, 6]; print(JSON.stringify(a), a.length); }
for (var i = 0; i < 3; i++) { var a = [1, { toJSON: function () { a[2] = 1.5; a[3] = 'q'; return 0; } }, 3, 4]; print(JSON.stringify(a)); }
Array.prototype[1] = 'inherited'; print(JSON.stringify([1, , 3]), JSON.stringify([1.5, , 3.5])); delete Array.prototype[1]; print(JSON.stringify([1, , 3]), JSON.stringify(new Array(3)));
var out = []; for (var n of [0, 1, 1022, 1023, 1024, 1025, 1026, 5000]) { var s = 'a'.repeat(n); out.push(JSON.stringify([s, { k: s }, s + '"']).length, JSON.stringify({ k: s, l: ('zz' + s).slice(2), r: s + 'tail' + n, q: ('"' + s).slice(0, 5) }).length); } print(out.join());
var rope = 'left part of it ' + make(1).b, r2 = rope + rope; print(JSON.stringify({ r: rope + r2, s: r2.slice(5, 40), u: '\u4e2d' + rope, v: '\ud800', w: 1 }), JSON.stringify(['\u4e2d', 1, 'a', '\u00e9', true, null, 2.5]));
for (var v of [{ a: 1, b: 10n }, [1, 10n], [{ a: 1 }, { a: 10n }]]) try { print(JSON.stringify(v)); } catch (e) { print(e.name); }
BigInt.prototype.toJSON = function () { return 'big' + this; }; print(JSON.stringify([1n, { a: 2n }])); delete BigInt.prototype.toJSON;
String.prototype.toJSON = function () { return 'never'; }; Number.prototype.toJSON = function () { return 'never'; }; print(JSON.stringify(['s', 1, 1.5, { s: 's', n: 1 }])); delete String.prototype.toJSON; delete Number.prototype.toJSON;
"##,
        &[
            "{\"a\":0,\"b\":\"b0\",\"c\":null,\"d\":true,\"e\":0,\"n\":null,\"z\":0,\"w\":0,\"t\":\"t0\",\"l\":[0,null,\"x\",[],{}],\"y\":1e+21}",
            "{\"a\":1,\"b\":\"b1\",\"c\":null,\"d\":false,\"e\":0.25,\"n\":null,\"z\":0,\"w\":1,\"t\":\"t1\",\"l\":[1,null,\"x\",[],{}],\"y\":1e+21}",
            "{\"a\":2,\"b\":\"b2\",\"c\":null,\"d\":true,\"e\":0.5,\"n\":null,\"z\":0,\"w\":2,\"t\":\"t2\",\"l\":[2,null,\"x\",[],{}],\"y\":1e+21}",
            "{\"a\":3,\"b\":\"b3\",\"c\":null,\"d\":false,\"e\":0.75,\"n\":null,\"z\":0,\"w\":3,\"t\":\"t3\",\"l\":[3,null,\"x\",[],{}],\"y\":1e+21}",
            "{\"a\":1} {} {\"a\":1} [null,1,null,null]",
            "{\"a\":1} {} {\"a\":1} [null,1,null,null]",
            "{\"a\":1} {} {\"a\":1} [null,1,null,null]",
            "{\"a\":1,\"g\":\"G\",\"c\":\"late\",\"d\":4} {\"a\":1,\"g\":\"G\",\"c\":\"late\",\"d\":4,\"x\":\"new\"}",
            "{\"a\":1,\"g\":\"G\",\"c\":\"late\",\"d\":4} {\"a\":1,\"g\":\"G\",\"c\":\"late\",\"d\":4,\"x\":\"new\"}",
            "{\"a\":1,\"g\":\"G\",\"c\":\"late\",\"d\":4} {\"a\":1,\"g\":\"G\",\"c\":\"late\",\"d\":4,\"x\":\"new\"}",
            "[1,\"T\",\"changed\",\"ignored?\",null,null] 4",
            "[1,\"T\",\"changed\",\"ignored?\",null,null] 4",
            "[1,\"T\",\"changed\",\"ignored?\",null,null] 4",
            "[1,0,1.5,\"q\"]",
            "[1,0,1.5,\"q\"]",
            "[1,0,1.5,\"q\"]",
            "[1,\"inherited\",3] [1.5,\"inherited\",3.5]",
            "[1,null,3] [null,null,null]",
            "18,36,21,40,3084,3109,3087,3112,3090,3115,3093,3118,3096,3121,15018,15043",
            "{\"r\":\"left part of it b1left part of it b1left part of it b1\",\"s\":\"part of it b1left part of it b1\",\"u\":\"\u{4e2d}left part of it b1\",\"v\":\"\\ud800\",\"w\":1} [\"\u{4e2d}\",1,\"a\",\"\u{e9}\",true,null,2.5]",
            "TypeError",
            "TypeError",
            "TypeError",
            "[\"big1\",{\"a\":\"big2\"}]",
            "[\"s\",1,1.5,{\"s\":\"s\",\"n\":1}]",
        ],
        &[
            "json-members",
            "json-quote",
            "json-number",
            "json-no-tojson",
        ],
        true,
        false,
    ),
    (
        // The buffer of a text stays for the next one: a long text then short ones, a stringify inside
        // toJSON, a getter and a replacer (each has its own buffer), a throw in the middle, a two-byte
        // text, an undefined result, in turn. No text has a unit of another one.
        "the text buffer of the last call",
        r##"
var big = []; for (var i = 0; i < 3000; i++) big.push({ i: i, s: 'text ' + i }); var want = null, out = [];
for (var i = 0; i < 6; i++) {
  var s = JSON.stringify(big); if (want === null) want = s; out.push(s === want, JSON.stringify(1), JSON.stringify('a'), JSON.stringify({}), JSON.stringify(undefined), JSON.stringify([]));
  out.push(JSON.stringify({ a: 'x', t: { toJSON: function () { return JSON.stringify({ inner: [1, 2, { toJSON: function () { return JSON.stringify('deep'); } }] }); } }, b: 'y' }));
  try { JSON.stringify([1, 2, { get x() { throw 'S'; } }]); } catch (e) { out.push(e); }
  out.push(JSON.stringify({ u: '\u4e2d', v: 1 }), JSON.stringify([1, 'z'], function (k, v) { return k === '1' ? JSON.stringify(['r', v]) : v; }), JSON.stringify(big.slice(0, 2), null, 1).length);
}
print(want.length, want.slice(0, 60)); for (var i = 0; i < 6; i++) print(out.slice(i * 11, i * 11 + 11).join(' '));
"##,
        &[
            "78781 [{\"i\":0,\"s\":\"text 0\"},{\"i\":1,\"s\":\"text 1\"},{\"i\":2,\"s\":\"text ",
            "true 1 \"a\" {}  [] {\"a\":\"x\",\"t\":\"{\\\"inner\\\":[1,2,\\\"\\\\\\\"deep\\\\\\\"\\\"]}\",\"b\":\"y\"} S {\"u\":\"\u{4e2d}\",\"v\":1} [1,\"[\\\"r\\\",\\\"z\\\"]\"] 68",
            "true 1 \"a\" {}  [] {\"a\":\"x\",\"t\":\"{\\\"inner\\\":[1,2,\\\"\\\\\\\"deep\\\\\\\"\\\"]}\",\"b\":\"y\"} S {\"u\":\"\u{4e2d}\",\"v\":1} [1,\"[\\\"r\\\",\\\"z\\\"]\"] 68",
            "true 1 \"a\" {}  [] {\"a\":\"x\",\"t\":\"{\\\"inner\\\":[1,2,\\\"\\\\\\\"deep\\\\\\\"\\\"]}\",\"b\":\"y\"} S {\"u\":\"\u{4e2d}\",\"v\":1} [1,\"[\\\"r\\\",\\\"z\\\"]\"] 68",
            "true 1 \"a\" {}  [] {\"a\":\"x\",\"t\":\"{\\\"inner\\\":[1,2,\\\"\\\\\\\"deep\\\\\\\"\\\"]}\",\"b\":\"y\"} S {\"u\":\"\u{4e2d}\",\"v\":1} [1,\"[\\\"r\\\",\\\"z\\\"]\"] 68",
            "true 1 \"a\" {}  [] {\"a\":\"x\",\"t\":\"{\\\"inner\\\":[1,2,\\\"\\\\\\\"deep\\\\\\\"\\\"]}\",\"b\":\"y\"} S {\"u\":\"\u{4e2d}\",\"v\":1} [1,\"[\\\"r\\\",\\\"z\\\"]\"] 68",
            "true 1 \"a\" {}  [] {\"a\":\"x\",\"t\":\"{\\\"inner\\\":[1,2,\\\"\\\\\\\"deep\\\\\\\"\\\"]}\",\"b\":\"y\"} S {\"u\":\"\u{4e2d}\",\"v\":1} [1,\"[\\\"r\\\",\\\"z\\\"]\"] 68",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        true,
        false,
    ),
    (
        // ReplacerFunction uses the shape-member snapshot (`json_shape_members`): mutations,
        // deletions, getter redefinitions, non-enumerable redefinitions, symbol keys, arrays with
        // holes/proxies, and same-object vs replacement-object returns must agree with spec steps.
        "replacer function with shape snapshot and mutations",
        r##"
for (var i = 0; i < 3; i++) {
  var o = { a: 1, b: 2, c: 3, d: 4 };
  print(JSON.stringify(o, function (k, v) {
    if (k === 'a') { delete this.b; this.c = 30; this.e = 5; }
    if (k === 'd') return undefined;
    return typeof v === 'number' ? v * 2 : v;
  }));
}
var gHits = 0;
for (var i = 0; i < 3; i++) {
  var o2 = { a: 1, b: 2, c: 3 };
  print(JSON.stringify(o2, function (k, v) {
    if (k === 'a') {
      Object.defineProperty(this, 'b', { get: function () { gHits++; return 77; }, enumerable: true, configurable: true });
      Object.defineProperty(this, 'c', { value: 88, enumerable: false, configurable: true });
    }
    return v;
  }));
}
print(gHits);
var sym = Symbol('hidden');
var o3 = { a: 1, b: { nested: 2 }, c: { keep: 3 }, [sym]: 9 };
Object.defineProperty(o3, 'ne', { value: 10, enumerable: false });
print(JSON.stringify(o3, function (k, v) {
  if (k === 'b') return new Number(42);
  return v;
}));
print(JSON.stringify([1, , 3], function (k, v) { return k === '1' ? 'hole' : v; }));
"##,
        &[
            "{\"a\":2,\"c\":60}",
            "{\"a\":2,\"c\":60}",
            "{\"a\":2,\"c\":60}",
            "{\"a\":1,\"b\":77,\"c\":88}",
            "{\"a\":1,\"b\":77,\"c\":88}",
            "{\"a\":1,\"b\":77,\"c\":88}",
            "3",
            "{\"a\":1,\"b\":42,\"c\":{\"keep\":3}}",
            "[1,\"hole\",3]",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        true,
        false,
    ),
    (
        "replacer array with >64 KiB ASCII key falls back cleanly without full prequote",
        r##"
var big = 'k'.repeat(70000);
print(JSON.stringify({}, [big]));
var o = { a: 1 };
o[big] = 2;
var s = JSON.stringify(o, ['a', big]);
print(s.length, s.slice(0, 12), s.slice(-6));
"##,
        &["{}", "70012 {\"a\":1,\"kkkk kk\":2}"],
        &[],
        true,
        false,
    ),
];

/// The cases: [`SHAPES`] cut at its `// ==== ` lines, each with the text above the first one
/// and its part of [`SHAPES_OUT`] (cut at the `== ` lines); then [`EXTRA`].
fn cases() -> Vec<Case> {
    let program = SHAPES.replace("\r\n", "\n");
    let mut parts = program.split("\n// ==== ");
    let helpers = parts.next().expect("the helpers");
    let out = format!("\n{}", SHAPES_OUT.replace("\r\n", "\n"));
    let mut lines = out.split("\n== ");
    assert_eq!(lines.next(), Some(""), "the .out file starts with a case");
    let mut all = Vec::new();
    for part in parts {
        let (name, src) = part.split_once('\n').expect("a case has lines");
        let want = lines.next().expect("a part of the .out file per case");
        let hits = match name.split_once('[') {
            Some((_, h)) => h.trim_end().trim_end_matches(']'),
            None => "",
        };
        all.push(Case {
            name: name.to_string(),
            src: format!("{helpers}\n{src}"),
            want: format!("== {}", want.trim_end_matches('\n'))
                .split('\n')
                .map(str::to_string)
                .collect(),
            hits: hits.split_whitespace().map(str::to_string).collect(),
            stress: true,
            stress_hits: false,
        });
    }
    assert!(lines.next().is_none(), "a case per part of the .out file");
    for &(name, src, want, hits, stress, stress_hits) in EXTRA {
        all.push(Case {
            name: name.to_string(),
            src: format!("{helpers}\n{src}"),
            want: want.iter().map(|s| s.to_string()).collect(),
            hits: hits.iter().map(|s| s.to_string()).collect(),
            stress,
            stress_hits,
        });
    }
    all
}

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

/// `createRealm()`: the global object of a new realm.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// What a run gives: the printed lines or the uncaught exception, and the hits of the
/// `json-*` fast paths.
type Run = (Result<Vec<String>, String>, Vec<(&'static str, u64)>);

/// Runs the sloppy script `src` on a fresh isolate with the human fast paths `on` or off and a
/// collection before every `stress`-th allocation (0: none; then the heap verifier), on its own
/// thread with a big stack. Panics with `name` when the run takes too long or panics.
fn run(name: &str, src: &str, on: bool, stress: u32) -> Run {
    let (tx, rx) = mpsc::channel();
    let src = src.to_string();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let unit = ep9_frontend::compile(
                &src,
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
            for (name, n, f) in [
                ("print", 1, print as HostFn),
                ("createRealm", 0, create_realm),
            ] {
                iso.register_host_function(name, n, f);
            }
            let _ = ep9_vm::internals::take_fastdiff_hits();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(unit, "test.js").map(|_| ())
            });
            let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
            let mut hits = ep9_vm::internals::take_fastdiff_hits();
            hits.retain(|(n, _)| n.starts_with("json-"));
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            // The switch is process-wide and keyed by the isolate id: on again.
            let _ = iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            // The receiver is gone after a time-out: nothing to tell then.
            let _ = tx.send((r.map(|_| out).map_err(|e| e.message), hits));
        })
        .expect("a thread");
    let limit = Duration::from_secs(if stress == 0 { 120 } else { 300 });
    match rx.recv_timeout(limit) {
        Ok(r) => r,
        Err(e) => panic!("{name} (fast paths {on}, gc stress {stress}): {e} after {limit:?}"),
    }
}

/// The hits of the row `name` in `hits`; a name that is no row panics.
fn hits_of(hits: &[(&'static str, u64)], name: &str) -> u64 {
    hits.iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("no fast path {name}"))
        .1
}

/// Runs `f` on each item with a few threads; the failures, in item order.
fn each<T: Sync>(items: &[T], f: impl Fn(&T) -> Vec<String> + Sync) -> Vec<String> {
    let (next, failures) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let threads = std::thread::available_parallelism()
        .map_or(2, std::num::NonZero::get)
        .min(8);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some((i, item)) = {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    items.get(i).map(|t| (i, t))
                } {
                    let errors = f(item);
                    let mut all = failures.lock().expect("no panic in a worker");
                    all.extend(errors.into_iter().map(|e| (i, e)));
                }
            });
        }
    });
    let mut all = failures.into_inner().expect("no panic in a worker");
    all.sort();
    all.into_iter().map(|(_, e)| e).collect()
}

/// The GC stress of the tests: a collection before each allocation, in a debug build before
/// each 5th one (a debug collection with the heap verifier is slow).
fn stress_interval() -> u32 {
    if cfg!(debug_assertions) { 5 } else { 1 }
}

/// The first line that differs between `got` and `want`.
fn first_difference(got: &Result<Vec<String>, String>, want: &[String]) -> String {
    let got = match got {
        Ok(v) => v,
        Err(e) => return format!("uncaught {e}"),
    };
    let n = got.iter().zip(want).take_while(|(a, b)| a == b).count();
    format!(
        "line {n} of {} (want {})\n   got {:?}\n  want {:?}",
        got.len(),
        want.len(),
        got.get(n),
        want.get(n)
    )
}

/// Each fixed case gives node's lines in its 4 runs; the fast paths it names ran with the fast
/// paths on, and none ran with them off.
#[test]
fn fixed_cases_give_the_lines_of_node() {
    let cases = cases();
    assert!(cases.len() > 20, "{} cases", cases.len());
    let every = stress_interval();
    let failures = each(&cases, |c| {
        let mut errors = Vec::new();
        for stress in [Some(0), c.stress.then_some(every)].into_iter().flatten() {
            let stress = if c.stress_hits { stress.min(1) } else { stress };
            for on in [true, false] {
                let (got, hits) = run(&c.name, &c.src, on, stress);
                let run = format!("{} (fast paths {on}, gc stress {stress})", c.name);
                if got.as_ref() != Ok(&c.want) {
                    errors.push(format!("{run}: {}", first_difference(&got, &c.want)));
                }
                if on && (stress == 0 || c.stress_hits) {
                    for h in &c.hits {
                        if hits_of(&hits, h) == 0 {
                            errors.push(format!("{run}: no hit of {h}"));
                        }
                    }
                }
                if !on && hits.iter().any(|(_, n)| *n != 0) {
                    errors.push(format!("{run}: hits {hits:?}"));
                }
            }
        }
        errors
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Runs `calls` random calls for each seed with the fast paths on and off: the same lines. A
/// difference runs the first different call again and gives both texts.
fn random(seeds: &[u32], calls: u32, stress: u32) {
    let program = RANDOM.replace("\r\n", "\n");
    let (generator, _) = program
        .split_once("\n// ---- RUNS ----")
        .expect("the RUNS line");
    let total = Mutex::new(Vec::<(&'static str, u64)>::new());
    let failures = each(seeds, |&seed| {
        let name = format!("seed {seed}");
        let go = |on: bool, show: i64| {
            let src = format!("{generator}\nrun({seed}, {calls}, true, {show});");
            run(&name, &src, on, stress)
        };
        let ((on, hits), (off, off_hits)) = (go(true, -1), go(false, -1));
        let mut errors = Vec::new();
        if off_hits.iter().any(|(_, n)| *n != 0) {
            errors.push(format!("{name}: hits with the fast paths off {off_hits:?}"));
        }
        total.lock().expect("no panic").extend(hits);
        match (&on, &off) {
            (Ok(a), Ok(b)) if a == b && a.len() == calls as usize => {}
            (Ok(a), Ok(b)) => {
                let n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
                let text = |on| match go(on, n as i64).0 {
                    Ok(v) => v[n..(n + 4).min(v.len())].join("\n    "),
                    Err(e) => e,
                };
                errors.push(format!(
                    "{name}, call {n}, gc stress {stress}:\n  on\n    {}\n  off\n    {}",
                    text(true),
                    text(false)
                ));
            }
            _ => errors.push(format!("{name}: uncaught: on {on:?}, off {off:?}")),
        }
        errors
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let total = total.into_inner().expect("no panic");
    for row in [
        "json-members",
        "json-number",
        "json-key-text",
        "json-no-tojson",
    ] {
        let n: u64 = total.iter().filter(|(h, _)| *h == row).map(|h| h.1).sum();
        assert!(n > 0, "no random call took {row}");
    }
}

/// `n` seeds: all different and not 0 (xorshift32 stays at 0).
fn seeds(n: u32) -> Vec<u32> {
    (1..=n).map(|i| i.wrapping_mul(0x9E37_79B1)).collect()
}

/// Random values, gaps and replacers: the fast paths on and off agree.
#[test]
fn random_values_agree_with_the_spec_steps() {
    let (n, calls) = if cfg!(debug_assertions) {
        (8, 200)
    } else {
        (64, 400)
    };
    random(&seeds(n), calls, 0);
}

/// The same under GC stress ([`stress_interval`]), with the heap verifier.
#[test]
fn random_values_agree_under_gc_stress() {
    random(&seeds(2), 40, stress_interval());
}
