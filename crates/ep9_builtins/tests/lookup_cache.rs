//! JS-level tests of the lookup cache (`crates/ep9_vm/src/lookup_cache.rs`, route
//! NAME-LOOKUP-CACHE): code of a direct eval looks its free names up by text, and the table keeps
//! where a name was found. Each program asks for a name often enough to be answered from the table,
//! then changes what the answer depends on, and asks again.
//!
//! Every program runs with eager, lazy and forced lazy eval units, each with and without GC stress.
//! A debug build also compares each answer of the table with a new walk (`lookup.rs` `check_hit`).
//! The expected lines are the output of node v24 (`print` = `console.log` of the joined strings,
//! `evalScript` = `vm.runInThisContext`, `createRealm` = the global of a new context).

mod common;

use std::cell::RefCell;

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileOptions, LazyEval, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompileResult, CompilerHooks, Cx, HostFn, Isolate, IsolateConfig,
    JsResult, Local, PropertyDescriptor,
};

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

/// `evalScript(src)`: runs a sloppy Script in the global scope.
fn eval_script<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let src = cx.to_rust_string(args.get(0))?;
    cx.evaluate_script(&src, "evalScript.js")
}

fn gc<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.collect_garbage();
    Ok(Local::undefined())
}

const HOST: [(&str, u32, HostFn); 4] = [
    ("print", 1, print),
    ("evalScript", 1, eval_script),
    ("gc", 0, gc),
    ("createRealm", 0, create_realm),
];

/// `createRealm()`: a new realm with the host functions; returns its global.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let global = cx.create_realm()?;
    cx.with_realm(global, |cx| {
        for (name, length, f) in HOST {
            let func = cx.new_builtin_closure(f, name, length, Local::undefined());
            let desc = PropertyDescriptor::data(func.into(), true, false, true);
            cx.define_property_or_throw(global, name, desc)?;
        }
        Ok(())
    })?;
    Ok(global.into())
}

fn failure(e: CodegenError) -> CompileFailure {
    CompileFailure::Internal(format!("{e:?}"))
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: |source: &str, ctx: &EvalContext| -> CompileResult {
        ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
    },
    compile_function: |kind: FunctionCtorKind, params: &str, body: &str| -> CompileResult {
        ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
            .map_err(failure)
    },
    compile_script: |source: &str| -> CompileResult {
        let opts = SourceOpts::script(Strictness::Sloppy);
        ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(failure)
    },
};

/// The printed lines of the sloppy script `src`. Then collects and verifies the heap.
fn run(src: &str, stress: bool) -> String {
    let opts = SourceOpts::script(Strictness::Sloppy);
    let unit = ep9_frontend::compile(src, opts, CompileOptions::default()).expect("it compiles");
    let mut iso = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    common::lazy_default(&mut iso);
    for (name, length, f) in HOST {
        iso.register_host_function(name, length, f);
    }
    OUT.with(|o| o.borrow_mut().clear());
    iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()))
        .unwrap_or_else(|e| panic!("uncaught {}", e.message));
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    OUT.with(|o| core::mem::take(&mut *o.borrow_mut()))
        .join("\n")
}

fn check(src: &'static str, want: &'static str) {
    for mode in [LazyEval::Off, LazyEval::On, LazyEval::Force] {
        for stress in [false, true] {
            let got = common::on_big_stack(move || common::in_lazy_mode(mode, || run(src, stress)));
            assert_eq!(got, want.trim(), "{mode:?} stress={stress}");
        }
    }
}

