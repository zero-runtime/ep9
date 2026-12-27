//! JS-level tests of getters and setters on warm sites (`ep9_vm` `accessor::direct_read`: a getter
//! that only reads a field of `this` is one load; `call::call_accessor`: the short call of the
//! others) and of private names in the `GetKeyedProperty` fast body (`ic::private::fast_load`).
//!
//! ```text
//!  o.x with a warm getter case
//!    body `return this.y` or `return this.#y`, and a cache has the load ─► the load   (plain)
//!    another receiver, field, shape, chain or getter                    ─► the call   (ways out)
//!    a getter that is no plain function, a primitive receiver, a setter ─► the call   (callees)
//!    a getter or setter that throws: the same message and stack lines, cold and warm  (throws)
//!  o.x and o.x = v of an object in dictionary mode: the entry that the site found last time, if it is
//!    still the one of `x`, else the search                                          (dictionary)
//!  o.x = v with a warm setter case, and getters of the engine                       (setter)
//!  code that runs once, so it has no case                                           (cold)
//! ```
//!
//! No expected line depends on the caches or on `N`, so the tests also pass on an engine without
//! them; the expected lines are those of node. That the fast paths run at all is checked by G0 here
//! and by the counts of `ep9_vm` `tests::accessor_ic` and `tests::private_ic`. Each script runs with a big `N` and no GC stress,
//! and with a small `N` and a collection before every allocation (every collection empties the
//! stub cache). Every run has a time guard.

use std::cell::RefCell;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompilerHooks, Cx, ExecOptions, Feedback, Isolate, IsolateConfig,
    JsResult, Local, TerminateHandle,
};

type Lines = Result<Vec<String>, String>;

/// Runs `f` on a thread with a big stack (debug builds have no tail calls). Panics if it does not
/// answer in `seconds`.
fn guarded(what: &str, seconds: u64, f: impl FnOnce() -> Lines + Send + 'static) -> Lines {
    let (tx, rx) = channel();
    let t = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .expect("a thread");
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(r) => {
            t.join().expect("no panic");
            r
        }
        Err(RecvTimeoutError::Timeout) => panic!("{what}: no answer in {seconds} s"),
        Err(RecvTimeoutError::Disconnected) => panic!("{what}: the script thread panicked"),
    }
}

/// What every script starts with: `T(f)` is the text of `f()` or of what it throws, and
/// `hot(f, o)` is the last of `N` results of `f(o)`.
const PRELUDE: &str = "\
function T(f) { try { return String(f()); } catch (e) { return e.constructor.name + ': ' + e.message; } }
function hot(f, o) { var r; for (var i = 0; i < N; i++) r = f(o); return r; }
";

