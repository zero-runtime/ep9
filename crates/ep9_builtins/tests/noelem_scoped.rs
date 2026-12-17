//! E1 NOELEM-SCOPED: after an object with index keys, or a Proxy, became a prototype (the static
//! fuse "no-elements prototypes" popped), `push`, the store of a missing element and the read of
//! a hole still skip the chain walk when the receiver's prototype is this realm's initial
//! `%Array.prototype%` or `%Object.prototype%` and the static fuse "no-elements initial
//! prototypes" is intact (`ep9_vm` `shape::push_walks`, `store_walks`, `read_ends_at`; FASTDIFF
//! rows `noelem-push`, `noelem-store`, `noelem-read`).
//!
//! Each case first makes a Proxy a prototype. It then puts setters, getters, read-only
//! properties and values at index keys of the chain, or changes the chain, so a missed pop or a
//! wrong prototype test gives a wrong line. The lines are node v26.15.0's for the same script
//! (another realm is a node:vm context there). Each case runs with the human fast paths on and
//! off, and with GC stress off and on.

use std::cell::RefCell;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `log(...args)`: ToString of each argument, joined by a space, into `LOG`.
fn log<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    LOG.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// `createRealm()`: a new realm (`Cx::create_realm`); its global object.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// What every case runs first: a Proxy becomes a prototype.
const PROXY: &str = "({ __proto__: new Proxy({}, {}) });\n";

/// One case. `clean`: each of the 3 paths must skip a walk at least once (a FASTDIFF hit).
struct Case {
    name: &'static str,
    clean: bool,
    src: &'static str,
    want: &'static [&'static str],
}

/// The logged lines of a run (or the uncaught exception), then its hits of `noelem-push`,
/// `noelem-store` and `noelem-read`.
type Out = (Result<Vec<String>, String>, [u64; 3]);

/// The hits of the 3 FASTDIFF rows since the last call (the ep9_vm feature `fastdiff-hits` is
/// on in this crate's tests).
fn take_hits() -> [u64; 3] {
    let all = ep9_vm::internals::take_fastdiff_hits();
    ["noelem-push", "noelem-store", "noelem-read"].map(|row| {
        all.iter()
            .find(|(n, _)| *n == row)
            .unwrap_or_else(|| panic!("no FASTDIFF row {row}"))
            .1
    })
}

/// Runs the script `src` on a fresh isolate with the human fast paths `on`. `stress`: a
/// collection before every allocation, then the heap verifier.
fn run_here(src: &str, on: bool, stress: bool) -> Out {
    let unit = ep9_frontend::compile(
        &format!("{PROXY}{src}"),
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .expect("the case compiles");
    let mut iso = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    iso.register_host_function("log", 1, log);
    iso.register_host_function("createRealm", 0, create_realm);
    take_hits();
    let r = iso.with_cx_checkpoint(|cx| {
        cx.set_human_fast_paths(on);
        cx.run_script(unit, "noelem.js").map(|_| ())
    });
    let hits = take_hits();
    let out = LOG.with(|o| core::mem::take(&mut *o.borrow_mut()));
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    // The switch is process-wide, keyed by the isolate id: on again before the drop.
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    })
    .expect("no throw");
    (r.map(|_| out).map_err(|e| e.message), hits)
}

/// [`run_here`] on its own thread (a big stack) with a time guard: 60 s, 300 s under GC stress.
fn run(name: &str, src: &'static str, on: bool, stress: bool) -> Out {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(run_here(src, on, stress));
        })
        .expect("a thread");
    let limit = if stress { 300 } else { 60 };
    match rx.recv_timeout(Duration::from_secs(limit)) {
        Ok(out) => out,
        Err(RecvTimeoutError::Timeout) => panic!("{name}: no answer in {limit} s"),
        Err(RecvTimeoutError::Disconnected) => panic!("{name}: the run panicked (above)"),
    }
}

/// Runs every case in one form and checks its lines and hits.
fn check(on: bool, stress: bool) {
    for c in CASES {
        let what = format!("{} (fast paths {on}, GC stress {stress})", c.name);
        let (out, hits) = run(&what, c.src, on, stress);
        let out = out.unwrap_or_else(|e| panic!("{what}: uncaught {e}"));
        assert_eq!(out, c.want, "{what}");
        if !on {
            assert_eq!(hits, [0; 3], "{what}: hits with the fast paths off");
        } else if c.clean {
            assert!(hits.iter().all(|&h| h > 0), "{what}: hits {hits:?}");
        }
    }
}