/// A global through its place: a store, a delete, an accessor, a read-only and an inherited property,
/// a missing name, a call with no receiver, and a global object that grows and shrinks.
#[test]
fn globals() {
    check(
        r##"
globalThis.g1 = 1;
var read = eval("'use strict'; (function () { return typeof g1 === 'undefined' ? 'none' : g1; })");
var call = eval("'use strict'; (function () { return g2(); })");
function twice(f) { f(); f(); return f(); }
print(twice(read));
g1 = 2; print(read());
delete globalThis.g1; print(read());
globalThis.g1 = 3; print(twice(read));
var gets = 0;
Object.defineProperty(globalThis, 'g1', { configurable: true, get() { return 'get' + ++gets; } });
print(twice(read), read());
Object.defineProperty(globalThis, 'g1', { configurable: true, writable: false, value: 4 });
print(twice(read));
delete globalThis.g1;
Object.prototype.g1 = 'inherited'; print(twice(read)); delete Object.prototype.g1; print(read());
globalThis.g2 = function () { 'use strict'; return this === undefined; };
print(twice(call));
globalThis.g2 = function () { return this === globalThis; };
print(twice(call));
delete globalThis.g2;
try { call(); } catch (e) { print(e.name, e.message); }
try { eval("'use strict'; (function () { return g3; })")(); } catch (e) { print(e.name, e.message); }
for (var i = 0; i < 200; i++) globalThis['many' + i] = i;
globalThis.g1 = 5; print(twice(read));
for (var i = 0; i < 200; i++) delete globalThis['many' + i];
print(twice(read)); g1 = 6; print(read());
"##,
        r##"
1
2
none
3
get6 get8
4
inherited
none
true
true
ReferenceError g2 is not defined
ReferenceError g3 is not defined
5
5
6
"##,
    );
}

/// Globals that have no place for the table: a missing, an inherited and an accessor name, and a global
/// object in dictionary mode. Each is read often enough to keep that, and then gets a value elsewhere (the
/// TDZ of a new `let` too).
#[test]
fn no_place() {
    check(
        r##"
var type = (n) => eval("(function () { return typeof " + n + "; })"), read = (n) => eval("(function () { return " + n + "; })");
function all(f) { var r = []; for (var i = 0; i < 3; i++) try { r.push(f()); } catch (e) { r.push(e.name); } return r.join(); }
var t = type('late'), r = read('late');
print(all(t), all(r));
evalScript("try { r(); } catch (e) { print(e.name); } let late = 'let'; print(r(), t());"); print(all(t), all(r));
var i1 = read('inh'); Object.prototype.inh = 'far'; print(all(i1)); Object.prototype.inh = 'far2'; print(all(i1));
globalThis.inh = 'own'; print(all(i1)); delete globalThis.inh; print(all(i1)); delete Object.prototype.inh; print(all(i1));
var gets = 0, a = read('acc'), ta = type('acc');
Object.defineProperty(globalThis, 'acc', { configurable: true, get() { return ++gets; } }); print(all(a), all(ta), gets);
Object.defineProperty(globalThis, 'acc', { configurable: true, get() { return 'other ' + ++gets; } }); print(all(a));
evalScript("const acc = 'const';"); print(all(a), all(ta), gets);
for (var i = 0; i < 40; i++) globalThis['x' + i] = i; for (i = 0; i < 39; i++) delete globalThis['x' + i];
var d = read('dict'), td = type('dict');
print(all(d), all(td)); globalThis.dict = 1; print(all(d), all(td)); dict = 'two'; print(all(d), all(td));
delete globalThis.dict; print(all(d), all(td)); globalThis.dict = 3; print(all(d)); print(all(r), all(a));
"##,
        r##"
undefined,undefined,undefined ReferenceError,ReferenceError,ReferenceError
ReferenceError
let string
string,string,string let,let,let
far,far,far
far2,far2,far2
own,own,own
far2,far2,far2
ReferenceError,ReferenceError,ReferenceError
1,2,3 number,number,number 6
other 7,other 8,other 9
const,const,const string,string,string 9
ReferenceError,ReferenceError,ReferenceError undefined,undefined,undefined
1,1,1 number,number,number
two,two,two string,string,string
ReferenceError,ReferenceError,ReferenceError undefined,undefined,undefined
3,3,3
let,let,let const,const,const
"##,
    );
}

/// A script that adds a global `let` over a global property (the TDZ of the new binding too), other new
/// bindings, and a GC, which empties the table.
#[test]
fn scripts() {
    check(
        r##"
globalThis.q = 'property';
var f = eval("(function () { return typeof q + q; })");
print(f(), f()); gc(); print(f(), f());
evalScript("try { f(); } catch (e) { print(e.name); } let q = 1;"); print(f(), f());
q = 2; delete globalThis.q; print(f(), f());
evalScript("const other = 1; class More {}"); print(f(), f());
gc(); print(f(), f());
"##,
        r##"
stringproperty stringproperty
stringproperty stringproperty
ReferenceError
number1 number1
number2 number2
number2 number2
number2 number2
"##,
    );
}