/// What `print` wrote in a run of `text` in an isolate with the options `exec`.
fn run(text: &str, exec: ExecOptions, stress: bool) -> Lines {
    let unit = ep9_frontend::compile(
        text,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .map_err(|e| format!("compile error: {e:?}"))?;
    let heap = HeapConfig {
        gc_stress: u32::from(stress),
        verify_after_gc: stress,
        ..HeapConfig::default()
    };
    let config = IsolateConfig {
        heap,
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    iso.register_host_function("print", 1, print);
    iso.register_host_function("createRealm", 0, create_realm);
    iso.register_host_function("stop", 0, stop);
    STOP.with(|s| *s.borrow_mut() = Some(iso.terminate_handle()));
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
    let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    r.map(|_| out.clone()).map_err(|e| {
        if e.terminated {
            format!("terminated after {out:?}")
        } else {
            e.message
        }
    })
}

/// The compiler hooks: only `Function` compiles here.
static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: |_, _| unreachable!("no eval in these scripts"),
    compile_function: |kind, params, body| {
        ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
            .map_err(|e| CompileFailure::Internal(format!("{e:?}")))
    },
    compile_script: |_| unreachable!("no other script in these scripts"),
};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static STOP: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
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

/// `stop()`: asks this isolate to end the running script at its next poll.
fn stop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    STOP.with(|s| s.borrow().as_ref().expect("a handle").terminate());
    Ok(Local::undefined())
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

/// Runs `src` with `N` = 300 with and without type feedback records (only a run with none asks for
/// a private name in the fast body), then with `N` = 12 (past the 8 calls that make a feedback
/// vector) under GC stress. Each run must print `want`.
fn check(name: &'static str, src: &'static str, want: &[&str]) {
    let full = ExecOptions::jitless().feedback(Feedback::FULL);
    for (n, exec, stress, seconds) in [
        (300, full, false, 120),
        (300, ExecOptions::jitless(), false, 120),
        (12, ExecOptions::jitless(), true, 300),
    ] {
        let text = format!("var N = {n};\n{PRELUDE}{src}");
        let what = format!("{name} (N = {n}, GC stress {stress})");
        let got = guarded(&what, seconds, move || run(&text, exec, stress));
        assert_eq!(
            got,
            Ok(want.iter().map(|s| (*s).to_string()).collect()),
            "{what}"
        );
    }
}

/// G0: the bytecode of the two forms is what `accessor::direct_read` looks for. If this fails, the
/// frontend makes other code for them and the direct read never answers: give it the new form.
/// (`ep9_vm` `tests::accessor_ic` checks that it answers for this bytecode.)
#[test]
fn the_two_getter_forms_have_the_bytecode_of_the_direct_read() {
    use ep9_bytecode::Opcode;
    const SRC: &str = "class A { #p = 1; get p() { return this.#p; } get x() { return this.y; } }
var o = { get x() { return this.y; } }; Object.defineProperty(o, 'z', { get: function () { return this.y; } });";
    let unit = ep9_frontend::compile(
        SRC,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .expect("the script compiles");
    let u = unit.unit();
    let code = |body: &str| -> Vec<&[u8]> {
        let text =
            |f: &ep9_bytecode::Function| &SRC[f.source_start as usize..f.source_end as usize];
        let fns = u.functions.iter().filter(|f| text(f).ends_with(body));
        fns.map(|f| &f.bytecode[..]).collect()
    };
    // `this` is register -1. Code after the `Return` is never reached.
    const THIS: u8 = 0xFF;
    let named = code("{ return this.y; }");
    assert_eq!(named.len(), 3);
    for c in named {
        let want = [
            Opcode::GetNamedProperty as u8,
            THIS,
            c[2],
            c[3],
            Opcode::Return as u8,
        ];
        assert_eq!(c[..5], want);
    }
    let private = code("{ return this.#p; }");
    assert_eq!(private.len(), 1);
    for c in private {
        let (load, get) = (Opcode::LdaCurrentContextSlot, Opcode::GetKeyedProperty);
        let want = [
            load as u8,
            c[1],
            get as u8,
            THIS,
            c[4],
            Opcode::Return as u8,
        ];
        assert_eq!(c[..6], want);
    }
}

/// G1: getters of the two forms, on one shape, two, and many; the fields change; symbol and text
/// keys, `super`, and a getter of the global object.
#[test]
fn a_getter_that_reads_a_field_gives_what_the_call_gives() {
    check(
        "plain",
        r##"class A {
  #p = 1; _x = 2;
  constructor(p, x) { this.#p = p; this._x = x; }
  get p() { return this.#p; }
  get x() { return this._x; }
  get none() { return this.nothing; }
  get up() { return this.shared; }
  setX(v) { this._x = v; } setP(v) { this.#p = v; }
}
A.prototype.shared = 'on the prototype';
class B extends A { b = 1; get x2() { return this._x; } }
class L extends Array { get n() { return this.length; } }
var a = new A(3, 'x'), b = new B(4, 1.5);
function p(o) { return o.p; } function x(o) { return o.x; } function none(o) { return o.none; }
function up(o) { return o.up; } function star(o) { const v = o.x, w = o.p; return v + '/' + w; }
print(hot(p, a), hot(x, a), hot(none, a), hot(up, a), hot(star, a));
print(hot(p, b), hot(x, b), hot(none, b), hot(up, b), hot(star, b));
a.setX(null); a.setP(undefined); print(hot(p, a), hot(x, a), hot(star, a));
a.nothing = 7; print(hot(none, a), hot(none, b));
A.prototype.shared = 'changed'; print(hot(up, a), hot(up, b)); a.shared = 'own'; print(hot(up, a), hot(up, b));
var l = new L(); print(hot(o => o.n, l)); l.push(1, 2); print(hot(o => o.n, l));
// Many shapes at one site, and at the load inside the getter.
var many = []; for (var i = 0; i < 12; i++) { var o = new A(i, i * 2); if (i > 1) o['k' + i] = i; many.push(o); }
for (var k = 0, s = 0; k < 3 * N; k++) { var m = many[k % 12]; s = m.p * 100 + m.x; if (s !== (k % 12) * 102) print('WRONG', k, s); }
print('many', s === ((3 * N - 1) % 12) * 102);
// Symbol keys, string keys, super, and a getter of the global object.
var S = Symbol('s'); class K { constructor() { this.v = 5; } get [S]() { return this.v; } get str() { return this.v; } }
class K2 extends K { get [S]() { return super[S] + 1; } get str() { return super.str + 2; } }
var k1 = new K(), k2 = new K2(), key = 'str';
print(hot(o => o[S], k1), hot(o => o[key], k1), hot(o => o[S], k2), hot(o => o[key], k2), hot(o => o.str, k2));
globalThis._gg = 8; Object.defineProperty(globalThis, 'gg', { get() { return this._gg; }, configurable: true });
print(hot(() => gg, 0), hot(o => o.gg, globalThis), hot(o => o.gg, Object.create(globalThis)));"##,
        &[
            "3 x undefined on the prototype x/3",
            "4 1.5 undefined on the prototype 1.5/4",
            "undefined null null/undefined",
            "7 undefined",
            "changed changed",
            "own changed",
            "0",
            "2",
            "many true",
            "5 5 6 7 7",
            "8 8 8",
        ],
    );
}

/// G2: every way out of the direct read: another receiver, a proxy, a field that is an accessor or is
/// gone, dictionary mode, a new getter, own accessors of one shape, a changed prototype chain.
#[test]
fn every_way_out_of_the_direct_read_runs_the_getter() {
    check(
        "ways",
        r##"class G { #a = 1; constructor() { this._x = 2; } get a() { return this.#a; } get x() { return this._x; } static other = class { #a = 9; get a() { return this.#a; } }; }
var g = new G(), log = [];
function a(o) { return o.a; } function x(o) { return o.x; }
print(hot(a, g), hot(x, g));
// Another receiver: no private name, then one of another class.
print(T(() => hot(o => Reflect.get(G.prototype, 'a', o), {})));
print(T(() => hot(a, Object.create(g)))); print(T(() => a(G.prototype))); print(hot(a, new G.other()), a(g));
// A proxy as the receiver: its trap sees the load of the getter.
var pr = new Proxy(g, { get(t, k, r) { log.push(String(k)); return Reflect.get(t, k, r); } });
hot(o => { log = []; return o.x; }, pr); print(x(pr), log.slice(-2).join());
print(T(() => hot(a, pr)));
var plainProxy = new Proxy(g, {}); print(hot(x, plainProxy), T(() => a(plainProxy)));
// The field becomes an accessor, is removed, comes back; the object goes to dictionary mode.
var h = new G(); hot(x, h); Object.defineProperty(h, '_x', { get() { log.push('_x'); return 'acc'; }, configurable: true });
log = []; print(hot(x, h), log.length === N); delete h._x; print(hot(x, h)); h._x = 4; print(hot(x, h));
for (var i = 0; i < 40; i++) h['d' + i] = i; for (i = 0; i < 40; i += 2) delete h['d' + i]; print(hot(x, h), hot(a, h)); h._x = 5; print(x(h));
// A new getter for the same name, and none.
Object.defineProperty(G.prototype, 'x', { get() { return 'new ' + this._x; }, configurable: true }); print(hot(x, g));
Object.defineProperty(G.prototype, 'x', { get: undefined, set() {}, configurable: true }); print(hot(x, g));
Object.defineProperty(G.prototype, 'x', { get() { return this._x; }, configurable: true }); print(hot(x, g));
Object.defineProperty(G.prototype, 'x', { value: 'data', configurable: true }); print(hot(x, g));
// Own accessors: objects of one shape with other getters.
function own(f) { return Object.defineProperty({ v: 1, w: 2 }, 'x', { get: f, configurable: true, enumerable: true }); }
var o1 = own(function () { return this.v; }), o2 = own(function () { return this.w; }), o3 = own(function () { return this.v + this.w; });
for (i = 0, s = ''; i < N; i++) { var s = '' + x(o1) + x(o2) + x(o3); if (s !== '123') print('WRONG', s); } print(s);
// The prototype chain changes under a warm site.
var base = { get x() { return this.f; } }, mid = Object.create(base), top = Object.create(mid); top.f = 6; print(hot(x, top));
Object.defineProperty(mid, 'x', { get() { return -this.f; }, configurable: true }); print(hot(x, top)); delete mid.x; print(hot(x, top));
Object.setPrototypeOf(mid, { x: 'moved' }); print(hot(x, top)); top.x = 'own'; print(hot(x, top));"##,
        &[
            "1 2",
            "TypeError: Cannot read private member #a from an object whose class did not declare it",
            "TypeError: Cannot read private member #a from an object whose class did not declare it",
            "TypeError: Cannot read private member #a from an object whose class did not declare it",
            "9 1",
            "2 x,_x",
            "TypeError: Cannot read private member #a from an object whose class did not declare it",
            "2 TypeError: Cannot read private member #a from an object whose class did not declare it",
            "acc true",
            "undefined",
            "4",
            "4 1",
            "5",
            "new 2",
            "undefined",
            "2",
            "data",
            "123",
            "6",
            "-6",
            "6",
            "moved",
            "own",
        ],
    );
}

/// G3: getters and setters that are no plain function, and primitive receivers.
#[test]
fn a_getter_or_setter_of_every_kind_of_function() {
    check(
        "callee",
        r##"function x(o) { return o.x; }
function on(get, extra) { return Object.assign(Object.defineProperty({}, 'x', { get, set: undefined, configurable: true }), extra); }
class C { constructor() { return this.y; } } class D extends C { constructor() { return super(); } }
print(T(() => hot(x, on(C, { y: 1 })))); print(T(() => hot(x, on(D, { y: 1 }))));
var gen = on(function* () { return this.y; }, { y: 1 }); print(hot(x, gen) !== x(gen), hot(x, gen).next().value);
var as = on(async function () { return this.y; }, { y: 1 }); print(hot(x, as) instanceof Promise, x(as) !== x(as));
print(hot(x, on(function () { return this.y; }.bind({ y: 'bound' }), { y: 1 })));
var calls = 0, pf = new Proxy(function () { return this.y; }, { apply(t, th, args) { calls++; return Reflect.apply(t, th, args) + ':' + args.length; } });
print(hot(x, on(pf, { y: 1 })), calls === N);
print(hot(x, on(Object.prototype.valueOf, { y: 1 })).y, T(() => hot(x, on(Map.prototype.get, {}))).slice(0, 10));
print(hot(x, on(() => this === globalThis, {})), hot(x, on(function () { return this.y; }, { y: 'F' })));
print(hot(x, on(function (p, q) { return this.y + ',' + p + ',' + q + ',' + arguments.length; }, { y: 1 })));
print(hot(x, on(function () { return new.target; }, {})), hot(x, on(function f() { return f.name + typeof this; }, {})));
// A primitive receiver: a wrapper in sloppy code, the value in strict code.
var last; Object.defineProperty(Number.prototype, 'x', { get() { last = this; return this.y; }, configurable: true }); Number.prototype.y = 'num';
print(hot(x, 5), typeof last, last instanceof Number);
Object.defineProperty(Number.prototype, 'x', { get() { 'use strict'; return this; }, configurable: true }); print(hot(x, 5), typeof x(5));
Object.defineProperty(Number.prototype, 'x', { get() { return this; }, configurable: true }); print(typeof hot(x, 5), x(5) === x(5));
Object.defineProperty(String.prototype, 'x', { get() { return this.length; }, configurable: true }); print(hot(x, 'four'));
Object.defineProperty(String.prototype, 'x', { get() { 'use strict'; return this.length; }, configurable: true }); print(hot(x, 'fives'));
Object.defineProperty(Boolean.prototype, 'x', { get() { return this.y; }, configurable: true }); print(hot(x, true));
print(T(() => hot(x, undefined))); print(T(() => hot(x, null)));
// Setters: one argument, the result is not used, a setter of the same warm site, errors.
function setx(o) { return (o.x = o.n) === o.n; }
var got = []; var so = Object.defineProperty({ n: { id: 1 } }, 'x', { set(v, w) { got.push(v === this.n, w, arguments.length); return { no: 1 }; }, configurable: true });
print(hot(setx, so), got.length === 3 * N, got.slice(-3).join());
print(T(() => hot(setx, Object.defineProperty({ n: 1 }, 'x', { set: C, configurable: true }))));
print(hot(setx, Object.defineProperty({ n: 1 }, 'x', { get() { return 1; }, configurable: true })), T(() => { 'use strict'; hot(o => { o.x = 1; }, Object.defineProperty({}, 'x', { get() { return 1; } })); }));
Object.defineProperty(Number.prototype, 'x', { set(v) { last = typeof this + v; }, configurable: true }); (5).x = 1; for (var i = 0; i < N; i++) (5).x = i; print(last === 'object' + (N - 1));
// Class constructors that ran before, so they have a feedback vector, and with a cached load of
// their body for this receiver: the call still throws.
class W { constructor() { return this.y; } } W.prototype.y = 5; Object.defineProperty(W.prototype, 'x', { get: W });
class X { static #p = 1; constructor() { return this.#p; } static p(o) { return o.#p; } } Object.defineProperty(X, 'x', { get: X });
class V { constructor(v) { this.z = v; } } var w; for (var i = 0; i < 50; i++) { w = new W(); new V(1); T(() => new X()); }
print(w.y, T(() => hot(x, w)), T(() => Reflect.get(w, 'x'))); print(hot(X.p, X), T(() => hot(x, X)));
var plain = function () { return this.y; }, put = function (v) { this.z = v; };
function both(set) { return Object.defineProperty({ n: 1, z: 0 }, 'x', { get: plain, set, configurable: true }); }
var b1 = both(put), b2 = both(V); print(hot(setx, b1), b1.z, T(() => hot(setx, b2)), b2.z);"##,
        &[
            "TypeError: Class constructor C cannot be invoked without 'new'",
            "TypeError: Class constructor D cannot be invoked without 'new'",
            "true 1",
            "true true",
            "bound",
            "1:0 true",
            "1 TypeError:",
            "true F",
            "1,undefined,undefined,0",
            "undefined fobject",
            "num object true",
            "5 number",
            "object false",
            "4",
            "5",
            "undefined",
            "TypeError: Cannot read properties of undefined (reading 'x')",
            "TypeError: Cannot read properties of null (reading 'x')",
            "true true true,,1",
            "TypeError: Class constructor C cannot be invoked without 'new'",
            "true TypeError: Cannot set property x of #<Object> which has only a getter",
            "true",
            "5 TypeError: Class constructor W cannot be invoked without 'new' TypeError: Class constructor W cannot be invoked without 'new'",
            "1 TypeError: Class constructor X cannot be invoked without 'new'",
            "true 1 TypeError: Class constructor V cannot be invoked without 'new' 0",
        ],
    );
}

/// G4: errors thrown in a getter or a setter: the message and the function names of the stack are
/// the same on a cold and on a warm site; `finally`, and a getter that reads itself.
#[test]
fn errors_in_a_getter_keep_their_stack_lines() {
    check(
        "throws",
        r##"class E1 { #q = 1; constructor(t) { this.t = t; }
  get bad() { if (this.t) throw new Error('from the getter'); return 1; }
  get deep() { return this.inner; }
  get inner() { if (this.t) null.zip; return 2; }
  get q() { return this.#q; }
  set bad(v) { if (this.t) throw new RangeError('from the setter'); }
  get loop1() { return this.loop2; } get loop2() { return this.loop1; } }
// The message, then the function names of the stack lines up to `at`.
function lines(f) { try { f(); return 'no throw'; } catch (e) { var l = e.stack.split('\n').slice(1).map(l => l.trim().replace(/^at /, '').replace(/ \(.*/, '')).filter(l => !/:\d+$/.test(l)); return e.message + ' | ' + l.slice(0, l.indexOf('at')).join(' < '); } }
function at(f) { return lines(f); }
function bad(o) { return o.bad; } function deep(o) { const v = o.deep; return v; } function q(o) { return o.q; } function set(o) { o.bad = 1; }
var ok = new E1(0), no = new E1(1), fake = Object.create(E1.prototype);
var cold = [at(() => bad(no)), at(() => deep(no)), at(() => q(fake)), at(() => set(no))];
hot(bad, ok); hot(deep, ok); hot(q, ok); hot(set, ok);
var warm = [at(() => bad(no)), at(() => deep(no)), at(() => q(fake)), at(() => set(no))];
for (var i = 0; i < 4; i++) { print(cold[i]); print(cold[i] === warm[i]); }
// The getter catches, the caller goes on; finally blocks and the operands around the load.
var c = { t: 0, get v() { try { if (this.t) throw 1; return 'a'; } catch (e) { return 'caught ' + e; } finally { fin++; } } }, fin = 0;
function around(o) { var l = 'l' + 1; return l + o.v + o.v + l; } print(hot(around, c), fin === 2 * N); c.t = 1; print(hot(around, c));
// A getter that reads itself: a RangeError each time, and the site works after it.
print(T(() => { try { hot(o => o.loop1, ok); } catch (e) { return e instanceof RangeError; } }), T(() => { try { hot(o => o.loop2, ok); } catch (e) { return e instanceof RangeError; } }));
Object.defineProperty(ok, 'loop1', { value: 'end' }); print(hot(o => o.loop2, ok), hot(o => o.loop1, no.t ? ok : no));"##,
        &[
            "from the getter | get bad < bad < lines",
            "true",
            "Cannot read properties of null (reading 'zip') | get inner < get deep < deep < lines",
            "true",
            "Cannot read private member #q from an object whose class did not declare it | get q < q < lines",
            "true",
            "from the setter | set bad < set < lines",
            "true",
            "l1aal1 true",
            "l1caught 1caught 1l1",
            "true true",
            "end end",
        ],
    );
}

/// K1: private names at a keyed load: right and wrong receivers, all kinds of objects, two
/// evaluations of one class, more shapes than one entry can hold; and the other keys.
#[test]
fn private_names_and_other_keys_at_a_keyed_load() {
    check(
        "keys",
        r##"// Private names and other keys at GetKeyedProperty: the fast body, its misses, and the errors.
class P {
  #a = 1; #b = 'b'; static #n = 0; static #s = 10;
  constructor(b) { if (b !== undefined) this.#b = b; }
  get ab() { return this.#a + this.#b; } sum() { return this.#b + this.#a + this.#b; }
  static of(o) { return o.#b; } static has(o) { return #b in o; } static next() { return P.#n++ + P.#s; }
  set(v) { this.#b = v; return this.#b; }
}
class Q extends P { #b = 'q'; own() { return this.#b; } } class R extends class { constructor(o) { return o; } } { #c = 'c'; static of(o) { return o.#c; } }
var p = new P(), q = new Q(2); print(hot(o => o.ab, p), hot(o => o.sum(), p), hot(o => o.ab, q), hot(o => o.own(), q), hot(P.of, q));
print(hot(P.next, 0) === N + 9, P.next() === N + 10);
print(hot(o => o.set(i => 1).length, p), hot(o => o.set(null), p), hot(P.of, p));
for (var w of [{}, [], 'str', 5, true, Symbol.iterator, () => 1, new Proxy(p, {}), Object.create(p)]) print(T(() => hot(P.of, w)), P.of(q));
print(T(() => P.of(null))); print(T(() => P.of(undefined)));
// A private name on an array, a function, a proxy, a frozen object and an object in dictionary mode.
var arr = new R([1, 2]), fn = new R(function () {}), px = new R(new Proxy({}, {})), fr = Object.freeze(new R({})), di = {}; for (var i = 0; i < 40; i++) di['k' + i] = i; for (i = 3; i < 33; i++) delete di['k' + i]; new R(di);
print(hot(R.of, arr), hot(R.of, fn), hot(R.of, px), hot(R.of, fr), hot(R.of, di)); print(hot(o => o[1] + o.length, arr));
// Two evaluations of one class: other private names at one site.
function mk() { return class { #v; constructor(v) { this.#v = v; } static of(o) { return o.#v; } }; }
var M1 = mk(), M2 = mk(), m1 = new M1(1), m2 = new M2(2); print(hot(M1.of, m1), hot(M2.of, m2), T(() => M1.of(m2)), T(() => M2.of(m1)), M1.of(m1));
// Many shapes, so entries of the table push each other out.
var many = []; for (var i = 0; i < 60; i++) { var o = {}; for (var j = 0; j <= i % 30; j++) o['f' + i + '_' + j] = j; many.push(new R(o)); }
for (var k = 0, n = 0; k < 4; k++) for (var o of many) if (R.of(o) === 'c') n++; print(n);
// Symbol and text keys at one site with private names around it.
var S = Symbol('s'), ob = { [S]: 1, a: 2, __proto__: { [S]: 3, z: 4 } }; function get(o, k) { return o[k]; }
for (var i = 0, t = 0; i < N; i++) t = get(ob, S) + ',' + get(ob, 'a') + ',' + get(ob, 'z') + ',' + get(ob, 'none') + ',' + get([7, , 9], 1) + ',' + get([7, 8], 1) + ',' + get('abc', 1) + ',' + get('abc', Symbol.iterator).name; print(t);
delete ob[S]; print(get(ob, S)); print(T(() => get(undefined, S))); print(T(() => get(null, 'a')));
// An own symbol key: each way out of its cached case.
var g1 = { [S]: 1 }, seen = []; function sy(o) { return o[S]; } S = Symbol('t'); g1[S] = 2;
seen.push(hot(sy, g1)); g1[S] = 'new'; seen.push(sy(g1)); Object.defineProperty(g1, S, { get() { return 'getter'; }, configurable: true });
seen.push(hot(sy, g1)); delete g1[S]; seen.push(hot(sy, g1)); var c1 = { __proto__: { [S]: 'up' } }; seen.push(hot(sy, c1)); c1[S] = 'own';
seen.push(sy(c1), hot(sy, Object.freeze({ [S]: 'frozen' }))); var ar = [1], fu = function () {}; ar[S] = 'arr'; fu[S] = 'fun'; di[S] = 'dict';
seen.push(hot(sy, ar), hot(sy, fu), hot(sy, di), hot(sy, new Proxy(ar, {})), hot(sy, new Proxy({}, { get: (t, k) => typeof k })), S in ar, hot(o => o[Symbol.iterator].name, ar));
class SG { constructor() { this[S] = 'by getter'; } get v() { return this[S]; } } seen.push(hot(o => o.v, new SG()), hot(o => o.v, { __proto__: SG.prototype }));
print(seen.map(String).join());
// Own accessors with a symbol key on fast shapes, and a getter `return this[symbol]` over them.
(() => { const s = Symbol('own'), mk = v => ({ a: v, get [s]() { return this.a + '!'; } }), only = v => ({ a: v, set [s](z) {} }), a = mk(1), b = mk(2);
class G { get v() { return this[s]; } } var by = o => o[s], v = o => o.v, g = o => Object.setPrototypeOf(o, G.prototype);
print(hot(by, a), hot(by, b), by(a), hot(by, only(1)), hot(v, g({ [s]: 'data' })), hot(v, g(mk(3))), hot(v, g(only(4))), hot(v, g({ a: 5 })));
// A symbol of the prototype and a missing one; then an own one; then the prototype changes.
var proto = { [s]: 'up' }, low = Object.create(proto), none = Object.create(null); print(hot(by, low), hot(by, none), hot(by, [1]), hot(by, () => 1));
low[s] = 'own'; print(hot(by, low)); delete low[s]; proto[s] = 'new'; print(hot(by, low)); delete proto[s]; print(hot(by, low)); Object.prototype[s] = 'top'; print(hot(by, low), hot(by, [1]), hot(by, none)); delete Object.prototype[s]; print(hot(by, low)); })();
for (var n of ['Math', 'JSON', 'Reflect', 'Atomics']) seen.push(hot(o => o[Symbol.toStringTag], globalThis[n])); print(seen.slice(-4).join(), hot(o => o[Symbol.iterator], Math));"##,
        &[
            "1b b1b 3 q 2",
            "true true",
            "1 null null",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read private member #b from an object whose class did not declare it 2",
            "TypeError: Cannot read properties of null (reading '#b')",
            "TypeError: Cannot read properties of undefined (reading '#b')",
            "c c c c c",
            "4",
            "1 2 TypeError: Cannot read private member #v from an object whose class did not declare it TypeError: Cannot read private member #v from an object whose class did not declare it 1",
            "240",
            "1,2,4,undefined,undefined,8,b,[Symbol.iterator]",
            "3",
            "TypeError: Cannot read properties of undefined (reading 'Symbol(s)')",
            "TypeError: Cannot read properties of null (reading 'a')",
            "2,new,getter,undefined,up,own,frozen,arr,fun,dict,arr,symbol,true,values,by getter,undefined",
            "1! 2! 1! undefined data 3! undefined undefined",
            "up undefined undefined undefined",
            "own",
            "new",
            "undefined",
            "top top undefined",
            "undefined",
            "Math,JSON,Reflect,Atomics undefined",
        ],
    );
}

/// G5: a getter and a setter of another realm: the plain field read gives the same value, and any
/// other body runs in its own realm (the Array and the error it makes are of that realm).
#[test]
fn a_getter_of_another_realm_runs_in_its_realm() {
    check(
        "realms",
        r##"var R = createRealm();
var o = { y: 1, get here() { return [this.y]; } };
Object.defineProperty(o, 'plain', { get: R.Function('return this.y') });
Object.defineProperty(o, 'array', { get: R.Function('return [this.y]') });
Object.defineProperty(o, 'bad', { get: R.Function('return this.y.z.w') });
Object.defineProperty(o, 'put', { set: R.Function('v', 'this.y = [v]') });
var a = hot(o => o.array, o), b = hot(o => o.here, o);
print(hot(o => o.plain, o), a instanceof R.Array, a instanceof Array, b instanceof Array, a[0], b[0]);
function kind(e) { return (e instanceof R.TypeError) + ',' + (e instanceof TypeError); }
print(hot(o => { try { return o.bad; } catch (e) { return kind(e); } }, o), hot(o => { try { return null.x; } catch (e) { return kind(e); } }, o));
hot(o => { o.put = 7; }, o); print(o.y instanceof R.Array, o.y instanceof Array, o.plain[0], o.array.length);"##,
        &[
            "1 true false true 1 1",
            "true,false false,true",
            "true false 7 1",
        ],
    );
}

/// G6: a request to stop the script ends a warm getter and a warm setter that do not return, and no
/// `catch` or `finally` of the script sees it.
#[test]
fn a_stop_request_ends_a_getter_and_a_setter() {
    const SRC: &str = "\
var on = false;
class C {
  y = 1;
  get spin() { if (on) { stop(); for (;;) {} } return this.y; }
  set spin(v) { if (on) { stop(); for (;;) {} } this.y = v; }
}
var c = new C();
function f(o) { try { ACCESS } catch (e) { print('caught'); } finally { if (on) print('finally'); } }
for (var i = 0; i < 300; i++) f(c);
print('warm'); on = true; f(c); print('after');
";
    for access in ["o.spin;", "o.spin = 2;"] {
        let text = SRC.replace("ACCESS", access);
        let got = guarded(access, 120, move || {
            run(&text, ExecOptions::jitless(), false)
        });
        assert_eq!(
            got,
            Err("terminated after [\"warm\"]".to_string()),
            "{access}"
        );
    }
}

/// G5: objects in dictionary mode at a warm site (`ep9_vm` `props::dict_guess`): the entry moves, is
/// gone, comes back, is one of another table, is an accessor, is read-only or a lazy global; and the
/// kinds that have names in no table.
#[test]
fn a_warm_site_reads_and_writes_the_right_entry_of_a_dictionary() {
    check(
        "dictionary",
        r##"function load(o) { return o.x; } function store(o) { o.x = o.n; return o.x; } function strict(o) { 'use strict'; o.x = o.n; return o.x; }
// A delete that is not of the last property: the object goes to dictionary mode.
function dict(o) { o.gone = 1; o.end = 2; delete o.gone; return o; }
// The entry moves, goes away and comes back, in a small table and in one with an index.
var d = dict({ a: 1, b: 2, x: 3 }); print(hot(load, d)); delete d.a; print(load(d), hot(load, d)); delete d.b; print(load(d)); delete d.x; print(load(d), hot(load, d));
d.x = 4; print(load(d), hot(load, d)); for (var i = 0; i < 30; i++) d['k' + i] = i; print(load(d), hot(load, d)); for (i = 0; i < 30; i += 2) delete d['k' + i]; print(load(d), hot(load, d));
delete d.x; print(load(d)); d.x = 5; print(load(d), hot(load, d)); for (i = 1; i < 30; i += 2) delete d['k' + i]; print(load(d), hot(load, d));
// One site, objects with the name at other places, with a small, a large and no table; a value that is the text of the name.
var big = dict({}); for (i = 0; i < 20; i++) big['m' + i] = 'x'; big.x = 'big';
var none = dict({}); delete none.end; var bare = Object.assign(Object.create(null), { x: 1, y: 'x' }); delete bare.x;
var all = [dict({ x: 'first' }), dict({ y: 'x', z: 'x', x: 'third' }), big, none, bare, dict({ y: 'x' }), dict(Object.create({ x: 'up' })), dict(Object.create(dict({ q: 1, x: 'up2' }))), { x: 'plain' }];
for (var k = 0, s = ''; k < 9 * N; k++) { if (k % 9 === 0) s = ''; s += load(all[k % 9]) + ' '; } print(s);
Object.prototype.x = 'top'; print(load(none), load(all[5]), load(bare)); delete Object.prototype.x; print(load(none));
// Accessors in the table: the getter, another one, none, and data again at the same entry.
var log = 0, acc = dict({ a: 1, n: 9 }); Object.defineProperty(acc, 'x', { get() { log++; return this.a; }, configurable: true, enumerable: true });
print(hot(load, acc), log === N); Object.defineProperty(acc, 'x', { get() { return 'other ' + this.n; } }); print(load(acc), hot(load, acc));
Object.defineProperty(acc, 'x', { get: undefined }); print(load(acc), hot(load, acc)); Object.defineProperty(acc, 'x', { value: 'data' }); print(load(acc), hot(load, acc), hot(store, acc));
Object.defineProperty(acc, 'x', { get() { throw new RangeError('in the getter'); } }); print(T(() => load(acc)), T(() => hot(load, acc)));
// Stores: a plain one, a read-only property, a setter, no setter, a new key, a frozen object.
var w = dict({ a: 1, x: 0, n: 7 }); print(hot(store, w), hot(strict, w)); w.n = 8; print(store(w), strict(w)); Object.defineProperty(w, 'x', { writable: false }); w.n = 10;
print(hot(store, w), T(() => hot(strict, w)), T(() => strict(w)), w.x); Object.defineProperty(w, 'x', { writable: true }); print(store(w), strict(w));
log = 0; Object.defineProperty(w, 'x', { set(v) { log += v; }, get() { return 'got ' + this.n; } }); print(hot(store, w), hot(strict, w), log === 20 * N);
Object.defineProperty(w, 'x', { set: undefined }); print(hot(store, w), T(() => hot(strict, w))); delete w.x; print(hot(store, w), Object.keys(w).join()); delete w.x; Object.preventExtensions(w); print(hot(store, w), T(() => strict(w)));
var up = dict(Object.create({ set x(v) { this.y = v; }, get x() { return 'up ' + this.y; } })); up.n = 3; print(hot(store, up), hot(strict, up), Object.keys(up).join());
var fr = Object.freeze(dict({ x: 1, n: 2 })); print(hot(store, fr), T(() => hot(strict, fr)));
for (k = 0, s = ''; k < 4 * N; k++) { if (k % 4 === 0) s = ''; var t = [w, up, acc, all[1]][k % 4]; t.n = k; s += T(() => store(t)) + ' '; } print(s === 'undefined up ' + (k - 3) + ' RangeError: in the getter ' + (k - 1) + ' ');
// A constructor whose prototype property is made read-only, as compiled classes have it.
function C() {} C.prototype.on = function () { return C.mask2; }; Object.defineProperty(C, 'prototype', { writable: false }); C.mask1 = 1; C.mask2 = 2; C.mask3 = 4;
print(hot(o => o.mask1 + o.mask2 + o.mask3, C), hot(o => o.on(), new C()), hot(o => o.prototype, C) === C.prototype, hot(o => o.name + o.length, C)); C.mask2 = 20; print(new C().on());
function F() {} dict(F); print(hot(o => o.prototype, F) === F.prototype, F.prototype.constructor === F, hot(o => o.call, F) === Function.prototype.call); F.prototype = 5; print(hot(o => o.prototype, F));
// Kinds with own names that are in no table: an array, a String object, an arguments object, a typed array, a proxy, the global object.
var ar = dict([1, 2]); print(hot(o => o.length, ar), hot(o => { o.length = 1; return o.length; }, ar), ar.end); var so = dict(new String('four')); print(hot(o => o.length, so), T(() => hot(o => { 'use strict'; o.length = 1; }, so)).slice(0, 9));
var ag = dict((function () { return arguments; })(1, 2)); print(hot(o => o.length, ag), hot(o => { o.length = 9; return o.length; }, ag), hot(o => o.end, ag)); var ta = dict(new Uint8Array(3)); print(hot(o => o.length, ta), hot(o => o.end, ta));
var seen = 0, px = new Proxy(dict({ x: 1, n: 2 }), { get(t, k, r) { seen++; return Reflect.get(t, k, r); } }); print(hot(load, px), seen === N, hot(store, px));
var g = globalThis; g.t1 = 1; g.t2 = 2; delete g.t1; print(hot(o => o.t2, g), typeof hot(o => o.Reflect, g), hot(o => o.Reflect, g) === Reflect, hot(() => t2, 0)); Object.defineProperty(g, 't2', { get() { return 'gt'; }, configurable: true }); print(hot(o => o.t2, g), hot(() => t2, 0)); delete g.t2; print(hot(o => o.t2, g), T(() => t2), hot(() => typeof t2, 0));
// Values made at the first read: the `prototype` of a function, `Intl` of a new realm; the site is warm from other objects of the same layout.
var fs = [], made = o => o.prototype; for (i = 0; i < N; i++) fs.push(dict(function () {})); for (i = 0, ok = 0; i < N; i++) { var p = made(fs[i]); ok += p.constructor === fs[i] && p === made(fs[i]); } print(ok === N);
// The same with a prototype that has the names too: the own value wins, though no table has it.
var below = { prototype: 'wrong', length: 'wrong' }, len = o => o.length; for (i = 0, ok = 0; i < N; i++) { var f = Object.setPrototypeOf(dict(function () {}), below), sw = Object.setPrototypeOf(dict(new String('four')), below); ok += made(f).constructor === f && len(sw) === 4; } print(ok === N);
// `Intl` of this realm, not read before, at a site that knows the layout (from `dict`) and the place (from the other realm).
var r1 = dict(createRealm()), here = o => o.Intl; dict(globalThis); hot(here, dict({ y: 1 })); print(typeof hot(here, r1)); print(typeof here(globalThis), here(globalThis) === Intl, here(globalThis) === here(r1), typeof here(globalThis).NumberFormat);
var intl = o => o.Intl; print(typeof hot(intl, r1)); for (i = 0; i < 3; i++) { var r2 = createRealm(), it = intl(r2); print(typeof it, it === intl(r2), it !== intl(r1), typeof it.NumberFormat); }
// A site that found an entry far down, then tables of one entry.
var deep = dict({}); for (i = 0; i < 60; i++) deep['d' + i] = i; deep.x = 'deep'; for (i = 0, s = ''; i < N; i++) { s = load(deep); var one = { gone: 1, x: i }; delete one.gone; s += load(one); } print(s === 'deep' + (N - 1));"##,
        &[
            "3",
            "3 3",
            "3",
            "undefined undefined",
            "4 4",
            "4 4",
            "4 4",
            "undefined",
            "5 5",
            "5 5",
            "first third big undefined undefined undefined up up2 plain ",
            "top top undefined",
            "undefined",
            "1 true",
            "other 9 other 9",
            "undefined undefined",
            "data data data",
            "RangeError: in the getter RangeError: in the getter",
            "7 7",
            "8 8",
            "8 TypeError: Cannot assign to read only property 'x' of object '#<Object>' TypeError: Cannot assign to read only property 'x' of object '#<Object>' 8",
            "10 10",
            "got 10 got 10 true",
            "got 10 TypeError: Cannot set property x of #<Object> which has only a getter",
            "10 a,n,end,x",
            "undefined TypeError: Cannot add property x, object is not extensible",
            "up 3 up 3 end,n,y",
            "1 TypeError: Cannot assign to read only property 'x' of object '#<Object>'",
            "true",
            "7 2 true C0",
            "20",
            "true true true",
            "5",
            "2 1 2",
            "4 TypeError",
            "2 9 2",
            "3 2",
            "1 true 2",
            "2 object true 2",
            "gt gt",
            "undefined ReferenceError: t2 is not defined undefined",
            "true",
            "true",
            "object",
            "object true false function",
            "object",
            "object true true function",
            "object true true function",
            "object true true function",
            "true",
        ],
    );
}

/// G6: warm stores that call a setter (`ep9_vm` `ic::setter`), with a chain that changes and with
/// setters of every kind; and getters of the engine, called as host functions.
#[test]
fn a_warm_store_calls_the_setter_of_the_chain_as_it_is_now() {
    check(
        "setter",
        r##"function store(o) { return (o.x = o.n) === o.n; } function strict(o) { 'use strict'; return (o.x = o.n) === o.n; } function get(o) { return o.x; }
var log = []; function said() { var r = log.length + ':' + log.slice(-2).join(); log = []; return r; }
class A { constructor(n) { this.n = n; } set x(v) { log.push('A' + v); return 'not used'; } get x() { return 'g' + this.n; } }
class B extends A { b = 1; } class E extends A { e = 1; set x(v) { log.push('E' + v); super.x = v; } get x() { return super.x + 'E'; } }
var a = new A(1), b = new B(2), e = new E(3); print(hot(store, a), hot(strict, a), said() === 2 * N + ':A1,A1');
for (var i = 0, ok = 0; i < 3 * N; i++) ok += store([a, b, e][i % 3]); print(ok === 3 * N, said() === 4 * N + ':E3,A3', hot(get, a), hot(get, b), hot(get, e));
// The chain changes under a warm store: another setter, none, a data property, an own property, a new prototype.
Object.defineProperty(A.prototype, 'x', { set(v) { log.push('new' + v); } }); print(store(a), said(), hot(store, a), log.length === N, get(a)); log = [];
Object.defineProperty(A.prototype, 'x', { set: undefined }); print(hot(store, a), said(), T(() => hot(strict, a)).slice(0, 9));
Object.defineProperty(A.prototype, 'x', { value: 'data', writable: false }); print(hot(store, a), get(a), T(() => strict(a)).slice(0, 9)); Object.defineProperty(A.prototype, 'x', { writable: true }); print(hot(store, a), get(a), Object.keys(a).join());
var base = { set x(v) { log.push('base' + v); } }, mid = Object.create(base), top = Object.create(mid); top.n = 5; print(hot(store, top), said() === N + ':base5,base5');
Object.defineProperty(mid, 'x', { set(v) { log.push('mid' + v); }, configurable: true }); print(store(top), said()); delete mid.x; print(store(top), said()); Object.setPrototypeOf(mid, { set x(v) { log.push('moved' + v); } }); print(store(top), said(), hot(store, top), said() === N + ':moved5,moved5');
mid.gone = 1; mid.end = 2; delete mid.gone; print(hot(store, top), said() === N + ':moved5,moved5'); Object.setPrototypeOf(mid, null); print(hot(store, top), said(), top.x);
// A setter that throws, that changes its own object, and that stores through the same site again.
var bad = { n: 1, set x(v) { throw new RangeError('no ' + v); } }; print(T(() => hot(store, bad)), T(() => store(bad)));
var turn = { n: 1, set x(v) { Object.defineProperty(this, 'x', { value: v + 1, writable: true }); } }; print(hot(store, turn), turn.x);
var deep = { n: 3, set x(v) { log.push(v); if (v > 0) { this.n = v - 1; strict(this); } } }; print(store(deep), said(), (deep.n = 2, hot(store, deep)), log.length === N + 2); log = [];
// Setters of every kind of function; a primitive receiver.
function on(set) { return Object.defineProperty({ n: 4 }, 'x', { set, configurable: true }); }
print(hot(store, on(function (v) { log.push(this.n + v); }.bind({ n: 'bound' }))), said() === N + ':bound4,bound4', T(() => hot(store, on(class {}))).slice(0, 9));
print(hot(store, on(new Proxy(function (v) { log.push('target' + v); }, {}))), said() === N + ':target4,target4', hot(store, on(v => log.push('arrow' + v))), said() === N + ':arrow4,arrow4');
var arr = on(Array.prototype.push); print(hot(store, arr), arr.length === N, arr[N - 1]); print(hot(store, on(async v => { log.push('async' + v); })), said() === N + ':async4,async4', hot(store, on(function* (v) { log.push('never'); })), said());
Object.defineProperty(Number.prototype, 'x', { set(v) { 'use strict'; log.push(typeof this + v); }, configurable: true }); for (i = 0; i < N; i++) (5).x = i; print(said() === N + ':number' + (N - 2) + ',number' + (N - 1));
// Getters of the engine: the usual receiver, a wrong one, another function object as the getter of an own property.
var m = new Map([[1, 2]]), st = new Set([1, 2, 3]), size = o => o.size; print(hot(size, m), hot(size, st)); m.set(5, 6); st.clear(); print(size(m), size(st), hot(size, m), hot(size, st));
print(T(() => hot(size, Object.create(m))).slice(0, 9)); print(T(() => size(Set.prototype)).slice(0, 9)); print(T(() => hot(size, Object.create(Set.prototype))).slice(0, 9)); class M2 extends Map { get size() { return super.size + 100; } } print(hot(size, new M2([[1, 1]])));
var other = { get y() { return 1; } }; Object.defineProperty(other, 'size', { get: Object.getOwnPropertyDescriptor(Map.prototype, 'size').get }); print(T(() => hot(size, other)).slice(0, 9));
print(hot(o => o.flags + o.source + o.global, /a+/gi), hot(o => o.length + o.byteLength, new Uint8Array(4)), hot(o => o.description, Symbol('sy')), hot(o => o.__proto__, m) === Map.prototype);
Object.defineProperty(other, 'len', { get: Array.prototype.push, configurable: true }); print(hot(o => o.len, other), Object.keys(other).join(), other.length); Object.defineProperty(other, 'len', { get: Function.prototype }); print(hot(o => o.len, other)); Object.defineProperty(other, 'fn', { get: Function }); print(typeof hot(o => o.fn, other), hot(o => o.fn, other) !== other.fn);
var far = createRealm(); Object.defineProperty(other, 'far', { get: Object.getOwnPropertyDescriptor(far.Map.prototype, 'size').get, configurable: true }); try { hot(o => o.far, other); } catch (e) { print(e instanceof far.TypeError, e instanceof TypeError); }
Object.defineProperty(m, 'far', { get: Object.getOwnPropertyDescriptor(far.Map.prototype, 'size').get }); print(hot(o => o.far, m)); print(hot(o => { o.far2 = o; return o.far2 === o; }, Object.defineProperty({}, 'far2', { set: far.Object.keys, get() { return this; } })));"##,
        &[
            "true true true",
            "true true g1 g2 g3E",
            "true 1:new1 true true g1",
            "true 0: TypeError",
            "true data TypeError",
            "true 1 n,x",
            "true true",
            "true 1:mid5",
            "true 1:base5",
            "true 1:moved5 true true",
            "true true",
            "true 0: 5",
            "RangeError: no 1 RangeError: no 1",
            "true 1",
            "false 4:1,0 true true",
            "true true TypeError",
            "true true true true",
            "true true 4",
            "true true true 0:",
            "true",
            "1 3",
            "2 0 2 0",
            "TypeError",
            "TypeError",
            "TypeError",
            "101",
            "TypeError",
            "gia+true 8 sy true",
            "0 y,length 0",
            "undefined",
            "function true",
            "true false",
            "2",
            "true",
        ],
    );
}

/// G7: loads and stores of named properties and of globals in code that runs once, so with no
/// feedback vector (`ep9_vm` `slow::property::get_named_first`, `stored_global`,
/// `set_named_first`): each kind of receiver and of property, and each way to the long path.
#[test]
fn code_that_runs_once_loads_and_stores_as_warm_code_does() {
    check(
        "cold",
        r##"// Loads. Each function here runs once, so its sites have no feedback vector.
var P = { up: 'up', get gup() { return 'gup ' + this.a; } }, o = Object.assign(Object.create(P), { a: 1, b: undefined }); Object.defineProperty(o, 'g', { get() { return this.a + 1; }, configurable: true }); o['7'] = 'seven';
print((() => o.a)(), (() => o.b)(), (() => o.g)(), (() => o.up)(), (() => o.gup)(), (() => o.none)(), (() => o.toString)() === Object.prototype.toString, (() => o['7'])());
print((() => 'abc'.length)(), (() => (5).toFixed)() === Number.prototype.toFixed, (() => [1, 2].length)(), (() => [1].map)() === Array.prototype.map, (() => (function (x, y) {}).length)(), (() => Symbol('d').description)());
print(T(() => undefined.a).slice(0, 9), T(() => null.a).slice(0, 9), T(() => { ({ get e() { throw new RangeError('e'); } }).e; }));
function Fn() {} var fp = (() => Fn.prototype)(); print(typeof fp, fp === (() => Fn.prototype)(), fp.constructor === Fn, (() => (() => 1).prototype)(), (() => class { static s = 3; }.s)());
print((() => new String('four').length)(), (() => new Uint8Array(3).length)(), (function () { return arguments.length; })(1, 2), (() => new Proxy({}, { get: (t, k) => 'trap ' + k }).zip)(), (() => Object.create(new Proxy({}, { get: (t, k) => 'above ' + k })).zip)());
var dict = { a: 1, b: 2, c: 3, up2: 4 }; delete dict.a; print((() => dict.b)(), (() => dict.a)(), (() => dict.c)(), (() => dict.toString)() === Object.prototype.toString); (() => { dict.c = 5; dict.a = 6; })(); print(Object.keys(dict).join(), dict.c);
// Globals: a binding of a script, a TDZ, a constant, a property, an accessor, an inherited and a missing name, a lazy one.
let L = 1; const K = 2; class Q {} print((() => L)(), (() => K)(), typeof (() => Q)(), T(() => late).slice(0, 14), T(() => typeof late).slice(0, 14)); let late = 3; print((() => late)(), (() => { late = 4; return late; })(), T(() => { K = 3; }).slice(0, 9), K);
globalThis.gp = 'gp'; Object.defineProperty(globalThis, 'ga', { get() { return this === globalThis; }, configurable: true }); Object.prototype.inh = 'inh'; print((() => gp)(), (() => ga)(), (() => inh)(), (() => typeof inh)()); delete Object.prototype.inh;
print(T(() => inh), (() => typeof inh)(), (() => undefined)(), (() => NaN)(), typeof (() => Reflect)(), typeof (() => Atomics)(), (() => { nope1 = 5; return nope1; })(), T(() => { 'use strict'; nope2 = 5; }), typeof nope2);
delete globalThis.gp; print((() => typeof gp)(), typeof (() => WeakRef)(), (() => L)(), typeof (() => Map)()); globalThis.L = 'hidden'; print((() => L)(), globalThis.L, (() => globalThis.L)());
// Stores.
var w = { a: 1, set s(v) { this.a = 's' + v; } }; Object.defineProperty(w, 'ro', { value: 1, configurable: true }); Object.defineProperty(w, 'only', { get() { return 9; } });
print((() => w.a = 2)(), w.a, (() => w.s = 3)(), w.a, (() => w.ro = 4)(), w.ro, T(() => { 'use strict'; w.ro = 4; }).slice(0, 9), (() => w.only = 5)(), w.only, T(() => { 'use strict'; w.only = 5; }).slice(0, 9), (() => w.fresh = 6)(), Object.keys(w).join());
var c = Object.create(w); print((() => c.a = 'own')(), w.a, (() => c.s = 7)(), c.a, w.a, (() => c.ro = 8)(), Object.keys(c).join(), T(() => { 'use strict'; c.ro = 8; }).slice(0, 9));
var arr = [1, 2, 3]; print((() => arr.length = 1)(), arr.join(), T(() => { arr.length = -1; }), (() => arr.name = 'n')(), Object.keys(arr).join()); Object.freeze(arr); print((() => arr.length = 0)(), arr.length, T(() => { 'use strict'; arr.length = 0; }).slice(0, 9), (() => arr.name = 'm')(), arr.name);
(() => { Fn.prototype = { mine: 1 }; })(); print(new Fn().mine, Fn.prototype.mine); function G2() {} (() => { G2.prototype = null; })(); print(G2.prototype); var ce = class { static m() {} }; print((() => ce.prototype = 1)() === 1, typeof ce.prototype, T(() => { 'use strict'; ce.prototype = 1; }).slice(0, 9));
var trap = [], px = new Proxy({}, { set(t, k, v, r) { trap.push(k, r === px); return true; } }); (() => { px.q = 1; })(); var below = Object.create(px); (() => { below.q = 1; })(); print(trap.join(), Object.keys(below).length);
var ta = new Uint8Array(2); (() => { ta.length = 9; ta.x = 1; })(); print(ta.length, ta.x); print((() => (5).x = 1)(), T(() => { 'use strict'; (5).x = 1; }).slice(0, 9), T(() => { null.x = 1; }).slice(0, 9)); print((() => 'str'.length = 1)(), T(() => { 'use strict'; 'str'.length = 1; }).slice(0, 9));
Object.prototype.sp = undefined; Object.defineProperty(Object.prototype, 'sp', { set(v) { trap = [this === o, v]; }, configurable: true }); (() => { o.sp = 1; })(); print(trap.join(), 'sp' in o, Object.hasOwn(o, 'sp')); delete Object.prototype.sp;
// A proxy on the chain of the global object is asked, also by `typeof`.
var asked = [], chain = Object.getPrototypeOf(globalThis), found = []; Object.setPrototypeOf(globalThis, new Proxy({}, { has(t, k) { asked.push(k); return k === 'viaProxy'; }, get(t, k) { return 'got ' + k; } }));
found.push((() => typeof viaProxy)(), (() => viaProxy)(), (() => typeof notThere)(), T(() => notThere)); Object.setPrototypeOf(globalThis, chain); print(found.join(), asked.filter((k) => k === 'viaProxy' || k === 'notThere').join());"##,
        &[
            "1 undefined 2 up gup 1 undefined true seven",
            "3 true 2 true 2 d",
            "TypeError TypeError RangeError: e",
            "object true true undefined 3",
            "4 3 2 trap zip above zip",
            "2 undefined 3 true",
            "b,c,up2,a 5",
            "1 2 function ReferenceError ReferenceError",
            "3 4 TypeError 2",
            "gp true inh string",
            "ReferenceError: inh is not defined undefined undefined NaN object object 5 ReferenceError: nope2 is not defined undefined",
            "undefined function 1 function",
            "1 hidden hidden",
            "2 2 3 s3 4 1 TypeError 5 9 TypeError 6 a,s,fresh",
            "own s3 7 s7 s3 8 a TypeError",
            "1 1 RangeError: Invalid array length n 0,name",
            "0 1 TypeError m n",
            "1 1",
            "null",
            "true object TypeError",
            "q,true,q,false 0",
            "2 1",
            "1 TypeError TypeError",
            "1 TypeError",
            "true,1 true false",
            "string,got viaProxy,undefined,ReferenceError: notThere is not defined viaProxy,viaProxy,notThere,notThere",
        ],
    );
}
