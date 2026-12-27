//! JS-level tests of private names on warm sites (E8 PRIVATE-NAME-IC: the private-name case of
//! the megamorphic stub cache; `ep9_vm` `ic/private.rs`). Each script runs its hot part at least
//! 3 times, so the later runs are cache hits and the first one fills the cache. The results do
//! not depend on the cache, so the tests also pass on an engine without it.
//!
//! Each script runs twice: with `N` = the big count and no GC stress, and with `N` = the small
//! count and a collection before every allocation (every collection empties the cache). No
//! expected line depends on `N`. The expected lines come from node, except:
//! - the exact error texts of `wrong_accesses_throw_on_a_warm_site` (`interp/slow/private.rs`;
//!   a private accessor with no setter or no getter calls undefined here, and node names it);
//! - an add to a non-extensible object is a TypeError here (the proposal
//!   `nonextensible-applies-to-private`), so it asks a proxy for `isExtensible`; node does not.
//!
//! Every run has a time guard.

mod common;

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_vm::{Args, Cx, JsResult, Local};

type Lines = Result<Vec<String>, String>;

/// Runs `f` on a thread with a big stack (debug builds have no tail calls). Panics if it does
/// not answer in `seconds`.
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

/// What every script starts with: `T(f)` is the text of `f()` or of what it throws, and `Base`
/// returns its argument, so a class that extends it puts its private elements on any object.
const PRELUDE: &str = "function T(f) {\n\
       try { return String(f()); } catch (e) { return e.constructor.name + ': ' + e.message; }\n\
     }\n\
     class Base { constructor(o) { return o; } }\n";

/// Runs `src` with `N` = `big`, then with `N` = `small` under GC stress; both must print `want`.
fn check(name: &'static str, src: &str, [big, small]: [u32; 2], want: &[&str]) {
    for (n, stress, seconds) in [(big, false, 120), (small, true, 300)] {
        let text = format!("{PRELUDE}var N = {n};\n{src}");
        let what = format!("{name} (N = {n}, GC stress {stress})");
        let got = guarded(&what, seconds, move || common::run(&text, stress));
        assert_eq!(
            got,
            Ok(want.iter().map(|s| (*s).to_string()).collect()),
            "{what}"
        );
    }
}

