//! The leaf forms of the host functions (`ep9_vm/src/leaf.rs`, the FASTDIFF row `host-leaf`): a
//! call instruction answers `Math.floor(x)`, `map.get(k)`, `a.push(v)` and the other functions of
//! `ep9_builtins/src/leaves.rs` with no host frame, when the form knows the answer. So does a call of
//! a bound function whose target is one of them (`slow::call::bound_answer`).
//!
//! ```text
//! the_forms_equal_the_builtins    the scripts of host_leaf/: every value kind, the wrong
//!                                 receivers, the errors with their messages, changed methods and
//!                                 prototypes, both stack limits, Wide calls. Fast paths on and
//!                                 off, each with and without a collection at every allocation:
//!                                 the 4 outputs are equal
//! each_form_takes_its_calls       1 call in a loop: the form answers it (the hit count)
//! each_way_out_takes_no_form      1 call in a loop that a form must not answer: 0 hits
//! a_form_that_allocates_keeps_the_values_of_the_caller
//!                                 objects that only a register of the calling function holds
//! the_members_of_a_view_are_plain_or_not
//!                                 `Cx::have_plain_view_members`: each way in which a program can
//!                                 change what a read of `length`, `byteLength`, .. of a view gives
//! ```
//!
//! With the fast paths off no form runs, so that output is the one of the builtins.

use std::cell::RefCell;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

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

/// `createRealm()`: a new realm; its global object.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// `isPlain(v)` or `isPlain(v, w)`: `Cx::have_plain_view_members`.
fn is_plain<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let is_plain = match args.len() {
        2 => cx.have_plain_view_members([args.get(0), args.get(1)]),
        _ => cx.have_plain_view_members([args.get(0)]),
    };
    Ok(Local::boolean(is_plain))
}

/// The printed lines and the uncaught exception of a run.
type RunOut = (Vec<String>, Option<String>);

/// Runs `src` in a new isolate with the fast paths `on` or off; `stress`: a collection at each
/// `stress`-th allocation (0: none), then the heap verifier. Gives the output and the calls that a
/// form answered. On its own thread with a big stack: the counters are per thread, and debug builds
/// have no tail calls.
fn run(src: String, on: bool, stress: u32) -> (RunOut, u64) {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let opts = SourceOpts::script(Strictness::Sloppy);
            let unit = ep9_frontend::compile(&src, opts, CompileOptions::default())
                .expect("the script compiles");
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: stress,
                    verify_after_gc: stress > 0,
                    // A read of a freed cell gives no old value, in a release build too.
                    zap: stress > 0,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            iso.register_host_function("createRealm", 0, create_realm);
            iso.register_host_function("isPlain", 1, is_plain);
            OUT.with(|o| o.borrow_mut().clear());
            let _ = ep9_vm::internals::take_fastdiff_hits();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(unit, "leaf.js").map(|_| ())
            });
            let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
            let hits = ep9_vm::internals::take_fastdiff_hits();
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            // The switch is process-wide and keyed by the isolate: leave no key behind.
            let _ = iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            let hits = hits
                .iter()
                .find(|(n, _)| *n == "host-leaf")
                .expect("the row host-leaf")
                .1;
            ((out, r.err().map(|e| e.message)), hits)
        })
        .expect("a thread")
        .join()
        .expect("no panic")
}

/// An empty loop first: a call in the call record window of x86-64 (`profile::CALL_WINDOW`)
/// takes no form.
const WARM: &str = "for (var warm = 0; warm < 300; warm++) {}\n";

/// A function with 90 x 12 calls: from the feedback slot 256 on they are `Wide` calls.
fn wide() -> String {
    let mut s = String::from(
        "function w() { var t = [], a = [], m = new Map([['k', 4]]), o = { a: 1 }, \
         h = o.hasOwnProperty, S = String;\n",
    );
    for i in 0..90 {
        s += &format!(
            "t.push(Math.floor({i}.5), Math.max({i}, 45)); a.push({i}); t.push(m.get('k'), \
             'abc'.charCodeAt(1), S({i}), Array.isArray(a), h.call(o, 'a'), h.apply(o, ['b']), \
             'ab'.concat({i}), Math.random() < 1, a.pop());\n"
        );
    }
    s + "return t.join(); }\n var r = w(); for (var i = 0; i < R; i++) print(w() === r); print(r);"
}

#[test]
fn the_forms_equal_the_builtins() {
    let wide = wide();
    let files = [
        ("arr", include_str!("host_leaf/arr.js")),
        ("coll", include_str!("host_leaf/coll.js")),
        ("iter", include_str!("host_leaf/iter.js")),
        ("math", include_str!("host_leaf/math.js")),
        ("obj", include_str!("host_leaf/obj.js")),
        ("pat", include_str!("host_leaf/pat.js")),
        ("prom", include_str!("host_leaf/prom.js")),
        ("run", include_str!("host_leaf/run.js")),
        ("rx", include_str!("host_leaf/rx.js")),
        ("str", include_str!("host_leaf/str.js")),
        ("view", include_str!("host_leaf/view.js")),
        ("wide", wide.as_str()),
    ];
    std::thread::scope(|s| {
        for (name, src) in files {
            s.spawn(move || {
                let text = |rounds: u32| format!("var R = {rounds};\n{WARM}{src}");
                let (want, none) = run(text(3), false, 0);
                assert_eq!(want.1, None, "{name}");
                assert!(want.0.len() > 1 || name == "wide", "{name}: {want:?}");
                let (got, hits) = run(text(3), true, 0);
                assert_eq!(got, want, "{name}");
                assert!(hits > 100 && none == 0, "{name}: hits {hits}, off {none}");
                // One round: the loops of a script that ends in a full stack are not run with a
                // collection at each call.
                let src = text(1).replace(
                    "function rec() {",
                    "function rec() { if (depth > 200) throw new RangeError('');",
                );
                let (want, _) = run(src.clone(), false, 0);
                for on in [true, false] {
                    assert_eq!(run(src.clone(), on, 1).0, want, "{name}: GC stress, {on}");
                }
            });
        }
    });
}

/// `setup`, then `call` 200 times in a function: the output with the fast paths on and off is the
/// same. The number of the 200 calls that a form answered.
fn hits_of(setup: &str, call: &str) -> u64 {
    let script = |n: u32| {
        format!(
            "{setup}\n{WARM}function run() {{ var r; for (var i = 0; i < {n}; i++) r = {call}; return r; }}\n\
             print(run());"
        )
    };
    let (on, hits) = run(script(200), true, 0);
    let (off, none) = run(script(200), false, 0);
    assert_eq!(on, off, "{setup} {call}");
    assert_eq!((on.1, none), (None, 0), "{setup} {call}");
    // Without the calls of `setup`.
    hits - run(script(0), true, 0).1
}