/// Functions of 2 realms with the same text, that call each other.
#[test]
fn realms() {
    check(
        r##"
var v = 'here', src = "(function (g) { return v + (g ? g() : ''); })";
var f = eval(src), r = createRealm(), g = r.eval("var v = 'there'; var g = eval(" + JSON.stringify(src) + "); g");
print(f(), g(), f(g), g(f), f(g), g(f));
r.v = 'there2'; v = 'here2'; print(f(g), g(f));
delete r.v; r.eval("Object.defineProperty(globalThis, 'v', { get() { return 'got'; } })"); print(f(g), g(f), g(f));
var both = eval("(function (o) { return o === Object; })"); print(both(Object), both(r.Object), r.eval("eval('(function (o) { return o === Object; })')")(Object));
"##,
        r##"
here there herethere therehere herethere therehere
here2there2 there2here2
here2got gothere2 gothere2
true false false
"##,
    );
}

/// The vars that sloppy direct evals add to the functions on the way and delete again: the lookup sees
/// each change, in the function next to the code and in one further out.
#[test]
fn ext() {
    check(
        r##"
var v = 'global';
function outer() {
  var get = eval("(function () { return v; })"), type = eval("(function () { return typeof w; })");
  print(get(), get(), type(), type());
  eval("var v = 'ext', w = 1"); print(get(), get(), type(), type());
  eval("v = 'ext2'"); print(get(), v);
  print(eval("delete v"), get(), get()); print(eval("delete w"), type(), type());
  eval("function v() { return 'fun'; }"); print(typeof get(), get()());
  return get;
}
var a = outer(), b = outer(); print(a === b, a()(), b()());
function mid() {
  function inner() { eval(""); return eval("(function () { return v; })"); }
  var g = inner(), h = inner(), r = [g(), h(), g()];
  eval("var v = 'mid'"); r.push(g(), h());
  eval("delete v"); r.push(g(), h());
  eval("var v = 'mid2'"); var k = inner(); r.push(k(), g(), k());
  return r.join();
}
print(mid()); print(mid());
var own = eval("(function () { var r = [v]; eval(\"var v = 'own'\"); r.push(v, v); eval('delete v'); r.push(v); return r.join(); })");
print(own(), own());
"##,
        r##"
global global undefined undefined
ext ext number number
ext2 ext2
true global global
true undefined undefined
function fun
global global undefined undefined
ext ext number number
ext2 ext2
true global global
true undefined undefined
function fun
false fun fun
global,global,global,mid,mid,global,global,mid2,mid2,mid2
global,global,global,mid,mid,global,global,mid2,mid2,mid2
global,own,own,global global,own,own,global
"##,
    );
}

/// Slots of functions, blocks and a catch clause: closures of one scope with contexts of their own,
/// stores, `const`, the TDZ before and after a hit, and the name of a named function expression.
#[test]
fn slots() {
    check(
        r##"
function make(x) {
  let y = x * 2; const c = 'const' + x; var z = 0;
  return {
    get: eval("(function () { return [x, y, c, z].join(); })"),
    set: eval("(function (v) { x = v; y += v; z++; return x; })"),
    bad: eval("(function () { c = 1; })"),
    call: eval("(function () { return f(1); })"),
  };
  function f(a) { return a + z; }
}
var p = make(1), q = make(10);
print(p.get(), q.get(), p.get()); p.set(5); q.set(7); p.set(6);
print(p.get(), q.get(), p.call(), q.call());
for (var i = 0; i < 3; i++) try { p.bad(); } catch (e) { print(e.name, e.message); }
function tdz() {
  var get = eval("(function () { return late; })"), set = eval("(function (v) { late = v; })"), type = eval("(function () { return typeof late; })");
  for (var i = 0; i < 2; i++) for (var f of [get, set, type]) try { print(f(1)); } catch (e) { print(e.name, e.message); }
  let late = 'init'; print(get(), type()); set(2); print(get(), late, type());
}
tdz(); tdz();
(function named() {
  var s = eval("(function () { named = 1; return typeof named; })"), t = eval("'use strict'; (function () { named = 1; })");
  print(s(), s()); for (var i = 0; i < 2; i++) try { t(); } catch (e) { print(e.name, e.message); }
})();
for (let i = 0; i < 3; i++) { let f = eval("() => i++"); f(); print(f(), i); }
var fs = []; for (let i = 0; i < 3; i++) fs.push(eval("() => i")); print(fs.map((f) => f() + f()).join());
try { throw 'c1'; } catch (e) { var ce = eval("() => e"); print(ce(), ce()); }
(function () {
  function fn() {} class Cl { self() { return eval("(function () { Cl = 1; })"); } }
  var inner = new Cl().self(), set = eval("(function (v) { fn = v; Cl = v; return typeof fn + typeof Cl; })");
  print(set(1), set('s'), fn, Cl); for (var i = 0; i < 2; i++) try { inner(); } catch (e) { print(e.name, e.message); }
  print(Cl);
})();
"##,
        r##"
1,2,const1,0 10,20,const10,0 1,2,const1,0
6,13,const1,2 7,27,const10,1 3 2
TypeError Assignment to constant variable.
TypeError Assignment to constant variable.
TypeError Assignment to constant variable.
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
init string
2 2 number
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
ReferenceError Cannot access 'late' before initialization
init string
2 2 number
function function
TypeError Assignment to constant variable.
TypeError Assignment to constant variable.
1 2
0,2,4
c1 c1
numbernumber stringstring s s
TypeError Assignment to constant variable.
TypeError Assignment to constant variable.
s
"##,
    );
}