/// J1: every wrong access, each 3 times with a right access before it (the site is warm). The
/// message and the class of each error; the right receiver still works after all of them.
#[test]
fn wrong_accesses_throw_on_a_warm_site() {
    check(
        "wrong accesses",
        r##"class A {
  #x = 1; #m() { return 'm'; } get #g() { return 'g'; } set #s(v) { this.#x = v; }
  static getX(o) { return o.#x; }
  static setX(o) { o.#x = 3; return 'set'; }
  static incX(o) { o.#x++; return 'inc'; }
  static callM(o) { return o.#m(); }
  static getG(o) { return o.#g; }
  static setS(o) { o.#s = 4; return 'setter'; }
  static setM(o) { o.#m = 1; return 'no throw'; }
  static setG(o) { o.#g = 1; return 'no throw'; }
  static getS(o) { return o.#s; }
  static hasX(o) { return #x in o; }
  static hasM(o) { return #m in o; }
  static x(o) { return o.#x; }
}
class B { #x = 7; #m() { return 'other'; } static x(o) { return o.#x; } }
var a = new A(), b = new B();
var bad = { b: b, plain: {}, array: [], fn: function () {}, undef: undefined, nul: null, num: 1,
            str: 's', bool: true, sym: Symbol.iterator };
for (var n of ['getX', 'setX', 'incX', 'callM', 'getG', 'setS', 'setM', 'setG', 'getS', 'hasX', 'hasM']) {
  var by = new Map();
  for (var w in bad) {
    var r = [];
    for (var i = 0; i < 3; i++) { T(() => A[n](a)); r.push(T(() => A[n](bad[w]))); }
    var t = r[0] === r[1] && r[1] === r[2] ? r[0] : 'CHANGED ' + r.join(' / ');
    by.set(t, (by.get(t) || []).concat(w));
  }
  print(n + ': ' + T(() => A[n](a)));
  by.forEach((ws, t) => print('  ' + ws.join() + ': ' + t));
}
print(A.x(a), B.x(b));"##,
        [1, 1],
        &[
            "getX: 1",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Cannot read private member #x from an object whose class did not declare it",
            "  undef: TypeError: Cannot read properties of undefined (reading '#x')",
            "  nul: TypeError: Cannot read properties of null (reading '#x')",
            "setX: set",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Cannot write private member #x to an object whose class did not declare it",
            "  undef: TypeError: Cannot set properties of undefined (setting '#x')",
            "  nul: TypeError: Cannot set properties of null (setting '#x')",
            "incX: inc",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Cannot read private member #x from an object whose class did not declare it",
            "  undef: TypeError: Cannot read properties of undefined (reading '#x')",
            "  nul: TypeError: Cannot read properties of null (reading '#x')",
            "callM: m",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Receiver must be an instance of class A",
            "  undef: TypeError: Cannot read properties of undefined (reading '#<brand>')",
            "  nul: TypeError: Cannot read properties of null (reading '#<brand>')",
            "getG: g",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Receiver must be an instance of class A",
            "  undef: TypeError: Cannot read properties of undefined (reading '#<brand>')",
            "  nul: TypeError: Cannot read properties of null (reading '#<brand>')",
            "setS: setter",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Receiver must be an instance of class A",
            "  undef: TypeError: Cannot read properties of undefined (reading '#<brand>')",
            "  nul: TypeError: Cannot read properties of null (reading '#<brand>')",
            "setM: TypeError: Private method '#m' is not writable",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Receiver must be an instance of class A",
            "  undef: TypeError: Cannot read properties of undefined (reading '#<brand>')",
            "  nul: TypeError: Cannot read properties of null (reading '#<brand>')",
            "setG: TypeError: undefined is not a function",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Receiver must be an instance of class A",
            "  undef: TypeError: Cannot read properties of undefined (reading '#<brand>')",
            "  nul: TypeError: Cannot read properties of null (reading '#<brand>')",
            "getS: TypeError: undefined is not a function",
            "  b,plain,array,fn,num,str,bool,sym: TypeError: Receiver must be an instance of class A",
            "  undef: TypeError: Cannot read properties of undefined (reading '#<brand>')",
            "  nul: TypeError: Cannot read properties of null (reading '#<brand>')",
            "hasX: true",
            "  b,plain,array,fn: false",
            "  undef: TypeError: Cannot use 'in' operator to search for '#x' in undefined",
            "  nul: TypeError: Cannot use 'in' operator to search for '#x' in null",
            "  num: TypeError: Cannot use 'in' operator to search for '#x' in 1",
            "  str: TypeError: Cannot use 'in' operator to search for '#x' in s",
            "  bool: TypeError: Cannot use 'in' operator to search for '#x' in true",
            "  sym: TypeError: Cannot use 'in' operator to search for '#x' in Symbol(Symbol.iterator)",
            "hasM: true",
            "  b,plain,array,fn: false",
            "  undef: TypeError: Cannot use 'in' operator to search for '#<brand>' in undefined",
            "  nul: TypeError: Cannot use 'in' operator to search for '#<brand>' in null",
            "  num: TypeError: Cannot use 'in' operator to search for '#<brand>' in 1",
            "  str: TypeError: Cannot use 'in' operator to search for '#<brand>' in s",
            "  bool: TypeError: Cannot use 'in' operator to search for '#<brand>' in true",
            "  sym: TypeError: Cannot use 'in' operator to search for '#<brand>' in Symbol(Symbol.iterator)",
            "4 7",
        ],
    );
}

/// J2: a class whose base returns a proxy. The private elements live on the proxy, not on its
/// target, and no trap sees them, except `isExtensible` at each add.
#[test]
fn a_proxy_holds_its_own_private_elements() {
    check(
        "proxy",
        r##"class P extends Base {
  #f = 1; #m() { return 'm'; }
  static get(o) { return o.#f; } static set(o, v) { o.#f = v; }
  static has(o) { return #f in o; } static call(o) { return o.#m(); }
}
var log = [], traps = {};
for (let k of Object.getOwnPropertyNames(Reflect)) {
  traps[k] = function () { log.push(k); return Reflect[k].apply(undefined, arguments); };
}
var seen = new Set();
for (var i = 0; i < N; i++) {
  var t = { n: i }, p = new Proxy(t, traps);
  new P(p);
  var line = [P.get(p), P.has(p), P.has(t), P.call(p)];
  for (var j = 0; j < 3; j++) { P.set(p, P.get(p) + 1); line.push(P.get(p)); }
  line.push(T(() => P.get(t)), T(() => P.set(t, 1)));
  seen.add(line.join());
}
print(seen.size, [...seen][0]);
print(new Set(log).size, log[0], log.length === 2 * N);
// A target that had the field before the proxy was made keeps its own.
var q = {}; new P(q); P.set(q, 'target');
var pq = new Proxy(q, {});
for (var i = 0; i < 3; i++) print(P.has(pq), T(() => P.get(pq)), P.get(q));
new P(pq); P.set(pq, 'proxy');
print(P.get(pq), P.get(q));
// A proxy that says it is not extensible takes no private element.
var no = new Proxy(Object.preventExtensions({}), { isExtensible() { return false; } });
for (var i = 0; i < 3; i++) print(T(() => new P(no)), P.has(no));
// A trap result that does not fit the target.
var lie = new Proxy({}, { isExtensible() { return false; } });
for (var i = 0; i < 3; i++) print(T(() => new P(lie)).split(':')[0], P.has(lie));"##,
        [500, 8],
        &[
            "1 1,true,false,m,2,3,4,TypeError: Cannot read private member #f from an object whose class did not declare it,TypeError: Cannot write private member #f to an object whose class did not declare it",
            "1 isExtensible true",
            "false TypeError: Cannot read private member #f from an object whose class did not declare it target",
            "false TypeError: Cannot read private member #f from an object whose class did not declare it target",
            "false TypeError: Cannot read private member #f from an object whose class did not declare it target",
            "proxy target",
            "TypeError: Cannot define private methods of class P on a non-extensible object false",
            "TypeError: Cannot define private methods of class P on a non-extensible object false",
            "TypeError: Cannot define private methods of class P on a non-extensible object false",
            "TypeError false",
            "TypeError false",
            "TypeError false",
        ],
    );
}

const REALM_CLASS: &str = r##"
class RealmBase { constructor(o) { return o; } }
var R = class extends RealmBase {
  #f = 'f'; #m() { return 'm' + this.#f; }
  static get(o) { return o.#f; } static set(o, v) { o.#f = v; }
  static has(o) { return #f in o; } static call(o) { return o.#m(); }
};"##;

/// `otherRealm()`: a new realm's global object, with the classes of [`REALM_CLASS`] made in it.
fn other_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let unit = ep9_frontend::compile(
        REALM_CLASS,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .expect("the realm script compiles");
    let global = cx.create_realm()?;
    cx.with_realm(global, |cx| cx.run_script(unit, "realm.js").map(|_| ()))?;
    Ok(global.into())
}

/// J3: classes of another realm on objects of this realm and the reverse. One class literal,
/// evaluated once in each realm: the two classes do not share a private name. An error of a
/// class of the other realm is that realm's TypeError.
#[test]
fn a_class_of_another_realm() {
    const SRC: &str = r##"
var C = otherRealm(), D = otherRealm(), out = [];
var seen = new Set();
for (var i = 0; i < N; i++) {
  var mine = { i: i }, theirs = new C.Object();
  theirs.i = i;
  new C.R(mine); new C.R(theirs);
  new D.R(mine);
  var r = [];
  for (var o of [mine, theirs]) {
    for (var j = 0; j < 3; j++) { C.R.set(o, C.R.get(o) + j); r.push(C.R.get(o), C.R.call(o)); }
    r.push(C.R.has(o), D.R.has(o), T(() => D.R.get(o)));
  }
  seen.add(r.join());
}
out.push([seen.size, [...seen][0]].join(' '));
for (var i = 0; i < 3; i++) {
  for (var f of [() => C.R.get({}), () => C.R.set([], 1), () => C.R.call({}), () => C.R.has(1), () => new C.R(mine)]) {
    try { f(); out.push('no throw'); } catch (e) {
      if (i === 2) out.push([e instanceof C.TypeError, e instanceof TypeError, e.message].join(' '));
    }
  }
}
var outText = out.join('\n');"##;
    for (n, stress, seconds) in [(300, false, 120), (3, true, 300)] {
        let text = format!("{PRELUDE}var N = {n};\n{SRC}");
        let what = format!("realms (N = {n}, GC stress {stress})");
        let got = guarded(&what, seconds, move || {
            let unit = ep9_frontend::compile(
                &text,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .map_err(|e| format!("compile error: {e:?}"))?;
            let mut iso = common::isolate(stress);
            iso.register_host_function("otherRealm", 0, other_realm);
            let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            r.map_err(|e| e.message)?;
            let text = common::global_text(&mut iso, "outText").expect("the script ran to its end");
            Ok(text.lines().map(String::from).collect())
        });
        let want = [
            "1 f0,mf0,f01,mf01,f012,mf012,true,true,f,f0,mf0,f01,mf01,f012,mf012,true,false,TypeError: Cannot read private member #f from an object whose class did not declare it",
            "true false Cannot read private member #f from an object whose class did not declare it",
            "true false Cannot write private member #f to an object whose class did not declare it",
            "true false Receiver must be an instance of class R",
            "true false Cannot use 'in' operator to search for '#f' in 1",
            "true false Cannot initialize private methods of class R twice on the same object",
        ];
        assert_eq!(got, Ok(want.map(String::from).to_vec()), "{what}");
    }
}

/// J4: the return override. Two evaluations of one class literal (one set of sites, two private
/// names) on one object; a second add of one name; one class on many objects and many classes on
/// one object.
#[test]
fn the_return_override_adds_to_any_object() {
    check(
        "return override",
        r##"function mk() {
  return class extends Base {
    #x; constructor(o, v) { super(o); this.#x = v; }
    static read(o) { return o.#x; } static write(o, v) { o.#x = v; } static has(o) { return #x in o; }
  };
}
var A = mk(), B = mk(), seen = new Set();
for (var i = 0; i < N; i++) {
  var o = {}, only = {};
  new A(o, 'a'); new B(o, 'b'); new A(only, 1);
  var r = [];
  for (var j = 0; j < 3; j++) {
    r.push(A.read(o) + B.read(o));
    A.write(o, 'A' + j); r.push(A.read(o) + B.read(o));
    B.write(o, 'B' + j); r.push(A.read(o) + B.read(o));
    r.push(A.has(only), B.has(only), T(() => B.read(only)), T(() => B.write(only, 2)));
  }
  r.push(T(() => new A(o, 'again')), A.read(o), T(() => new B(o, 'again')), B.read(o), Object.keys(o).length);
  seen.add(r.join());
}
print(seen.size);
for (var l of [...seen][0].split(',')) print(l);
// One class, N objects of one shape: 3 steps each.
class Stamp extends Base { #n = 0; static bump(o) { return ++o.#n; } }
var good = 0;
for (var i = 0; i < N; i++) {
  var o = { i: i };
  new Stamp(o); Stamp.bump(o); Stamp.bump(o);
  if (Stamp.bump(o) === 3 && o.i === i) good++;
}
print(good === N);
// N evaluations of one class, one object: N private names on it.
var one = { name: 'one' }, all = [];
for (var i = 0; i < N; i++) { var S = mk(); new S(one, i); all.push(S); }
good = 0;
for (var j = 0; j < 3; j++) for (var i = 0; i < N; i++) if (all[i].read(one) === i + j) { all[i].write(one, i + j + 1); good++; }
print(good === 3 * N, Object.keys(one).join());"##,
        [1000, 12],
        &[
            "1",
            "ab",
            "A0b",
            "A0B0",
            "true",
            "false",
            "TypeError: Cannot read private member #x from an object whose class did not declare it",
            "TypeError: Cannot write private member #x to an object whose class did not declare it",
            "A0B0",
            "A1B0",
            "A1B1",
            "true",
            "false",
            "TypeError: Cannot read private member #x from an object whose class did not declare it",
            "TypeError: Cannot write private member #x to an object whose class did not declare it",
            "A1B1",
            "A2B1",
            "A2B2",
            "true",
            "false",
            "TypeError: Cannot read private member #x from an object whose class did not declare it",
            "TypeError: Cannot write private member #x to an object whose class did not declare it",
            "TypeError: Cannot initialize #x twice on the same object",
            "A2",
            "TypeError: Cannot initialize #x twice on the same object",
            "B2",
            "0",
            "true",
            "true name",
        ],
    );
}

/// J5: non-extensible objects and dictionary-mode objects. An add to a non-extensible object
/// throws, on a site that adds to extensible objects of the same shape; the elements that are
/// there before still read and write.
#[test]
fn non_extensible_and_dictionary_mode_objects() {
    check(
        "integrity",
        r##"class S extends Base {
  #p = 1; static get(o) { return o.#p; } static set(o, v) { o.#p = v; } static has(o) { return #p in o; }
}
for (var lock of [Object.freeze, Object.seal, Object.preventExtensions]) {
  for (var make of [() => ({ a: 1 }), () => [1, 2], () => function () {}]) {
    var seen = new Set();
    for (var i = 0; i < 4; i++) {
      var o = make(); new S(o); S.set(o, 2); lock(o);
      var r = [S.get(o)];
      for (var j = 0; j < 3; j++) { S.set(o, 'v' + j); r.push(S.get(o)); }
      var late = lock(make());
      r.push(S.has(o), T(() => new S(late)), S.has(late), T(() => S.get(late)).length);
      seen.add(r.join());
    }
    print(lock.name, seen.size, [...seen][0]);
  }
}
// Dictionary mode by many properties and by many deletes: before the add, and after it.
function many(o) { for (var i = 0; i < N; i++) o['p' + i] = i; return o; }
function del(o) { for (var i = 0; i < 40; i++) o['q' + i] = i; for (i = 0; i < 39; i++) delete o['q' + i]; return o; }
for (var dict of [many, del]) {
  var seen = new Set();
  for (var i = 0; i < 3; i++) {
    var before = dict({}); new S(before);
    var after = {}; new S(after); S.set(after, 5); dict(after);
    var r = [];
    for (var o of [before, after]) {
      for (var j = 0; j < 3; j++) { S.set(o, S.get(o) + 1); r.push(S.get(o)); }
      r.push(S.has(o), T(() => new S(o)));
    }
    r.push(T(() => S.get(dict({}))), S.has(dict({})));
    seen.add(r.join());
  }
  print(dict.name, seen.size, [...seen][0]);
}"##,
        [2000, 40],
        &[
            "freeze 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "freeze 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "freeze 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "seal 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "seal 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "seal 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "preventExtensions 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "preventExtensions 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "preventExtensions 1 2,v0,v1,v2,true,TypeError: Cannot define private field #p on a non-extensible object,false,86",
            "many 1 2,3,4,true,TypeError: Cannot initialize #p twice on the same object,6,7,8,true,TypeError: Cannot initialize #p twice on the same object,TypeError: Cannot read private member #p from an object whose class did not declare it,false",
            "del 1 2,3,4,true,TypeError: Cannot initialize #p twice on the same object,6,7,8,true,TypeError: Cannot initialize #p twice on the same object,TypeError: Cannot read private member #p from an object whose class did not declare it,false",
        ],
    );
}

/// J6: a derived class that reads, writes or tests `this.#x` before `super()`.
#[test]
fn a_private_access_before_super() {
    check(
        "before super",
        r##"class P { }
class D extends P {
  #x = 5;
  constructor(how) {
    if (how === 'get') this.#x;
    if (how === 'set') this.#x = 1;
    if (how === 'in') #x in this;
    super();
    this.y = this.#x;
    this.#x = 6;
    this.z = this.#x;
  }
}
for (var i = 0; i < 4; i++) {
  var d = new D();
  print(d.y, d.z, T(() => new D('get')).split(':')[0], T(() => new D('set')).split(':')[0], T(() => new D('in')).split(':')[0]);
}"##,
        [1, 1],
        &[
            "5 6 ReferenceError ReferenceError ReferenceError",
            "5 6 ReferenceError ReferenceError ReferenceError",
            "5 6 ReferenceError ReferenceError ReferenceError",
            "5 6 ReferenceError ReferenceError ReferenceError",
        ],
    );
}

/// J7: a class that is evaluated again: N evaluations, each used once, and 2 evaluations used in
/// turn (one set of sites, two private names, objects of two classes).
#[test]
fn a_class_that_is_evaluated_again() {
    check(
        "evaluated again",
        r##"function mk(v) {
  return class {
    #x = v; #m() { return this.#x; } static #count = 0;
    bump() { this.#x++; return this.#m(); }
    static has(o) { return #x in o && #m in o; }
    static made() { return ++this.#count; }
  };
}
var good = 0, prev = null;
for (var i = 0; i < N; i++) {
  var C = mk(i), c = new C();
  if (c.bump() === i + 1 && C.has(c) && !(prev && C.has(prev)) && C.made() === 1) good++;
  prev = c;
}
print(good === N);
var A = mk(0), B = mk(0.5), a = new A(), b = new B();
for (var i = 0; i < 10 * N; i++) { a.bump(); b.bump(); if (!A.has(a) || A.has(b) || B.has(a)) print('wrong', i); }
print(a.bump() === 10 * N + 1, b.bump() === 10 * N + 1.5, A.made(), A.made(), B.made());
print(T(() => A.prototype.bump.call(b)));"##,
        [1000, 10],
        &[
            "true",
            "true true 1 2 1",
            "TypeError: Cannot read private member #x from an object whose class did not declare it",
        ],
    );
}

/// J8: a class with 12 private fields (the adds past the in-object capacity grow the SLOTS
/// cell), values of every representation, static private elements and an accessor pair.
#[test]
fn many_fields_static_elements_and_accessors() {
    check(
        "many fields",
        r##"class W {
  #a = 1; #b = 2; #c = 3; #d = 4; #e = 5; #f = 6; #g = 7; #h = 8; #i = 9; #j = 10; #k = 11; #l = 12;
  sum() { return this.#a + this.#b + this.#c + this.#d + this.#e + this.#f + this.#g + this.#h + this.#i + this.#j + this.#k + this.#l; }
  turn() {
    this.#l = this.#k; this.#k = this.#j; this.#j = this.#i; this.#i = this.#h; this.#h = this.#g; this.#g = this.#f;
    this.#f = this.#e; this.#e = this.#d; this.#d = this.#c; this.#c = this.#b; this.#b = this.#a; this.#a = 0;
    return this.sum();
  }
  kinds(v) { this.#a = v; this.#l = v; return [typeof this.#a, typeof this.#l, this.#a === v, this.#l === v].join(); }
}
var seen = new Set();
for (var i = 0; i < N; i++) { var w = new W(); seen.add([w.sum(), w.turn(), w.turn(), w.sum()].join()); }
print([...seen].join(' '));
for (var v of [1, 1.5, 'text', null, undefined, {}, true, 2, -0.5]) print(new W().kinds(v), w.kinds(v));
class St {
  static #n = 0; static #list = []; static #step(k) { return St.#n += k; }
  #v = 1; get #both() { return this.#v; } set #both(x) { this.#v = x * 2; }
  static run() { St.#list.push(St.#step(1)); St.#n++; return St.#list.length; }
  static n() { return St.#n; } static has(o) { return #v in o; } static hasStatic(o) { return #n in o; }
  go() { this.#both = this.#both + 1; return this.#both; }
}
var len = 0, s = new St(), gone = [];
for (var i = 0; i < N; i++) len = St.run();
for (var i = 0; i < 4; i++) gone.push(s.go());
print(len === N, St.n() === 2 * N, gone.join());
for (var i = 0; i < 3; i++) print(St.has(s), St.has(St), St.has({}), St.hasStatic(St), St.hasStatic(s));"##,
        [500, 10],
        &[
            "78,66,55,55",
            "number,number,true,true number,number,true,true",
            "number,number,true,true number,number,true,true",
            "string,string,true,true string,string,true,true",
            "object,object,true,true object,object,true,true",
            "undefined,undefined,true,true undefined,undefined,true,true",
            "object,object,true,true object,object,true,true",
            "boolean,boolean,true,true boolean,boolean,true,true",
            "number,number,true,true number,number,true,true",
            "number,number,true,true number,number,true,true",
            "true true 4,10,22,46",
            "true false false true false",
            "true false false true false",
            "true false false true false",
        ],
    );
}