#[test]
fn each_form_takes_its_calls() {
    let coll = "var o = {}, m = new Map([[1, 2], ['k', 3], [o, 4]]), s = new Set([1, 'k', o]), \
                w = new WeakMap([[o, 5]]), ws = new WeakSet([o]);";
    for (setup, call) in [
        ("", "Math.floor(i / 3)"),
        ("var f = Math.floor;", "f(i / 3)"),
        // Such a form reads nothing of a realm.
        ("var m = createRealm().Math;", "m.floor(i / 3)"),
        ("", "Math.ceil(i / 3)"),
        ("", "Math.trunc(-i / 3)"),
        ("", "Math.round(i / 3)"),
        ("", "Math.abs(-i)"),
        ("", "Math.sqrt(i)"),
        ("", "Math.sign(-i)"),
        ("", "Math.max(i, 7.5)"),
        ("", "Math.min(i, 7.5)"),
        ("", "Math.imul(i, 77777)"),
        ("", "Math.random() < 1"),
        (coll, "m.get(o)"),
        (coll, "m.get(i)"),
        (coll, "m.has('k')"),
        (coll, "s.has('k')"),
        (coll, "w.get(o)"),
        (coll, "w.has(o)"),
        (coll, "ws.has(o)"),
        // An entry that is there, a new one (the table grows), a key with no identity hash.
        (coll, "m.set(o, i) === m"),
        (coll, "m.set(i, i) === m"),
        (coll, "m.set({}, i) === m"),
        (coll, "s.add('k') === s"),
        (coll, "s.add('k' + i) === s"),
        (coll, "w.set(o, i) === w"),
        (coll, "w.set({}, i) === w"),
        (coll, "w.set(Symbol(), i) === w"),
        (coll, "ws.add(o) === ws"),
        (coll, "ws.add([]) === ws"),
        (coll, "m.delete('x')"),
        (coll, "s.delete(o)"),
        (coll, "w.delete(o)"),
        (coll, "ws.delete('k')"),
        (coll, "typeof m.keys()"),
        (coll, "typeof m.values()"),
        (coll, "typeof m.entries()"),
        (coll, "typeof m[Symbol.iterator]()"),
        (coll, "typeof s.keys()"),
        (coll, "typeof s.values()"),
        (coll, "typeof s.entries()"),
        (coll, "m.clear()"),
        (coll, "s.clear()"),
        (
            "var m = new Map(); for (var j = 0; j < 300; j++) m.set(j, j); var it = m.keys();",
            "it.next().value",
        ),
        ("var it = new Map([[1, 2]]).entries();", "it.next().done"),
        ("var it = new Set([1]).values();", "it.next().done"),
        // An element, the end, and the end again.
        (
            "var a = []; for (var j = 0; j < 300; j++) a[j] = j; var it = a.values();",
            "it.next().value",
        ),
        ("var it = [1].values();", "it.next().done"),
        ("var it = [1.5, 2][Symbol.iterator]();", "it.next().value"),
        // A key, an entry, a hole, and the iterated objects whose elements are read with no JS.
        ("var it = [1].keys();", "it.next().done"),
        ("var it = new Array(300).keys();", "it.next().value"),
        ("var it = [1].entries();", "it.next().done"),
        (
            "var a = []; for (var j = 0; j < 300; j++) a[j] = j / 2; var it = a.entries();",
            "it.next().value.join()",
        ),
        ("var it = new Array(300).values();", "it.next().value"),
        ("var it = new Uint8Array(300).values();", "it.next().value"),
        ("var it = new Uint8Array(3).values();", "it.next().done"),
        ("var it = new Float64Array(300).keys();", "it.next().value"),
        (
            "var it = new BigInt64Array(300).entries();",
            "it.next().value.join()",
        ),
        (
            "var b = new ArrayBuffer(8, { maxByteLength: 600 }), it = new Uint8Array(b).values(); b.resize(600);",
            "it.next().value",
        ),
        (
            "var it = (function () { return Array.prototype.values.call(arguments); })(1, 2);",
            "it.next().done",
        ),
        (
            "var it = (function (p) { p = 'x'; return Array.prototype.entries.apply(arguments); }).apply(null, Array(300).fill(7));",
            "it.next().value.join()",
        ),
        (
            "var o = { length: 300 }; for (var j = 0; j < 300; j++) o[j] = j; \
             var it = Array.prototype.values.call(o);",
            "it.next().value",
        ),
        // A getter: the read of the property, for one that has no case at its site yet (`run` is called one
        // time here), and in `f` for one that has a case (`interp/slow/property.rs` `get_cached`). It reads
        // nothing of a realm.
        (coll, "m.size"),
        (coll, "s.size"),
        ("var m = new (createRealm().Map)();", "m.size"),
        ("class M extends Map { } var m = new M();", "m.size"),
        (
            "function f(o) { return o.size; } var m = new Map([[1, 2]]); for (var j = 0; j < 20; j++) f(m);",
            "f(m)",
        ),
        ("var t = new Uint8Array(9);", "t.length"),
        ("var t = new Float64Array(9).subarray(2);", "t.byteLength"),
        (
            "var t = new Uint16Array(new SharedArrayBuffer(8));",
            "t.length",
        ),
        ("var t = new (createRealm().Int8Array)(3);", "t.length"),
        (
            "class T extends Int8Array { } var t = new T(3);",
            "t.byteLength",
        ),
        (
            "function f(o) { return o.length; } var t = new Int32Array(5); for (var j = 0; j < 20; j++) f(t);",
            "f(t)",
        ),
        // Length 0 after a detach.
        (
            "var t = new Int16Array(4); t.buffer.transfer();",
            "t.length",
        ),
        (
            "var t = new Int16Array(4); t.buffer.transfer();",
            "t.byteLength",
        ),
        // A length that depends on the buffer: a view that follows it, one that ends outside of it, and a
        // buffer that only grows.
        (
            "var b = new ArrayBuffer(4, { maxByteLength: 300 }), t = new Uint8Array(b);",
            "(b.resize(i), t.length)",
        ),
        (
            "var b = new ArrayBuffer(4, { maxByteLength: 300 }), t = new Uint16Array(b, 2);",
            "(b.resize(i), t.byteLength)",
        ),
        (
            "var b = new ArrayBuffer(99, { maxByteLength: 300 }), t = new Int32Array(b, 8, 20);",
            "(b.resize(i), t.length)",
        ),
        (
            "var b = new SharedArrayBuffer(0, { maxByteLength: 300 }), t = new Uint8Array(b);",
            "(b.grow(i), t.length)",
        ),
        ("var b = new ArrayBuffer(9);", "b.byteLength"),
        (
            "var b = new ArrayBuffer(4, { maxByteLength: 300 });",
            "(b.resize(i), b.byteLength)",
        ),
        ("var b = new ArrayBuffer(9); b.transfer();", "b.byteLength"),
        // A constructor of the realm with no argument.
        ("", "new Map() instanceof Map"),
        ("", "new Set() instanceof Set"),
        ("", "new WeakMap() instanceof WeakMap"),
        ("", "new WeakSet() instanceof WeakSet"),
        ("var t = 'abc\\ud83c\\udca1';", "t.codePointAt(i % 5)"),
        ("var t = 'abc';", "t.codePointAt(3)"),
        ("var t = 'abcdef';", "t.charAt(i % 6)"),
        ("var t = 'abc';", "t.charAt(3)"),
        ("var t = 'ab\\u0100';", "t.charAt(2)"),
        ("", "String.fromCharCode(i)"),
        ("", "String.fromCharCode(i + 256)"),
        ("var t = 'abc def';", "t.toLowerCase()"),
        ("var t = 'Abc Def';", "t.toLowerCase()"),
        // A rope, and a part of a string.
        (
            "var t = 'abcdefghijklm' + Math.sqrt(4) + 'Z';",
            "t.toLowerCase()",
        ),
        (
            "var t = ('ab' + 'Z'.repeat(40)).substring(1);",
            "t.toLowerCase()",
        ),
        ("var t = 'ABC DEF';", "t.toUpperCase()"),
        ("var t = 'a';", "t.toUpperCase()"),
        ("", "String(i)"),
        ("var t = 'text';", "String(t)"),
        ("var a = [1];", "Array.isArray(a)"),
        ("var a = []; a.push(1);", "Array.isArray(a) && a.length"),
        (
            "var a = []; for (var j = 0; j < 300; j++) a[j] = j;",
            "a.pop()",
        ),
        ("var a = [];", "a.pop()"),
        // The store grows, a new Array gets its first store, and the elements kind changes.
        ("var a = [];", "a.push(i)"),
        ("", "[].push(i)"),
        ("var v = [1.5, 'x', {}];", "[1].push(v[i % 3])"),
        ("var o = { a: 1 };", "o.hasOwnProperty('a')"),
        ("var o = { a: 1 }, h = o.hasOwnProperty;", "h.call(o, 'a')"),
        ("var f = Math.floor;", "f.call(null, i / 3)"),
        // Through a bound function: the bound arguments and those of the call are 0, 1 or 2 together.
        ("var f = Math.floor.bind(null);", "f(i / 3)"),
        ("var f = Math.floor.bind(null, 7.5);", "f()"),
        ("var f = Math.max.bind(null, 7.5);", "f(i)"),
        ("var f = Math.max.bind(null, 7.5, 8);", "f()"),
        ("var m = new Map([[1, 2]]), f = m.get.bind(m);", "f(i)"),
        (
            "var a = []; for (var j = 0; j < 300; j++) a[j] = j; var it = a.values(), f = it.next.bind(it);",
            "f().value",
        ),
        ("", "Promise.resolve(i) instanceof Promise"),
        ("var p = Promise.resolve(1);", "Promise.resolve(p) === p"),
        // An object with no `then`, known from the second call on.
        ("var x = {};", "Promise.resolve(x) instanceof Promise"),
        ("", "Promise.resolve([i]) instanceof Promise"),
        ("var x = /b/;", "x.test('abc')"),
        ("var x = /b/;", "x.test('xyz')"),
        ("var x = /5/;", "x.test(i)"),
        ("var x = /5/;", "x.exec(i / 2)"),
        ("var x = /b/;", "x.test(undefined)"),
        ("var x = /b/;", "x.test(null)"),
        ("var x = /b/;", "x.exec(true)"),
        ("var x = /b/;", "x.exec(undefined)"),
        ("var x = /u/;", "x.exec(null)"),
        ("var x = /(b)(c)?/;", "x.exec('abc')"),
        ("var x = /b/g;", "x.exec('abc')"),
        ("var x = /b/y;", "x.exec('abc')"),
        ("var x = /b/d;", "x.exec('abc')"),
        ("var x = /(b)/;", "'abc'.match(x)"),
        ("var x = /b/g;", "'abcb'.match(x)"),
        ("var x = /b/gu;", "'ab\\u0100b'.match(x)"),
        ("var x = /b/;", "'abc'.search(x)"),
        ("var x = /b/;", "'abc'.replace(x, 'x')"),
        ("var x = /b/g;", "'abc'.replace(x, '')"),
        ("var x = /b/y;", "'abc'.replace(x, '')"),
        ("var x = /(b)(c)?/;", "'abc'.replace(x, '$2$1$&$$')"),
        ("var x = /(?<n>b)/;", "'abc'.replace(x, '$<n>$<m>')"),
        ("var x = /(?<n>b)|(?<n>c)/g;", "'abc'.replace(x, '[$<n>]')"),
        ("var x = /b/;", "'abc'.replace(x, i)"),
        ("var x = /b/;", "'abc'.replace(x, null)"),
        ("var x = /b/;", "'abc'.replace(x, '\\u0100')"),
        ("var x = /b/g;", "'ab\\u0100b'.replace(x, '$&-')"),
        ("var x = /q/;", "'ab\\u0100'.replace(x, '')"),
        ("var x = /,/;", "'a,b'.split(x)"),
        ("var x = /(,)|x/g;", "'a,bxc'.split(x)"),
        // A String for the pattern.
        ("", "'abc'.replace('b', 'x')"),
        ("", "'abc'.replace('q', 'x')"),
        ("", "'abc'.replace('b', i)"),
        ("", "'abc'.replace('b', undefined)"),
        ("", "'abc'.replace('b', false)"),
        ("", "'abc'.replace('b', \"$$$&$`$'\")"),
        ("", "'ab\\u0100'.replace('b', '\\u0101')"),
        (
            "var t = 'abcdefghijklm' + Math.sqrt(4);",
            "t.replace('2', '')",
        ),
        ("", "'a,b'.split(',')"),
        ("", "'a,b'.split('q')"),
        ("", "'a,b'.split('')"),
        ("", "'ab\\u0100'.split('')"),
        ("", "'\\u0100,b'.split(',')"),
        ("var x = /(?<n>b)|(?<k>c)/;", "x.exec('abc').groups.n"),
        // Another method of the prototype than the ones that `exec` reads.
        (
            "RegExp.prototype[Symbol.replace] = null; var x = /b/;",
            "x.exec('abc')",
        ),
        // No promise was resolved with a promise: `catch` looks the place of `then` up.
        ("var p = Promise.resolve(1);", "p.catch(null) !== p"),
        (
            "var p = Promise.resolve(1), g = function (x) { return x; };",
            "p.then(g) !== p",
        ),
        (
            "var g = function () {}, p = Promise.reject(1); p.catch(g);",
            "p.catch(g) !== p",
        ),
        (
            "var p = Promise.resolve(1), g = function (x) { return x; }, \
             q = new Promise(function (r) { r(p); });",
            "p.catch(g) !== p",
        ),
    ] {
        let hits = hits_of(setup, call);
        assert!((190..=210).contains(&hits), "{setup} {call}: {hits} hits");
    }
}