/// A `with` object on the way is asked each time: it gets and loses the name, blocks it with
/// `@@unscopables`, and gives the receiver of a call. A name found before the object needs no question.
#[test]
fn with_objects() {
    check(
        r##"
var o = { a: 1 }, n = 'global n', log = [];
var p = new Proxy(o, { has(t, k) { if (typeof k === 'string') log.push(k); return k in t; } });
function f() {
  with (p) {
    var get = eval("(function () { return typeof n + n; })");
    print(get(), get()); o.n = 'object n'; print(get(), get());
    o[Symbol.unscopables] = { n: true }; print(get(), get()); delete o[Symbol.unscopables];
    delete o.n; print(get()); n = 'g2'; print(get());
    var set = eval("(function (v) { n = v; })"); set('g3'); print(n, 'n' in o); o.n = 0; set('o1'); print(n, o.n);
    var meth = eval("(function () { return m(); })"); o.m = function () { return this === p; }; print(meth(), meth());
  }
}
f(); var once = log.length; n = 'global n'; delete o.m; delete o.n; f(); print(log.length === 2 * once);
function inside() { with ({ x: 1 }) { let x = 2; var g = eval("() => x"); return [g(), g()]; } }
print(inside(), inside());
"##,
        r##"
stringglobal n stringglobal n
stringobject n stringobject n
stringglobal n stringglobal n
stringglobal n
stringg2
g3 false
o1 o1
true true
stringglobal n stringglobal n
stringobject n stringobject n
stringglobal n stringglobal n
stringglobal n
stringg2
g3 false
o1 o1
true true
true
2,2 2,2
"##,
    );
}

/// `this`, `new.target`, `super` and private names of direct eval code, in methods, derived constructors
/// (also before `super()`) and global code.
#[test]
fn implicit() {
    check(
        r##"
var o = { m() { var a = eval("(() => this)"), t = eval("(() => new.target)"), r = eval("(() => arguments[0])"); return [a() === o, a() === o, t(), t(), r(), r()]; } };
print(o.m(7).join(), o.m(8).join());
class A { constructor() { this.n = 1; } get v() { return 'A' + this.n; } }
class B extends A {
  #p = 5;
  constructor(early) {
    var self = eval("(() => this)");
    if (early) for (var i = 0; i < 2; i++) try { self(); } catch (e) { print(e.name); }
    eval("super()"); print(self() === this, self() === this);
    try { eval("super()"); } catch (e) { print(e.name, e.message); }
  }
  get v() { var s = eval("(() => super.v)"); return s() + s(); }
  priv() { var g = eval("(() => this.#p++)"); return [g(), g()].join(); }
}
var b = new B(true), c = new B(false); print(b.v, c.v, b.priv(), b.priv(), c.priv());
function N() { var t = eval("(() => new.target === N)"); this.r = [t(), t()].join(); }
print(new N().r); print(eval("(() => this)")() === globalThis);
"##,
        r##"
true,true,,,7,7 true,true,,,8,8
ReferenceError
ReferenceError
true true
ReferenceError Super constructor may only be called once
true true
ReferenceError Super constructor may only be called once
A1A1 A1A1 5,6 7,8 5,6
true,true
true
"##,
    );
}

