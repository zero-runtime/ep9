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
var arr = new R([1, 2]), fn = new R(function () {}), px = new R(new Proxy({}, {})), fr = Object.freeze(new R({})), di = {}; for (var i = 0; i < 40; i++) di['k' + i] = i; delete di.k3; new R(di);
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