/// The value, the receiver, the argument count, the method or the realm is not the one of a form.
#[test]
fn each_way_out_takes_no_form() {
    for (setup, call) in [
        // Another argument count.
        ("", "Math.floor()"),
        ("", "Math.floor(i / 3, 1)"),
        ("", "Math.max(i)"),
        ("var m = new Map();", "m.get()"),
        ("var m = new Map();", "m.set(1) === m"),
        ("var m = new Map();", "typeof m.keys(1)"),
        (
            "var m = new Map(), s = new Set(); m.f = s.keys; s.f = m.entries; \
             function f(c) { try { return c.f(); } catch (e) { return e.name; } }",
            "f(i & 1 ? m : s)",
        ),
        (
            "var m = new Map(); m.f = createRealm().Map.prototype.keys;",
            "m.f() === m",
        ),
        ("var s = new Set();", "s.add() === s"),
        ("var s = new Set([1]);", "s.delete()"),
        ("var it = new Set([1]).values();", "it.next(1).done"),
        ("var it = [1].values();", "it.next(1).done"),
        ("", "new Map(undefined) instanceof Map"),
        // A hole that an index key can fill: one on a prototype, an accessor in the Array.
        (
            "Array.prototype[7] = 'proto'; var it = new Array(300).values();",
            "it.next().value",
        ),
        (
            "var a = new Array(300); Object.defineProperty(a, 7, { get: function () { return 'got'; } }); var it = a.values();",
            "it.next().value",
        ),
        // Iterated objects with a `length` or an element that JS code, a prototype or a conversion gives.
        (
            "var it = Array.prototype.values.call('a'.repeat(300));",
            "it.next().value",
        ),
        (
            "var it = Array.prototype.keys.call({ get length() { return 300; } });",
            "it.next().value",
        ),
        (
            "class L { get length() { return 300; } } var it = Array.prototype.keys.call(new L());",
            "it.next().value",
        ),
        (
            "var it = Array.prototype.keys.call({ length: '300' });",
            "it.next().value",
        ),
        (
            "var it = Array.prototype.values.call({ length: 300 });",
            "it.next().value",
        ),
        (
            "var it = (function () { arguments.length = 300; return Array.prototype.values.call(arguments); })();",
            "it.next().value",
        ),
        (
            "var it = (function () { Object.defineProperty(arguments, 'length', { get() { return 300; } }); return Array.prototype.keys.call(arguments); })();",
            "it.next().value",
        ),
        (
            "var it = Array.prototype.values.call(new Proxy(new Array(300), {}));",
            "it.next().value",
        ),
        // A step in a step of the same iterator: the TypeError.
        (
            "var it, o = { get length() { try { it.next(); return 1; } catch (e) { return e.name === 'TypeError' ? 2 : 3; } } }; \
             function steps() { it = Array.prototype.keys.call(o); var n = 0; while (!it.next().done) n++; return n; }",
            "steps()",
        ),
        // A TypedArray out of bounds: `next` throws.
        (
            "var b = new ArrayBuffer(8, { maxByteLength: 16 }), t = new Uint8Array(b, 4), it; \
             function f() { try { return it.next(); } catch (e) { return e.name; } }",
            "(b.resize(16), it = t.values(), b.resize(2), f())",
        ),
        ("var it = Object.create([1].values());", "typeof it"),
        (
            "var g = createRealm(), it = g.Array.of(1).values();",
            "g.Object.prototype.isPrototypeOf(it.next())",
        ),
        // A bound function whose target has no form for the count, declines the value, or is a function of
        // another realm, which makes its result there.
        ("var f = Math.floor.bind(null);", "f()"),
        ("var f = Math.floor.bind(null, 7.5);", "f(1)"),
        ("var f = Math.max.bind(null, 1, 2);", "f(3)"),
        ("var f = Math.floor.bind(null);", "f('7.5')"),
        ("var f = createRealm().Math.floor.bind(null);", "f(i / 3)"),
        (
            "var g = createRealm(), a = [1], it = a.values(), f = g.Array.of(1).values().next.bind(it);",
            "g.Object.prototype.isPrototypeOf(f())",
        ),
        // Another new.target, a subclass, a function of another realm.
        ("", "Reflect.construct(Map, [], Array) instanceof Array"),
        ("class M extends Map { }", "new M() instanceof M"),
        (
            "class M extends Map { constructor() { super(); } }",
            "new M() instanceof M",
        ),
        ("var C = createRealm().Set;", "new C() instanceof C"),
        (
            "function f() { try { return Map(); } catch (e) { return e.name; } }",
            "f()",
        ),
        // The receiver is no Map, and the getter as a function.
        (
            "var o = Object.create(new Map()); \
             function f() { try { return o.size; } catch (e) { return e.name; } }",
            "f()",
        ),
        (
            "var m = new Map(); \
             m.g = Object.getOwnPropertyDescriptor(Map.prototype, 'size').get;",
            "m.g()",
        ),
        // Receivers that the getters refuse. (The getter of an ArrayBuffer refuses a SharedArrayBuffer.)
        (
            "var b = Object.setPrototypeOf(new SharedArrayBuffer(4), ArrayBuffer.prototype); \
             function f(o) { try { return o.byteLength; } catch (e) { return e.message; } }",
            "f(b)",
        ),
        (
            "var a = [new Uint8Array(4), new ArrayBuffer(4), new SharedArrayBuffer(4), {}]; \
             var o = a.map(function (x) { return Object.create(x); }); \
             var g = Object.create(Uint8Array.prototype); o.push(g, Object.create(ArrayBuffer.prototype)); \
             function f(o) { try { return o.length; } catch (e) { return e.message; } } \
             function h(o) { try { return o.byteLength; } catch (e) { return e.message; } }",
            "f(o[i % 6]) + h(o[i % 6])",
        ),
        ("var x = /b/;", "x.test()"),
        ("", "'abc'.replace('b')"),
        // A value that a conversion must read.
        ("", "Math.floor('7.5')"),
        ("", "Math.max(i, '7')"),
        ("", "Math.imul(1.5, 2)"),
        ("var t = 'abc';", "t.codePointAt(1.5)"),
        ("var t = 'abc';", "t.charAt(1.5)"),
        ("", "String.fromCharCode(1.5)"),
        ("var t = 'abc\\u00e9';", "t.toUpperCase()"),
        ("", "String(true)"),
        // Another receiver.
        ("var t = new String('abc');", "t.charAt(1)"),
        (
            "var m = Object.create(new Map()), w = new WeakMap(), s = new Set(), g = Map.prototype; \
             m.f = s.f = w.f = g.set; var a = [m, s, w]; \
             function f(c, i) { try { return c.f(i, i); } catch (e) { return e.name; } }",
            "f(a[i % 3], i)",
        ),
        (
            "var s = new Set([1]), m = new Map([[1, 1]]), it = m.keys(); it.f = s.keys().next; \
             function f() { try { return it.f(); } catch (e) { return e.name; } }",
            "f()",
        ),
        // A key that a weak collection does not take.
        (
            "var w = new WeakMap(), k = [1, 'k', Symbol.for('k'), null, undefined]; \
             function f(i) { try { return w.set(k[i % 5], i); } catch (e) { return e.name; } }",
            "f(i)",
        ),
        (
            "var a = Object.freeze([1]); \
             function f(m) { try { m === 1 ? a.push(1) : a.pop(); } catch (e) { return e.name; } }",
            "f(i & 1)",
        ),
        ("var a = new Array(300);", "a.pop()"),
        ("var a = [], o = Object.create(a);", "a.push(i)"),
        ("Array.prototype[3] = 1; var a = [];", "a.push(i)"),
        ("var p = new Proxy([], {});", "Array.isArray(p)"),
        ("var o = new Proxy({ a: 1 }, {});", "o.hasOwnProperty('a')"),
        ("var o = { a: 1 };", "o.hasOwnProperty(-1)"),
        ("var o = { a: 1 };", "o.hasOwnProperty(1.5)"),
        ("class P extends Promise { }", "P.resolve(1) instanceof P"),
        // An object that has a `then`, or may have one.
        (
            "var x = { then: undefined };",
            "Promise.resolve(x) instanceof Promise",
        ),
        (
            "class C { get then() {} } var x = new C();",
            "Promise.resolve(x) instanceof Promise",
        ),
        (
            "var x = Object.create(new Proxy({}, {}));",
            "Promise.resolve(x) instanceof Promise",
        ),
        (
            "var p = Promise.resolve(1); p.constructor = Promise;",
            "p.then() !== p",
        ),
        (
            "var p = Promise.resolve(1); p.constructor = Promise;",
            "Promise.resolve(p) === p",
        ),
        // The first handler of a rejected promise: the embedder's hook hears of it.
        (
            "var g = function () {};",
            "Promise.reject(i).catch(g) !== g",
        ),
        (
            "var t = Promise.prototype.then, p = Promise.resolve(1); \
             Promise.prototype.then = function (a, b) { return t.call(this, a, b); };",
            "p.catch(null) !== p",
        ),
        // A function of another realm that makes an object, and one behind this realm's `call`.
        (
            "var P = createRealm().Promise;",
            "P.resolve(i) instanceof P",
        ),
        (
            "var o = { a: 1 }, h = createRealm().Object.prototype.hasOwnProperty; \
             h.call = Function.prototype.call;",
            "h.call(o, 'a')",
        ),
        (
            "var S = createRealm().Set, p = Object.getPrototypeOf(new S().values()); \
             var it = new Set([1]).values(); it.next = p.next;",
            "it.next().done",
        ),
        // `apply` runs the host function with its frame (row `forward-apply`).
        (
            "var o = { a: 1 }, h = o.hasOwnProperty, l = ['a'];",
            "h.apply(o, l)",
        ),
        // A RegExp that is not as it was made, or a result that is no plain Array.
        ("var x = /(?<n>b)|(?<n>c)/;", "x.exec('abc').groups.n"),
        ("var x = /5/;", "x.test(5n)"),
        ("var x = /b/;", "x.test({})"),
        ("var x = /b/, o = new String('abc');", "x.exec(o)"),
        ("var x = /b/; x.x = 1;", "x.test('abc')"),
        ("var x = Object.freeze(/b/);", "x.test('abc')"),
        (
            "class R extends RegExp { } var x = new R('b');",
            "x.test('abc')",
        ),
        (
            "var x = new (createRealm().RegExp)('b');",
            "RegExp.prototype.test.call(x, 'abc')",
        ),
        ("var x = /(?<a>b)/d;", "x.exec('abc')"),
        (
            "var x = /b/g, o = { valueOf() { return 0; } };",
            "(x.lastIndex = o, x.exec('abc'))",
        ),
        ("var x = /b/g;", "(x.lastIndex = -1, x.exec('abc'))"),
        (
            "RegExp.prototype.exec = function () { return null; }; var x = /b/;",
            "x.test('abc')",
        ),
        (
            "var x = /b/, f = function () { return 'x'; };",
            "'abc'.replace(x, f)",
        ),
        ("var x = /b/;", "'abc'.replace(x, 1n)"),
        ("var x = /b/;", "'abc'.replace(x, '\\u0100$&')"),
        ("var x = /b/, w = '$&'.repeat(129);", "'abc'.replace(x, w)"),
        ("var x = /b/y;", "'abc'.split(x)"),
        // A String for the pattern, and what the forms leave to the builtins.
        (
            "var f = function () { return 'x'; };",
            "'abc'.replace('b', f)",
        ),
        ("", "'anullb'.replace(null, '')"),
        ("var o = new String('x');", "'abc'.replace('b', o)"),
        ("", "'abc'.replace('b', '\\u0100$&')"),
        ("var o = new String('abc');", "o.replace('b', '')"),
        ("var o = new String('abc');", "o.split('b')"),
        ("", "'a1b'.split(1)"),
        ("", "'abc'.split(undefined)"),
        ("", "'abc'.search('b')"),
        ("", "'abc'.match('b')"),
        (
            "var x = /b/; RegExp.prototype.constructor = function (x, f) { return new RegExp(x, f); };",
            "'abc'.split(x)",
        ),
        // Another method under the name.
        (
            "Math.floor = function (x) { return x + 1; };",
            "Math.floor(1.5)",
        ),
        (
            "Map.prototype.get = function (x) { return x; }; var m = new Map();",
            "m.get(1)",
        ),
        (
            "class M extends Map { set(k, v) { return k; } } var m = new M();",
            "m.set(i, 1)",
        ),
        // `new` is no call.
        ("", "typeof new String('abc')"),
    ] {
        assert_eq!(hits_of(setup, call), 0, "{setup} {call}");
    }
}