/// Generators, async functions, recursion and deep scopes: each frame starts the lookup at its own
/// context. The last chain has more scopes than the table keeps.
#[test]
fn frames() {
    check(
        r##"
var v = 'gv';
var gen = eval("(function* (k) { let own = k; for (;;) { yield v + own++; } })");
function* host() { let own = 'h'; var g = eval("(function* () { while (true) { yield own + typeof late; } })")(); yield g.next().value; eval("var late = 1"); yield g.next().value; own = 'i'; yield g.next().value; eval("delete late"); yield g.next().value; }
print([...host()].join(), [...host()].join());
var a = gen(1), b = gen(5); print(a.next().value, b.next().value, a.next().value); v = 'gw'; print(a.next().value, b.next().value);
var rec = eval("(function rec(n) { return n ? rec(n - 1) + v.length : 0; })"); print(rec(50));
function deep(n) { var src = 'x'; for (var i = 0; i < n; i++) src = '(function () { let l' + i + ' = ' + i + '; var g = () => l' + i + '; return ' + src + ' + g(); })()'; return src; }
(function () { let x = 1; var f = eval("(() => " + deep(20) + ")"); print(f(), f()); x = 1000; print(f()); })();
(function () { let x = 1; let s = "eval('x')"; for (var i = 0; i < 70; i++) s = '((l' + i + ') => { let q = () => l' + i + '; ' + 'return ' + s + ' + q(); })(1)'; var f = eval("(() => " + s + ")"); print(f(), f()); x = 5; print(f()); })();
(async function () { let x = 'a0'; var f = eval("(async () => { let r = x; await 0; r += x; await 0; return r + x; })"); var p = f(); x = 'a1'; await 0; x = 'a2'; print(await p, await f()); })();
"##,
        r##"
hundefined,hnumber,inumber,iundefined hundefined,hnumber,inumber,iundefined
gv1 gv5 gv2
gw3 gw6
100
191 191
1190
71 71
75
a0a1a2 a2a2a2
"##,
    );
}

/// Stores and deletes by name: a new global, a strict store to a missing name, an accessor, a read-only
/// global, a compound assignment and `delete`.
#[test]
fn stores() {
    check(
        r##"
var set = eval("(function (v) { fresh1 = v; return fresh1; })"), strict = eval("'use strict'; (function (v) { fresh2 = v; })");
print(set(1), set(2), fresh1); delete globalThis.fresh1; print(set(3), Object.keys(globalThis).includes('fresh1'));
for (var i = 0; i < 2; i++) try { strict(1); } catch (e) { print(e.name, e.message); }
globalThis.fresh2 = 0; strict(5); print(fresh2);
var got = []; Object.defineProperty(globalThis, 'acc', { configurable: true, get() { return got.length; }, set(v) { got.push(v); } });
var sa = eval("(function (v) { acc = v; return acc; })"); print(sa('x'), sa('y'), got.join());
Object.defineProperty(globalThis, 'ro', { configurable: true, value: 1, writable: false });
var sl = eval("(function () { ro = 2; return ro; })"), st = eval("'use strict'; (function () { ro = 2; })");
print(sl(), sl()); for (var i = 0; i < 2; i++) try { st(); } catch (e) { print(e.name); }
function f() { var x = 1; var inc = eval("(function () { x += 2; x++; return x ||= 9, x; })"); print(inc(), inc(), x); eval("var x2 = 1"); var d = eval("(function () { return [delete x2, delete x, typeof x2].join(); })"); print(d(), d()); }
f(); f();
"##,
        r##"
1 2 2
3 true
ReferenceError fresh2 is not defined
ReferenceError fresh2 is not defined
5
1 2 x,y
1 1
TypeError
TypeError
4 7 7
true,false,undefined true,false,undefined
4 7 7
true,false,undefined true,false,undefined
"##,
    );
}