#[test]
fn the_cases_print_nodes_lines() {
    check(true, false);
}

#[test]
fn the_cases_print_nodes_lines_with_the_fast_paths_off() {
    check(false, false);
}

#[test]
fn the_cases_print_nodes_lines_under_gc_stress() {
    check(true, true);
}

#[test]
fn the_cases_print_nodes_lines_under_gc_stress_with_the_fast_paths_off() {
    check(false, true);
}

const CASES: &[Case] = &[
    Case {
        name: "no index key on a prototype: push, append, hole fill, plain object, hole read and `in`",
        clean: true,
        src: r##"var a = [], d = [0.5], o = ['x'], h = new Array(6), p = {};
for (var i = 0; i < 12; i++) { a.push(i); d.push(i + 0.25, i); o.push({ k: i }, 'y'); p[i] = i * 2; }
for (var i = 5; i >= 0; i -= 2) h[i] = i;
h[8] = 'far';
log(a.join(), a.length, d.join(), o.length, o[1].k, o[24]);
log(h.join(), h.length, h[0], h[4], h[99], 0 in h, 1 in h, 99 in h);
log(Object.keys(p).join(), p[11], p[12], 12 in p, 11 in p);
var e = Object.preventExtensions([1, , 3]);
e[1] = 5; e[3] = 6; log(e.length, 1 in e);
try { e.push(4); } catch (x) { log(x.name); }
var f = [1]; Object.defineProperty(f, 'length', { writable: false });
f[1] = 2; log(f.length, f[1]);
try { f.push(4); } catch (x) { log(x.name, f.length); }"##,
        want: &[
            "0,1,2,3,4,5,6,7,8,9,10,11 12 0.5,0.25,0,1.25,1,2.25,2,3.25,3,4.25,4,5.25,5,6.25,6,7.25,7,8.25,8,9.25,9,10.25,10,11.25,11 25 0 y",
            ",1,,3,,5,,,far 9 undefined undefined undefined false true false",
            "0,1,2,3,4,5,6,7,8,9,10,11 22 undefined false true",
            "3 false",
            "TypeError",
            "1 undefined",
            "TypeError 1",
        ],
    },
    Case {
        name: "an index setter on Array.prototype",
        clean: false,
        src: r##"var cur;
Object.defineProperty(Array.prototype, 2, { set: function (v) { log('set', v, this === cur); }, configurable: true });
cur = [0, 1]; log(cur.push(7), cur.length, cur.hasOwnProperty(2));
cur = [0, 1]; log(cur.push(7, 8), cur.length, cur.hasOwnProperty(2), cur[3]);
cur = [0, 1]; cur[2] = 8; log(cur.length, cur.hasOwnProperty(2));
cur = [0, 1, , 3]; cur[2] = 9; log(cur.length, cur.hasOwnProperty(2), cur[2]);
cur = [0, 1]; cur[3] = 1; log(cur.length, cur[3]);
var o = { 0: 'a' }; o[2] = 5; log(o[2], o.hasOwnProperty(2));
delete Array.prototype[2];
cur = [0, 1]; cur[2] = 8; log(cur.push(9), cur.join());"##,
        want: &[
            "set 7 true",
            "3 3 false",
            "set 7 true",
            "4 4 false 8",
            "set 8 true",
            "2 false",
            "set 9 true",
            "4 false undefined",
            "4 1",
            "5 true",
            "4 0,1,8,9",
        ],
    },
    Case {
        name: "an index setter on Object.prototype",
        clean: false,
        src: r##"var cur;
Object.defineProperty(Object.prototype, 2, { set: function (v) { log('set', v, this === cur); }, configurable: true });
cur = [0, 1]; log(cur.push(7), cur.length, cur.hasOwnProperty(2));
cur = [0, 1]; cur[2] = 8; log(cur.length, cur.hasOwnProperty(2));
cur = [0, 1, , 3]; cur[2] = 9; log(cur.length, cur.hasOwnProperty(2));
cur = { 0: 'a' }; cur[2] = 5; cur[3] = 6; log(cur[2], cur.hasOwnProperty(2), cur[3]);
cur = Object.create(Array.prototype); cur[2] = 5; log(cur.hasOwnProperty(2));
cur = Object.create(null); cur[2] = 5; log(cur[2]);
delete Object.prototype[2];
cur = { 0: 'a' }; cur[2] = 5; log(cur[2], cur.hasOwnProperty(2));"##,
        want: &[
            "set 7 true",
            "3 3 false",
            "set 8 true",
            "2 false",
            "set 9 true",
            "4 false",
            "set 5 true",
            "undefined false 6",
            "set 5 true",
            "false",
            "5",
            "5 true",
        ],
    },
    Case {
        name: "an index getter on either prototype: a hole read calls it, and `in` is true",
        clean: false,
        src: r##"var cur = [0, , 2], o = { 0: 1 }, s = Object('ab');
log(cur[1], 1 in cur, cur[7], 7 in cur, o[7], 7 in o, s[7], 7 in s);
Object.defineProperty(Array.prototype, 1, { get: function () { log('get 1', this === cur); return 'A'; }, configurable: true });
Object.defineProperty(Object.prototype, 7, { get: function () { log('get 7', typeof this); return 'O'; }, configurable: true });
log(cur[1], 1 in cur); log(cur[7], 7 in cur); log(o[7], 7 in o, o[1], 1 in o); log(s[7], 7 in s);
cur[1] = 5; cur[7] = 6; log(cur.length, cur.hasOwnProperty(1), cur.hasOwnProperty(7));
(function () { 'use strict'; try { cur[1] = 5; } catch (x) { log(x.name); } try { [0].push(5); } catch (x) { log(x.name); } })();
delete Array.prototype[1]; delete Object.prototype[7];
log(cur[1], 1 in cur, o[7], 7 in o);"##,
        want: &[
            "undefined false undefined false undefined false undefined false",
            "get 1 true",
            "A true",
            "get 7 object",
            "O true",
            "get 7 object",
            "O true undefined false",
            "get 7 object",
            "O true",
            "3 false false",
            "TypeError",
            "TypeError",
            "undefined false undefined false",
        ],
    },
    Case {
        name: "a read-only index on either prototype: a sloppy store is ignored, a strict one and push throw",
        clean: false,
        src: r##"Object.defineProperty(Array.prototype, 1, { value: 'ra', writable: false, configurable: true });
Object.defineProperty(Object.prototype, 3, { value: 'ro', writable: false, configurable: true });
var a = [0]; a[1] = 5; log(a.length, a[1], a.hasOwnProperty(1));
a = [0, 1, 2]; a[3] = 5; log(a.length, a[3], a.hasOwnProperty(3));
a = [0, , 2]; a[1] = 5; log(a[1], a.hasOwnProperty(1));
var o = { 0: 1 }; o[3] = 5; log(o[3], o.hasOwnProperty(3));
(function () {
  'use strict';
  try { a = [0]; a[1] = 5; } catch (x) { log(x.name, a.length); }
  try { a = [0, 1, 2]; a[3] = 5; } catch (x) { log(x.name, a.length); }
  try { o[3] = 5; } catch (x) { log(x.name); }
})();
try { a = [0]; a.push(5); } catch (x) { log(x.name, a.length); }
try { a = [0, 1]; a.push(5, 6); } catch (x) { log(x.name, a.length, a[2]); }"##,
        want: &[
            "1 ra false",
            "3 ro false",
            "ra false",
            "ro false",
            "TypeError 1",
            "TypeError 3",
            "TypeError",
            "TypeError 1",
            "TypeError 3 5",
        ],
    },
    Case {
        name: "the key is added in the middle of a warm loop",
        clean: false,
        src: r##"function add(p, i) { Object.defineProperty(p, i, { set: function (v) { log('set', i, v); }, configurable: true }); }
var a = [], b = [], o = {}, h = new Array(30);
for (var i = 0; i < 30; i++) {
  if (i === 20) add(Array.prototype, 21);
  if (i === 24) add(Object.prototype, 25);
  a.push(i); b[i] = i; o[i] = i; h[i] = i;
}
log(a.length, b.length, 21 in a, a.hasOwnProperty(21), b.hasOwnProperty(21), h.hasOwnProperty(21), o.hasOwnProperty(21));
log(a.hasOwnProperty(25), b.hasOwnProperty(25), h.hasOwnProperty(25), o.hasOwnProperty(25), a[26], b[26], o[26], h[26]);"##,
        want: &[
            "set 21 21",
            "set 21 21",
            "set 21 21",
            "set 25 25",
            "set 25 25",
            "set 25 25",
            "set 25 25",
            "30 30 true false false false true",
            "false false false false 26 26 26 26",
        ],
    },
    Case {
        name: "the key is added inside the value expression of a store and inside a push argument",
        clean: false,
        src: r##"function add(p, i, v) { Object.defineProperty(p, i, { set: function (v) { log('set', i, v); }, configurable: true }); return v; }
var a = [0, 1]; for (var i = 0; i < 8; i++) { var w = []; w[0] = i; w.push(i); }
a[2] = add(Array.prototype, 2, 'store'); log(a.length, a.hasOwnProperty(2));
var b = [0, 1, 2]; log(b.push(add(Object.prototype, 3, 'push')), b.length, b.hasOwnProperty(3));
var o = { 0: 1 }; o[4] = add(Object.prototype, 4, 'plain'); log(o.hasOwnProperty(4));"##,
        want: &[
            "set 2 store",
            "2 false",
            "set 3 push",
            "4 4 false",
            "set 4 plain",
            "false",
        ],
    },
    Case {
        name: "a Proxy between the array and Array.prototype: its traps run",
        clean: false,
        src: r##"var names = [];
var h = {
  get: function (t, k, r) { names.push('get ' + String(k)); return Reflect.get(t, k, r); },
  set: function (t, k, v, r) { names.push('set ' + String(k) + '=' + v); return Reflect.set(t, k, v, r); },
  has: function (t, k) { names.push('has ' + String(k)); return Reflect.has(t, k); }
};
var a = Object.setPrototypeOf([0, , 2], new Proxy(Array.prototype, h));
a[1] = 5; a[3] = 6; log(names.splice(0).join(';'), a.length);
var push = a.push; log(names.splice(0).join(';'));
log(push.call(a, 7, 8), a.length, names.splice(0).join(';'));
log(a[9], 9 in a, names.splice(0).join(';'));
log(a[1], 1 in a, names.splice(0).join(';'));"##,
        want: &[
            "set 1=5;set 3=6 4",
            "get push",
            "6 6 set 4=7;set 5=8",
            "undefined false get 9;has 9",
            "5 true ",
        ],
    },
    Case {
        name: "an array of another realm, with an index setter on that realm's Array.prototype",
        clean: false,
        src: r##"var R = createRealm();
var a = new R.Array(), b = [], o = new R.Object();
for (var i = 0; i < 6; i++) { a.push(i); a[a.length] = i; b.push(i); Array.prototype.push.call(a, 'm'); o[i] = i; }
log(a.length, b.length, a[99], 99 in a, o[5]);
R.Object.defineProperty(R.Array.prototype, 2, { set: function (v) { log('R set', v); }, configurable: true });
a = new R.Array(0, 1); log(a.length);
a = new R.Array(); a[0] = 0; a[1] = 1; a[2] = 'store'; log(a.length, a.hasOwnProperty(2));
log(a.push('push'), a.length, a.hasOwnProperty(2));
a.length = 2; log(Array.prototype.push.call(a, 'mine'), a.hasOwnProperty(2));
b = [0, 1]; b[2] = 'b'; log(b.push('c'), b.join());
R.Array.prototype.push.call(b, 'd'); log(b.join());
R.Object.defineProperty(R.Object.prototype, 4, { value: 'ro', writable: false });
a = new R.Array(); a[4] = 1; log(a[4], a.hasOwnProperty(4)); o = new R.Object(); o[4] = 1; log(o[4], o.hasOwnProperty(4));
b = []; b[4] = 1; log(b[4], b.hasOwnProperty(4));"##,
        want: &[
            "18 6 undefined false 5",
            "2",
            "R set store",
            "2 false",
            "R set push",
            "3 3 false",
            "R set mine",
            "3 false",
            "4 0,1,b,c",
            "0,1,b,c,d",
            "ro false",
            "ro false",
            "1 true",
        ],
    },
    Case {
        name: "a subclass of Array with no index key, then with a setter on its prototype",
        clean: true,
        src: r##"class A extends Array {}
var a = new A(), b = []; for (var i = 0; i < 6; i++) { a.push(i); a[a.length] = i; b.push(i); b[b.length] = i; }
log(a.length, a.join(), a[50], 50 in a, b.join(), b[50], 50 in b);
Object.defineProperty(A.prototype, 0, { set: function (v) { log('A set', v); }, configurable: true });
a = new A(); a[0] = 1; log(a.length, a.hasOwnProperty(0));
a = new A(); log(a.push(2, 3), a.length, a.hasOwnProperty(0), a[1]);
b = []; b[0] = 1; log(b.push(2), b.join());"##,
        want: &[
            "12 0,0,1,1,2,2,3,3,4,4,5,5 undefined false 0,0,1,1,2,2,3,3,4,4,5,5 undefined false",
            "A set 1",
            "0 false",
            "A set 2",
            "2 2 false 3",
            "2 1,2",
        ],
    },
    Case {
        name: "a new prototype of Array.prototype with an index setter, then null",
        clean: false,
        src: r##"var a = []; a.push(1); a[1] = 2; log(a.join());
Object.setPrototypeOf(Array.prototype, { set 0(v) { log('set 0', v); }, get 5() { return 'five'; } });
a = []; a[0] = 1; log(a.length); log(a.push(2, 3), a.hasOwnProperty(0), a[1], a[5], 5 in a);
Object.setPrototypeOf(Array.prototype, null);
a = []; a[0] = 1; log(a.push(2), a.join(), a[5], 5 in a);
Object.defineProperty(Object.prototype, 3, { set: function (v) { log('set 3', v); }, configurable: true });
a[2] = 3; a[3] = 4; log(a.join()); var o = {}; o[3] = 4; log(Object.prototype.hasOwnProperty.call(o, 3));"##,
        want: &[
            "1,2",
            "set 0 1",
            "0",
            "set 0 2",
            "2 false 3 five true",
            "2 1,2 undefined false",
            "1,2,3,4",
            "set 3 4",
            "false",
        ],
    },
    Case {
        name: "a value on a prototype: a hole read gives it, and a store makes an own element",
        clean: false,
        src: r##"var a = [0, , 2], o = { 0: 0 };
log(a[1], 1 in a, a[3], 3 in a, o[3], 3 in o);
Array.prototype[1] = 'av'; Object.prototype[3] = 'ov';
log(a[1], 1 in a, a[3], 3 in a, o[1], 1 in o, o[3], 3 in o);
log(a.push('x'), a[3], a.hasOwnProperty(3)); a[1] = 'own'; log(a[1], a.hasOwnProperty(1));
o[3] = 'own'; log(o[3], Object.prototype[3]);
delete Array.prototype[1]; delete Object.prototype[3]; delete a[1]; delete o[3];
log(a[1], 1 in a, o[3], 3 in o);"##,
        want: &[
            "undefined false undefined false undefined false",
            "av true ov true undefined false ov true",
            "4 x true",
            "own true",
            "own ov",
            "undefined false undefined false",
        ],
    },
    Case {
        name: "the receiver is Array.prototype itself, then another array",
        clean: false,
        src: r##"log(Array.prototype.push('p'), Array.prototype.length, Array.prototype.hasOwnProperty(0));
var a = []; log(a[0], 0 in a, a.length); a[0] = 'own'; log(a[0], Array.prototype[0], a.push('q'), a.join());
log(Array.prototype.push('r', 's'), [][2], 2 in []);
Object.prototype[6] = 'o6'; log([][6], Array.prototype[6], ({})[6]);"##,
        want: &[
            "1 1 true",
            "p true 0",
            "own p 2 own,q",
            "3 s true",
            "o6 o6 o6",
        ],
    },
    Case {
        name: "receivers under other prototypes, with no key and then with a setter on Object.prototype",
        clean: true,
        src: r##"function go() {
  var l = [Object.setPrototypeOf([], Object.prototype), Object.setPrototypeOf([], null), Object.create(Array.prototype),
    Object.create(null), Object.create({}), (function () { return arguments; })(), Object('ab'), function () {}, [], {}];
  var out = [];
  for (var i = 0; i < l.length; i++) { var x = l[i]; x[5] = i; x[0] = x[0]; out.push(x[5], 5 in x, 4 in x, x[4]); Array.prototype.push.call([], x); }
  return out.join();
}
log(go());
Object.defineProperty(Object.prototype, 5, { set: function (v) { log('set 5', v); }, get: function () { return 'g'; }, configurable: true });
log(go());"##,
        want: &[
            "0,true,false,,1,true,false,,2,true,false,,3,true,false,,4,true,false,,5,true,false,,6,true,false,,7,true,false,,8,true,false,,9,true,false,",
            "set 5 0",
            "set 5 true",
            "set 5 2",
            "set 5 4",
            "set 5 5",
            "set 5 6",
            "set 5 7",
            "set 5 8",
            "set 5 9",
            "g,true,false,,1,g,false,,g,true,false,,3,true,false,,g,true,false,,g,true,false,,g,true,false,,g,true,false,,g,true,false,,g,true,false,",
        ],
    },
    Case {
        name: "this realm's code adds an index setter to another realm's Array.prototype",
        clean: false,
        src: r##"var R = createRealm(), a = new R.Array(0, 1);
log(a.push('p'), a.hasOwnProperty(2), a.indexOf('G'));
Object.defineProperty(R.Array.prototype, 2, { set: function (v) { log('set', v, this === a); }, get: function () { return 'G'; }, configurable: true });
a = new R.Array(0, 1); log(a.push('x'), a.length, a.hasOwnProperty(2));
a = new R.Array(0, 1); a[2] = 'y'; log(a.length, a.hasOwnProperty(2));
a = new R.Array(0, 1, 5, 3); delete a[2]; log(a[2], 2 in a, a.indexOf('G'), a.includes('G'));
var b = [0, 1]; log(b.push('x'), b.join());"##,
        want: &[
            "3 true -1",
            "set x true",
            "3 3 false",
            "set y true",
            "2 false",
            "G true 2 true",
            "3 0,1,x",
        ],
    },
    Case {
        name: "this realm's code stores an index key on another realm's Array.prototype",
        clean: false,
        src: r##"var R = createRealm(), a = new R.Array(0, 1, 5, 3);
delete a[2]; log(a[2], 2 in a, a.indexOf('v'), a.includes('v'));
R.Array.prototype[2] = 'v';
log(a[2], 2 in a, a.indexOf('v'), a.includes('v'));
var b = [0, 1, , 3]; log(b[2], 2 in b, b.indexOf('v'));"##,
        want: &[
            "undefined false -1 false",
            "v true 2 true",
            "undefined false -1",
        ],
    },
    Case {
        name: "this realm's code stores an index key on another realm's Object.prototype",
        clean: false,
        src: r##"var R = createRealm(), a = new R.Array(0, 1, 5, 3), o = new R.Object();
delete a[2]; o.length = 4; log(a.indexOf('v'), R.Array.prototype.indexOf.call(o, 'v'));
R.Object.prototype[2] = 'v';
log(a[2], 2 in a, a.indexOf('v'), R.Array.prototype.indexOf.call(o, 'v'));
var b = [0, 1, , 3]; log(b[2], 2 in b, b.indexOf('v'));"##,
        want: &["-1 -1", "v true 2 2", "undefined false -1"],
    },
    Case {
        name: "integer keys past the array indices on both prototypes: the fuse says nothing about them",
        clean: false,
        src: r##"var o = { 0: 1, length: 4294967300 }, I = Array.prototype.includes, X = Array.prototype.indexOf;
log(I.call(o, 'x', 4294967294), X.call(o, 'y', 4294967294));
Object.prototype[4294967295] = 'w'; Object.prototype[4294967296] = 'x'; Array.prototype[4294967297] = 'y';
log(I.call(o, 'w', 4294967295), I.call(o, 'x', 4294967296), X.call(o, 'x', 4294967294), X.call(o, 'y', 4294967294));
var p = Object.create(Array.prototype); p.length = 4294967300;
log(X.call(p, 'w', 4294967294), X.call(p, 'x', 4294967294), X.call(p, 'y', 4294967294));
log(o[4294967296], 4294967296 in o, [][4294967297], 4294967297 in []);
Object.defineProperty(Object.prototype, 4294967298, { set: function (v) { log('set', v); }, configurable: true });
o[4294967298] = 5; log(Object.prototype.hasOwnProperty.call(o, '4294967298')); [][4294967298] = 6;"##,
        want: &[
            "false -1",
            "true true 4294967296 -1",
            "4294967295 4294967296 4294967297",
            "x true y true",
            "set 5",
            "false",
            "set 6",
        ],
    },
];