/// The forms of `ep9_vm` `leaf/more.rs` and of `short.rs`: one answer for each call.
#[test]
fn each_form_of_the_other_functions_takes_its_calls() {
    let objects = "var o = { a: 1, b: 'x' }, t = { c: 1 };";
    let arrays = "var a = [1, 2, 3], b = [i0(), 2.5], u = ['x', 'y']; function i0() { return 0.5; } \
         var its = []; for (var j = 0; j < 400; j++) its.push(new Set(a).values());";
    let views = "var y = new Uint8Array([1, 2, 3, 4]), f = new Float64Array([0.5, 1.5]), \
                 v = new DataView(new ArrayBuffer(16)), g = new DataView(new ArrayBuffer(8, { maxByteLength: 16 }));";
    let date = "var d = new Date(2024, 1, 29, 12, 30, 15, 250);";
    let values = "var b = 5n, y = Symbol('d'), z = Symbol.for('k'), e = new Error('x'), d = new Date(5), a = [1, 2, 3], \
                  c = [1.5, 2, 3], x = /a/gi, f = function (p, q) {};";
    let rows: [(&str, &[&str]); 7] = [
        (
            values,
            &[
                "Number('12')",
                "Number('zz')",
                "Number('0x1f')",
                "Number(true)",
                "Number(null)",
                "Number(undefined)",
                "Number(b)",
                "Number(-0)",
                "y.toString()",
                "Symbol.for('k') === z",
                "Symbol.for('new' + i) === z",
                "Symbol.keyFor(z)",
                "Symbol.keyFor(y)",
                "BigInt.asIntN(2, b)",
                "BigInt.asUintN(64, b)",
                "BigInt.asUintN(0, b)",
                "BigInt.asUintN(128, b)",
                "BigInt.asIntN(256, b)",
                "Error.isError(e)",
                "Error.isError(1)",
                "d.setTime(7)",
                "d.setTime(8.64e15)",
                "d.setTime(-0.5)",
                "d.setTime(NaN)",
                "d.setTime(8.65e15)",
                "Number(d)",
                "Object(1)",
                "Object('a')",
                "Object(a) === a",
                "Object(null)",
                "Math.max(1, 2, 3)",
                "Math.max(1, NaN, 3)",
                "Math.min(1, 2.5, -0, 4)",
                "Math.max(...a)",
                "Math.max(null, undefined, true)",
                "Math.min(1, '2', -0)",
                "Math.min(...c)",
                "Math.max.apply(null, a)",
                "Math.hypot(1, 2, 3)",
                "Math.hypot(...c)",
                "Math.hypot('1', 2, false)",
                "String.fromCharCode(97, 98, 70000)",
                "String.fromCharCode(1.5, '97', null)",
                "String.fromCharCode(...a)",
                "String.fromCharCode.apply(null, a)",
                "x.flags",
                "f.bind(null)",
            ],
        ),
        (
            "var s = 'abcabc', w = 'a\\u0100c', q = ' ab ';",
            &[
                "q.trim()",
                "q.trimStart()",
                "q.trimEnd()",
                "s.isWellFormed()",
                "s.toString()",
                "s.valueOf()",
                "s.at(-1)",
                "w.at(1)",
                "s.concat('d')",
                "w.concat(s)",
                "s.repeat(3)",
                "s.startsWith('ab')",
                "s.startsWith('b', 1)",
                "s.endsWith('c')",
                "w.endsWith('c')",
                "s.includes('ca')",
                "s.indexOf('c')",
                "s.indexOf('c', 3)",
                "w.indexOf('c')",
                "s.lastIndexOf('a')",
                "s.slice()",
                "s.slice(1)",
                "w.slice(1, -1)",
                "s.slice(1.5, NaN)",
                "s.substring(2, 1)",
                "s.substr(-2, 1)",
                "s.padStart(9)",
                "s.padEnd(9, '-')",
            ],
        ),
        (
            "var n = 12.5, k = 255;",
            &[
                "n.toString()",
                "k.toString(16)",
                "k.toString(10)",
                "n.valueOf()",
                "true.toString()",
                "false.valueOf()",
                "Number.isInteger(n)",
                "Number.isSafeInteger(k)",
                "Number.isFinite(n)",
                "Number.isNaN(n)",
                "isFinite(n)",
                "isNaN(n)",
                "parseInt('12px')",
                "parseInt('12', 10)",
                "parseInt(k)",
                "parseInt(n)",
                "parseInt(-n, 10)",
                "parseInt('0x1f')",
                "parseInt('0x1f', 16)",
                "parseInt('ff', 16)",
                "parseInt(' -1012', 2)",
                "parseFloat('1.5e3x')",
                "parseFloat('abc')",
                "parseFloat('0.1234567890123456789012')",
                "parseFloat(' 7')",
                "parseFloat('')",
                "parseFloat('Infinity')",
                "Math.sin(n)",
                "Math.log(n)",
                "Math.pow(n, 2)",
                "Math.atan2(n, 2)",
                "Math.hypot(n, 2)",
                "Math.fround(n)",
                "Math.clz32(k)",
                "Math.cbrt(n)",
            ],
        ),
        (
            objects,
            &[
                "Object.assign(t, o) === t",
                "Object.assign(t, {}) === t",
                "Object.assign(t, null) === t",
                "Object.assign(t, undefined) === t",
                "Object.keys(o)",
                "Object.values(o)",
                "Object.entries(o)",
                "Object.getOwnPropertyNames(o)",
                "Object.getOwnPropertySymbols(o)",
                "Object.getPrototypeOf(o) === null",
                "Object.hasOwn(o, 'a')",
                "Object.is(o, o)",
                "Object.create(o) === o",
                "Object.create(null) === o",
                "Object.getOwnPropertyDescriptor(o, 'a')",
                "Object.isFrozen(o)",
                "Object.isSealed(o)",
                "Object.isFrozen('x')",
                "o.propertyIsEnumerable('a')",
                "o.toString()",
                "({}).toString.call(o)",
                "({}).toString.call(null)",
            ],
        ),
        (
            arrays,
            &[
                "a.at(-1)",
                "a.includes(2)",
                "a.indexOf(3)",
                "u.includes('y')",
                "u.indexOf('no')",
                "a.concat(b)",
                "a.concat(b, u)",
                "a.concat(1, 2, 3)",
                "a.slice()",
                "b.slice(1)",
                "u.slice(0, 1)",
                "a.splice(1, 1, 7)",
                "a.splice(1, 1, 7).length",
                "a.reverse()",
                "[1, , 3].reverse()",
                "a.toReversed()",
                "a.toSpliced(1, 1)",
                "a.with(0, 5)",
                "Array.from(a)",
                "Array.from(its[i])",
            ],
        ),
        (
            date,
            &[
                "d.getTime()",
                "d.valueOf()",
                "d.getFullYear()",
                "d.getMonth()",
                "d.getDate()",
                "d.getDay()",
                "d.getHours()",
                "d.getUTCMinutes()",
                "d.setHours(1, 2, 3, 4)",
                "d.setMonth(3)",
                "d.setUTCDate(5)",
                "d.setFullYear(2020, 1, 29)",
                "Date.UTC(2020, 1, 29, 12)",
                "Date.now() > 5",
            ],
        ),
        (
            views,
            &[
                "v.getUint8(0)",
                "v.getInt32(4, true)",
                "g.getInt32(4)",
                "g.setInt16(6, 5, true)",
                "v.getFloat64(8)",
                "v.setUint8(0, 5)",
                "v.setInt32(4, 70000, true)",
                "v.setFloat64(8, 1.5)",
                "v.setFloat64(8, 1.5, true)",
                "y.fill(3)",
                "f.fill(0.5)",
                "y.includes(3)",
                "f.indexOf(0.5)",
                "y.set(y)",
                "y.set(y, 0)",
                "y.set([1, 2])",
                "y.set([1, 2], 2)",
                "f.set([0.5, 2], 0)",
                "y.set([1, '2', null, true])",
                "y.set([1, , 3], 1)",
                "f.set(['1.5', undefined])",
                "Uint8Array.from([1, 2])",
                "Uint8Array.from([1, '2', , 4])",
                "Uint8Array.of(1, 2)",
                "y.slice(1)",
                "f.slice(0, 1)",
                "y.subarray(1, 3)",
                "y.with(1, 9)",
                "f.with(-1, 2.5)",
                "ArrayBuffer.isView(y)",
            ],
        ),
    ];
    let mut bad = Vec::new();
    for (setup, calls) in rows {
        for call in calls {
            let hits = hits_of(setup, call);
            if !(190..=210).contains(&hits) {
                bad.push(format!("{call}: {hits} hits"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// The ways out of these forms: another type of the receiver or of an argument, a method that the program
/// changed, an object with more than the form reads, an answer that is an error.
#[test]
fn each_way_out_of_the_other_functions_takes_no_form() {
    let throws = "function no(f) { try { return f(); } catch (e) { return e.name; } }";
    let mut bad = Vec::new();
    for (setup, call) in [
        (
            "var o = { toString() { return 'ab'; } };",
            "'xab'.indexOf(o)",
        ),
        ("var o = { valueOf() { return 1; } };", "'xab'.slice(o)"),
        ("var o = { valueOf() { return 1; } };", "'xab'.at(o)"),
        (
            "var o = { trim: ''.trim, toString() { return ' a '; } };",
            "o.trim()",
        ),
        (throws, "no(() => 'a'.repeat(-1))"),
        (throws, "no(() => 'a'.startsWith(/a/))"),
        ("", "parseInt('0x', 16)"),
        ("", "parseInt('12', 37)"),
        ("", "parseInt('x')"),
        ("", "parseInt(12, 16)"),
        ("", "parseFloat('-Infinity')"),
        ("", "parseInt(1e21)"),
        ("", "parseInt(1e-7)"),
        ("", "parseInt(null)"),
        ("", "parseInt('\\u0661')"),
        ("var o = { valueOf() { return 4; } };", "Math.sin(o)"),
        ("var o = { valueOf() { return 4; } };", "Math.hypot(3, o)"),
        ("var o = { valueOf() { return 4; } };", "Number(o)"),
        ("var o = { valueOf() { return 4; } };", "Math.max(1, 2, o)"),
        ("var s = '0'.repeat(30);", "Math.min(1, 2, s + i)"),
        ("var d = new Date(5);", "Math.max(1, 2, d)"),
        (
            "var d = new Date(5); d.valueOf = function () { return 4; };",
            "Number(d)",
        ),
        ("var a = [1, , 3];", "Math.max(...a)"),
        ("var a = [1, , 3];", "Math.max.apply(null, a)"),
        ("var a = [];", "Math.max(...a)"),
        (
            "var a = { length: 2, 0: 1, 1: 5 };",
            "Math.max.apply(null, a)",
        ),
        ("var a = [1, 2]; a[1] = '7';", "Math.max(0, ...a)"),
        ("var a = Array(17).fill(1);", "Math.hypot(...a)"),
        (
            "var o = { valueOf() { return 4; } };",
            "String.fromCharCode(97, 98, o)",
        ),
        (throws, "no(() => Math.max(1n, 2, 3))"),
        (throws, "no(() => Number(Symbol.iterator))"),
        (throws, "no(() => Symbol.prototype.toString.call({}))"),
        (throws, "no(() => Symbol.keyFor('x'))"),
        (
            "var o = { toString() { return 'k'; } };",
            "Symbol.for(o) === null",
        ),
        (throws, "no(() => BigInt.asIntN(-1, 5n))"),
        (throws, "no(() => BigInt.asIntN(8, 5))"),
        ("var b = -1n;", "BigInt.asUintN(200, b)"),
        ("var b = 1n << 200n;", "BigInt.asIntN(200, b)"),
        ("var d = new Date(5);", "d.setTime('7')"),
        ("var d = new Date(5);", "d.setTime()"),
        (throws, "no(() => Date.prototype.setTime.call({}, 1))"),
        (
            "var f = function () {}; Object.defineProperty(f, 'length', { value: 'x' });",
            "f.bind(null, 1).length",
        ),
        (throws, "no(() => (5).toString(1))"),
        (throws, "no(() => Object.keys(null))"),
        ("var p = new Proxy({ a: 1 }, {});", "Object.keys(p)"),
        (
            "var p = new Proxy({ a: 1 }, {});",
            "Object.getPrototypeOf(p) === null",
        ),
        (
            "var p = new Proxy([1], {});",
            "Array.prototype.slice.length + p.length",
        ),
        ("var o = Object.freeze({ a: 1 });", "Object.isFrozen(o)"),
        ("var o = Object.seal({ a: 1 });", "Object.isSealed(o)"),
        (
            "var y = new Uint8Array(4);",
            "y.set([1, { valueOf() { return 7; } }], 1)",
        ),
        (
            "var y = new Uint8Array(4); Array.prototype[1] = '7';",
            "y.set([1, , 3])",
        ),
        ("", "Uint8Array.from([1, 2, {}])"),
        ("", "Uint8Array.of(1, '2')"),
        ("", "BigInt64Array.from([1n])"),
        ("var y = new Uint8Array(4);", "y.set([1], '1')"),
        ("var y = new BigInt64Array(4);", "y.set([1n])"),
        (
            "var y = new Uint8Array(200), l = []; for (var j = 0; j < 129; j++) l.push(j);",
            "y.set(l)",
        ),
        (
            "var y = new Uint8Array(2); function no(f) { try { return f(); } catch (e) { return e.name; } }",
            "no(() => y.set([1, 2], 1))",
        ),
        ("var o = { get a() { return 1; } };", "Object.values(o)"),
        ("var o = { get a() { return 1; } };", "Object.entries(o)"),
        ("var o = { get a() { return 1; } };", "Object.assign({}, o)"),
        (
            "var p = new Proxy({}, { ownKeys() { return ['a']; } });",
            "Object.assign({}, p)",
        ),
        ("var o = { 0: 1 };", "Object.assign({}, o)[0]"),
        ("var m = new Map();", "Object.prototype.toString.call(m)"),
        (
            "class A { get [Symbol.toStringTag]() { return 'A'; } } var o = new A();",
            "o.toString()",
        ),
        ("", "Object.assign({}, 'ab')[1]"),
        (throws, "no(() => Object.assign(null, {}))"),
        (
            "class A extends Array {} var a = A.from([1, 2]);",
            "a.slice(1) instanceof A",
        ),
        (
            "var a = [1, 2]; a.constructor = { [Symbol.species]: function () { return { s: 1 }; } };",
            "a.slice(1).s",
        ),
        (
            "var a = [1, 2]; a[Symbol.isConcatSpreadable] = false;",
            "a.concat(3).length",
        ),
        ("var a = [1, , 3]; Array.prototype[1] = 'p';", "a.slice()"),
        ("var a = [1, , 3]; Array.prototype[1] = 'p';", "a.reverse()"),
        ("var a = ['a'], t = 'x'.repeat(65);", "a.includes(t)"),
        ("var o = { length: 2, 0: 1, at: [].at };", "o.at(0)"),
        (
            "var d = new Date(NaN), s = { getTime: d.getTime };",
            "typeof s.getTime",
        ),
        (
            "var d = new Date(0), o = { valueOf() { return 5; } };",
            "d.setUTCHours(o)",
        ),
        (
            "var y = new Uint8Array(2); y.buffer.transfer(); function no(f) { try { return f(); } catch (e) { return e.name; } }",
            "no(() => y.indexOf(0))",
        ),
        (
            "var y = new Uint8Array(2), o = { valueOf() { return 7; } };",
            "y.fill(o)[1]",
        ),
        (
            "class U extends Uint8Array {} var y = new U(2);",
            "y.slice(1) instanceof U",
        ),
        (
            "var y = new Uint8Array(2); Object.defineProperty(Uint8Array, Symbol.species, { value: Uint8Array, configurable: true });",
            "typeof y.slice(1)",
        ),
        (
            "var y = new Uint8Array(2); Object.defineProperty(Uint8Array, Symbol.species, { value: Uint8Array, configurable: true });",
            "typeof y.subarray(1)",
        ),
        (
            "var y = new Uint8Array(2); function no(f) { try { return f(); } catch (e) { return e.name; } }",
            "no(() => y.with(9, 1))",
        ),
        (
            "var y = new Uint8Array(2), o = { valueOf() { return 7; } };",
            "y.with(0, o)[0]",
        ),
        ("var y = new BigInt64Array(2);", "y.with(0, 1n)[0]"),
        (
            throws,
            "no(() => new DataView(new ArrayBuffer(1)).getInt32(0))",
        ),
    ] {
        let hits = hits_of(setup, call);
        if hits != 0 {
            bad.push(format!("{setup} {call}: {hits} hits"));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// A form that can allocate publishes the frame of its caller first: after the call, that function
/// reads objects that only its registers hold. A release build shows a missing `publish` (in a debug
/// build a handler leaves the values on the native stack, which the GC scans too), but not if the
/// function allocates before the call: that publishes its frame, so the caller makes the key `k`.
#[test]
fn a_form_that_allocates_keeps_the_values_of_the_caller() {
    let calls = [
        "c.set(i, 1)",
        "c.set(k, 1)",
        "c.clear()",
        "c.keys()",
        "c.entries().next()",
        "s.add(i)",
        "s.add(k)",
        "s.clear()",
        "s.values()",
        "s.entries().next()",
        "w.set(k, 1)",
        "ws.add(k)",
        "a.next()",
        "new Map()",
        "new WeakSet()",
    ];
    let mut src = String::from(WARM);
    for (n, call) in calls.iter().enumerate() {
        src += &format!(
            "function f{n}(o, k, c, s, w, ws, i, a) {{ var x = o.p, y = o.q; o.p = o.q = null; {call}; \
             return x.v + y[0].v; }}\n\
             var bad = 0; for (var r = 0; r < 5; r++) {{ \
             let c = new Map(), s = new Set(), w = new WeakMap(), ws = new WeakSet(); \
             for (let i = 0; i < 20; i++) {{ c.set(-1, i); s.add(-1); \
             if (f{n}({{ p: {{ v: i }}, q: [{{ v: 1 }}] }}, {{}}, c, s, w, ws, i, [1, 2].values()) !== i + 1) bad++; }} }} \
             print({n}, bad);\n"
        );
    }
    let want: Vec<String> = (0..calls.len()).map(|n| format!("{n} 0")).collect();
    let strides = if cfg!(debug_assertions) { 3..=3 } else { 1..=4 };
    for stress in strides {
        let (got, hits) = run(src.clone(), true, stress);
        assert_eq!(got, (want.clone(), None), "stress {stress}");
        assert!(hits > 100 * calls.len() as u64, "stress {stress}: {hits}");
    }
}

/// The answer is kept for a prototype until a prototype changes, so each change is asked for behind a true answer.
#[test]
fn the_members_of_a_view_are_plain_or_not() {
    let src = r#"
var T = Object.getPrototypeOf(Uint8Array.prototype), U = Uint8Array.prototype, names = ['length', 'byteLength', 'byteOffset', 'buffer'];
var bad = [], is = (what, v, want) => { for (var i = 0; i < 2; i++) if (isPlain(v) !== want) bad.push(what); };
var u = new Uint8Array(4), own = (k, d) => Object.defineProperty(new Uint8Array(4), k, d);
is('a view', u, true); is('a prototype', U, true); is('the one above', T, true); is('another type', new Float64Array(2), true); is('no bytes', new Int8Array(0), true);
is('undefined', undefined, false); is('a string', 'abc', false); is('an object', {}, false); is('an Array', [1], false); is('a DataView', new DataView(new ArrayBuffer(4)), false); is('a function', Uint8Array, false);
is('another property', own('x', { value: 1 }), true); is('frozen', Object.freeze(new Uint8Array(0)), true);
for (let k of names) {
  let real = Object.getOwnPropertyDescriptor(T, k), get = real.get;
  is('own value ' + k, own(k, { value: 4 }), false); is('own getter ' + k, own(k, { get: get }), false);
  for (let [p, name] of [[T, 'T'], [U, 'U']]) for (let [d, want, how] of [[{ value: 4 }, false, 'value'], [{ value: get }, false, 'the getter as a value'], [{ get: function() { return 4; } }, false, 'a getter'], [{ get: get }, true, 'the getter'], [{ get: undefined }, false, 'no getter'], [{ get: get, set: function() {} }, true, 'the getter and a setter'], [{ get: Object.getOwnPropertyDescriptor(T, names[(names.indexOf(k) + 1) % 4]).get }, false, 'the getter of another']]) {
    is('before', u, true);
    delete p[k]; Object.defineProperty(p, k, { configurable: true, ...d });
    is(name + '.' + k + ': ' + how, u, want); is(name + '.' + k + ', new: ' + how, new Uint8Array(1), want); is(name + '.' + k + ', from the prototype: ' + how, U, want);
    delete p[k]; if (p === T) { is('without ' + k, u, false); Object.defineProperty(T, k, real); }
    is('after', u, true);
  }
}
var other = createRealm(); is('another realm', new other.Uint8Array(3), true); is('the getters of another realm', Object.setPrototypeOf(new Uint8Array(3), other.Uint8Array.prototype), true);
class C extends Uint8Array {} var c = new C(3); is('a class', c, true); Object.defineProperty(C.prototype, 'length', { value: 2, configurable: true }); is('its length', c, false); delete C.prototype.length; is('no length', c, true); C.prototype.x = 1; is('another member', c, true);
is('no prototype', Object.setPrototypeOf(new Uint8Array(1), null), false); is('a plain prototype', Object.setPrototypeOf(new Uint8Array(1), {}), false); is('a proxy', Object.setPrototypeOf(new Uint8Array(1), new Proxy(U, {})), false);
var moved = new Uint8Array(1); is('moved', moved, true); Object.setPrototypeOf(moved, { __proto__: U, buffer: 1 }); is('moved', moved, false); Object.setPrototypeOf(moved, U); is('moved', moved, true);
Object.setPrototypeOf(U, { __proto__: T, byteOffset: 1 }); is('between', u, false); Object.setPrototypeOf(U, T); is('between', u, true);
// More prototypes in turn than places.
var many = Array.from({ length: 40 }, (_, i) => Object.setPrototypeOf(new Uint8Array(1), i % 2 ? { __proto__: U } : { __proto__: U, get length() { return 9; } }));
for (let r = 0; r < 3; r++) many.forEach((v, i) => is('one of many', v, i % 2 === 1));
// A class with many members, and with some of the getters of the engine of its own.
for (let n of [7, 8, 9, 40]) { let p = { __proto__: U }; for (let i = 0; i < n; i++) p['m' + i] = i; let v = Object.setPrototypeOf(new Uint8Array(2), p); is(n + ' members', v, true); for (let k of names) Object.defineProperty(p, k, { configurable: true, get: Object.getOwnPropertyDescriptor(T, k).get }); is(n + ' members and the getters', v, true); Object.defineProperty(p, 'buffer', { value: 1, configurable: true }); is(n + ' members and a buffer', v, false); delete p.buffer; is(n + ' members, no buffer', v, true); delete p.m0; is('fewer', v, true); }
// Two views in one question, of one shape and of others.
{ let two = (what, v, w, want) => { for (let i = 0; i < 2; i++) if (isPlain(v, w) !== want || isPlain(w, v) !== want) bad.push(what); }, v = new Uint8Array(1), w = new Uint8Array(2), f = new Float64Array(1); two('two', v, w, true); two('one twice', v, v, true); two('two types', v, f, true); two('and a value', v, 5, false); two('and an own length', v, own('length', { value: 1 }), false); two('and an own x', v, own('x', { value: 1 }), true);
  let d = (k) => { let b = new Uint8Array(1); for (let i = 0; i < 2000; i++) b['k' + i] = i; delete b.k5; if (k) Object.defineProperty(b, k, { value: 1 }); return b; }; two('two dictionaries', d(), d(), true); two('two dictionaries, one buffer', d(), d('buffer'), false); }
// A long chain of prototypes: the answer can be false, never true for a view with a getter of the program.
{ let p = U; for (let i = 0; i < 200; i++) p = Object.create(p); let v = Object.setPrototypeOf(new Uint8Array(1), p); is('200 prototypes', v, false); let q = { __proto__: U, get length() { return 1; } }; for (let i = 0; i < 40; i++) q = Object.create(q); is('a getter in a chain', Object.setPrototypeOf(new Uint8Array(1), q), false); }
// An Array and a String object have a length that is no stored property.
for (let [what, p] of [['an Array', []], ['a String', new String('ab')], ['a function', function(a) {}]]) { Object.setPrototypeOf(p, U); is(what + ' as a prototype', Object.setPrototypeOf(new Uint8Array(1), p), false); is('above it', Object.setPrototypeOf(new Uint8Array(1), Object.create(p)), false); is('itself', p, false); }
// A view that is a prototype itself, and one with a property that comes later.
{ let v = new Uint8Array(2), o = Object.create(v); is('a prototype view', v, true); v.x = 1; is('a prototype view', v, true); Object.defineProperty(v, 'length', { value: 1 }); is('a prototype view, own length', v, false); let w = new Uint8Array(2); is('w', w, true); w.a = 1; is('w.a', w, true); w.byteOffset = 5; is('no own byteOffset', w, true); Object.defineProperty(w, 'byteOffset', { value: 5 }); is('own byteOffset', w, false); let big = new Uint8Array(1); for (let i = 0; i < 2000; i++) big['k' + i] = i; delete big.k5; is('a dictionary', big, true); Object.defineProperty(big, 'buffer', { value: 5, configurable: true }); is('a dictionary with a buffer', big, false); delete big.buffer; is('a dictionary, no buffer', big, true); }
print(bad.join() || 'ok');
"#;
    for stress in [0, 23] {
        for on in [true, false] {
            let (got, _) = run(src.into(), on, stress);
            let want = ["ok".to_owned()];
            assert_eq!(got, (want.to_vec(), None), "stress {stress} {on}");
        }
    }
}
