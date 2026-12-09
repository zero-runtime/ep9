//! M3C-3 (lane L7b): the order of the steps of a Reference (ECMA-262 §6.2.5) in the bytecode
//! that ep9_frontend makes and in the VM runtime functions it calls.
//!
//! | Case | Rule | Code |
//! |---|---|---|
//! | `o[k] op= v`, `o[k]++`, `o[k] ??= v` | GetValue converts the key once (step 3.c); PutValue uses it | bytecodegen `key_once.rs` |
//! | `super[k]`, `super.x = f()`, `super[k] += 1` | GetSuperBase at the reference, before ToPropertyKey and the right side | bytecodegen `pin_super_base`; VM `super_get_keyed`, `super_set` |
//! | `delete super.x` | a ReferenceError after `this` and the key expression; nothing is deleted | bytecodegen `delete_super` |
//! | `x = f()` in strict code, no declaration of `x` | PutValue to an unresolvable reference throws (step 2.a); a resolved one takes `StaGlobal` | bytecodegen `resolve_unresolvable`, `store_global_resolved` |
//! | `super[k] op= v` with a null base | GetValue step 3.a (the TypeError) before 3.c (the key's `toString`) | bytecodegen `get_prepared` |
//!
//! node v26.14.0 gives other lines for some cases (it converts the key twice and does not
//! throw for the strict store), so these are not e2e programs. The expected lines follow the
//! spec steps named on each test. A strict store to a var of sloppy direct eval that the right
//! side deleted (VM `set_binding_value`) needs eval, which this harness does not have: it is
//! the e2e program `ep9_cli/tests/e2e/scope/eval_var_deleted_strict_store.js` (node agrees).
//!
//! `common::run_both` runs each script with and without GC stress (a collection before every
//! allocation, then the heap verifier); `print` is the arguments' ToString joined by spaces.

mod common;

fn lines(v: &[&str]) -> Result<Vec<String>, String> {
    Ok(v.iter().map(|s| s.to_string()).collect())
}

/// A compound, logical or update assignment to `o[k]` calls the key's `toString` once
/// (§6.2.5.5 GetValue step 3.c, then §6.2.5.6 PutValue with the same key). A null base throws
/// the TypeError first, with no conversion (GetValue step 3.a). A Symbol from
/// `@@toPrimitive` is the key. A body `var` that starts with its parameter's value (split
/// scope) and `var arguments` (the arguments object) convert once too. Smi keys of a register
/// local keep working.
#[test]
fn keyed_targets_convert_the_key_once() {
    assert_eq!(
        common::run_both(
            r#"
            var log = [];
            function key(n) { return { toString: function () { log.push('K'); return n; } }; }
            var o = { a: 1 };
            o[key('a')] += 1;
            print('+=', log.length, o.a);
            log = []; o[key('a')]++;
            print('++', log.length, o.a);
            log = []; var r = o[key('a')]--;
            print('--', log.length, o.a, r);
            log = []; o[key('a')] ??= 5;
            print('??=', log.length, o.a);
            log = []; o[key('b')] ??= 5;
            print('??= new', log.length, o.b);
            log = []; o[key('a')] &&= 7;
            print('&&=', log.length, o.a);
            function f(p, k) { return p[k] -= 1; }
            log = []; print('param', f(o, key('a')), log.length);
            function g(p) { var k = 'a'; k = key('a'); p[k] *= 3; return log.length; }
            log = []; print('local', g(o), o.a);
            function h(p, k = 0) { var k; p[k] += 1; return log.length; }
            log = []; print('split', h(o, key('a')), o.a);
            function h2(p) {
              var arguments;
              arguments.toString = function () { log.push('K'); return 'a'; };
              p[arguments] += 1;
              return log.length;
            }
            log = []; print('arguments', h2(o), o.a);
            log = [];
            try { null[key('a')] += 1; } catch (e) { print('null', e.constructor.name, log.length); }
            var s = Symbol('s'); o[s] = 1;
            log = [];
            o[{ [Symbol.toPrimitive]: function () { log.push('P'); return s; } }] += 1;
            print('symbol', log.join(''), o[s]);
            var arr = [1, 2];
            for (let i = 0; i < 2; i++) arr[i] += 10;
            print('array', arr.join());
            "#
        ),
        lines(&[
            "+= 1 2",
            "++ 1 3",
            "-- 1 2 3",
            "??= 1 2",
            "??= new 1 5",
            "&&= 1 7",
            "param 6 1",
            "local 1 18",
            "split 1 19",
            "arguments 1 20",
            "null TypeError 0",
            "symbol P 2",
            "array 11,12",
        ])
    );
}

/// A super reference gets its base (the prototype of the home object) when it is evaluated
/// (§13.3.7.3 MakeSuperPropertyReference step 3): a key `toString`, a right side or an
/// iterator step that changes the prototype later does not move it. The store goes to the
/// receiver (`this`), or to a setter of the old base.
#[test]
fn super_references_keep_their_base() {
    assert_eq!(
        common::run_both(
            r#"
            var log;
            var proto1 = { x: 1, get p() { return 'p1'; }, set s(v) { log.push('s1:' + v); } };
            var proto2 = { x: 100, get p() { return 'p2'; }, set s(v) { log.push('s2:' + v); } };
            var obj = {
              read(k) { return super[k]; },
              compound(k) { return super[k] += 1; },
              update(k) { return super[k]++; },
              named() { super.s = (Object.setPrototypeOf(obj, proto2), 5); },
              keyed(k) { super[k] = (Object.setPrototypeOf(obj, proto2), 6); },
              pattern(it) { [super.s] = it; },
            };
            function swap(n) {
              return { toString: function () { Object.setPrototypeOf(obj, proto2); return n; } };
            }
            function reset() { Object.setPrototypeOf(obj, proto1); log = []; delete obj.x; }
            reset(); print('read', obj.read(swap('p')));
            reset(); print('compound', obj.compound(swap('x')), obj.x);
            reset(); print('update', obj.update(swap('x')), obj.x);
            reset(); obj.named(); print('named', log.join());
            reset(); obj.keyed('s'); print('keyed', log.join());
            var more = {
              __proto__: proto1,
              back() {
                super.s = (Object.setPrototypeOf(more, proto2), Object.setPrototypeOf(more, proto1), 8);
              },
              twice() { super.s = (Object.setPrototypeOf(more, proto2), 1); super.s = 2; },
              tonull() { super.s = (Object.setPrototypeOf(more, null), 9); },
              fromnull() { super.s = (Object.setPrototypeOf(more, proto1), 3); },
              upd() { super.u++; },
            };
            Object.defineProperty(proto1, 'u', {
              get: function () {
                return { valueOf: function () { Object.setPrototypeOf(more, proto2); return 1; } };
              },
              set: function (v) { log.push('u1:' + v); },
            });
            Object.defineProperty(proto2, 'u', { set: function (v) { log.push('u2:' + v); } });
            function again(p) { Object.setPrototypeOf(more, p); log = []; }
            again(proto1); more.back(); print('back', log.join());
            again(proto1); more.twice(); print('twice', log.join());
            again(proto1); more.tonull(); print('tonull', log.join());
            again(null);
            try { more.fromnull(); print('fromnull no throw'); }
            catch (e) {
              print('fromnull', e.constructor.name, Object.getPrototypeOf(more) === proto1);
            }
            again(proto1); more.upd(); print('upd', log.join());
            var deep = proto1;
            for (var i = 0; i < 128; i++) deep = Object.create(deep);
            var d = {
              __proto__: deep,
              m() { for (var i = 0; i < 3; i++) super.n = (Object.setPrototypeOf(d, proto2), i); },
            };
            deep.n = -1;
            log = []; d.m(); print('deep', deep.n, d.n, proto2.n);
            reset();
            obj.pattern({ [Symbol.iterator]: function () {
              return {
                next: function () { Object.setPrototypeOf(obj, proto2); return { value: 7, done: false }; },
                return: function () { return {}; },
              };
            } });
            print('pattern', log.join());
            "#
        ),
        lines(&[
            "read p1",
            "compound 2 2",
            "update 1 2",
            "named s1:5",
            "keyed s1:6",
            "back s1:8",
            "twice s1:1,s2:2",
            "tonull s1:9",
            "fromnull TypeError true",
            "upd u1:2",
            "deep -1 2 undefined",
            "pattern s1:7",
        ])
    );
}

/// `super[k] op= v`, `super[k]++`, `--super[k]` and `super[k] ??= v` (and `||=`, `&&=`) with
/// a null base (the home object's prototype) throw the TypeError of GetValue step 3.a
/// (ToObject) before step 3.c (ToPropertyKey): the key's `toString` does not run. With an
/// object base the key is converted once per assignment.
#[test]
fn super_null_base_throws_before_the_key() {
    assert_eq!(
        common::run_both(
            r#"
            var log;
            var key = { toString: function () { log.push('key'); throw new Error('key ran'); } };
            var obj = {
              compound() { return super[key] += 1; },
              postfix() { return super[key]++; },
              prefix() { return --super[key]; },
              nullish() { return super[key] ??= 1; },
              or() { return super[key] ||= 1; },
              and() { return super[key] &&= 1; },
              named() { return super.x += 1; },
            };
            Object.setPrototypeOf(obj, null);
            for (var m of ['compound', 'postfix', 'prefix', 'nullish', 'or', 'and', 'named']) {
              log = [];
              try { obj[m](); print(m, 'no throw', log.join()); }
              catch (e) { print(m, e.constructor.name, log.length); }
            }
            var n = 0;
            var key2 = { toString: function () { n++; return 'p'; } };
            var proto = { p: 1 };
            var obj2 = {
              __proto__: proto,
              m() { super[key2] += 1; super[key2]++; super[key2] ??= 5; return n; },
            };
            print('once', obj2.m(), obj2.p);
            "#
        ),
        lines(&[
            "compound TypeError 0",
            "postfix TypeError 0",
            "prefix TypeError 0",
            "nullish TypeError 0",
            "or TypeError 0",
            "and TypeError 0",
            "named TypeError 0",
            "once 3 2",
        ])
    );
}

/// `delete super.x` and `delete super[k]` throw a ReferenceError (§13.5.1.2 step 5.b) after
/// GetThisBinding (a derived constructor before `super()` throws there) and the key
/// expression, with no ToPropertyKey. The base is not asked to delete (a Proxy trap does not
/// run), and a null base gives the same error. The message is node's.
#[test]
fn delete_super_throws_a_reference_error() {
    assert_eq!(
        common::run_both(
            r#"
            var base = { x: 1 };
            var o = {
              __proto__: base,
              d() { return delete super.x; },
              e(k) { return delete super[k]; },
              f() { var s = 0; try { delete super[s = 1]; } catch (e) { return s; } },
            };
            try { o.d(); } catch (e) { print(e.constructor.name, e.message); }
            var n = 0;
            try { o.e({ toString: function () { n++; return 'x'; } }); }
            catch (e) { print(e.constructor.name, n, base.x); }
            print('key evaluated', o.f());
            class A {}
            class B extends A {
              constructor() {
                try { delete super.x; } catch (e) { print('before super()', e.constructor.name); }
                super();
              }
            }
            new B();
            Object.setPrototypeOf(o, null);
            try { o.d(); } catch (e) { print('null base', e.constructor.name); }
            Object.setPrototypeOf(o, new Proxy({}, { deleteProperty: function () { print('trap'); return true; } }));
            try { o.d(); } catch (e) { print('proxy', e.constructor.name); }
            "#
        ),
        lines(&[
            "ReferenceError Unsupported reference to 'super'",
            "ReferenceError 0 1",
            "key evaluated 1",
            "before super() ReferenceError",
            "null base ReferenceError",
            "proxy ReferenceError",
        ])
    );
}

/// In strict code, `x = v` with no declaration of `x` throws a ReferenceError when `x` was
/// unresolvable at the reference, even if `v` (or an iterator step, or a getter of a
/// destructuring source) made the global (§6.2.5.6 PutValue step 2.a; test262
/// `assign-to-global-undefined.js`). A global that is there at the reference takes the store;
/// sloppy code makes or sets the global.
#[test]
fn strict_store_to_an_unresolvable_name_throws() {
    assert_eq!(
        common::run_both(
            r#"
            function s1() { 'use strict'; undeclared1 = (globalThis.undeclared1 = 5, 6); }
            try { s1(); print('s1 no throw'); }
            catch (e) { print('s1', e.constructor.name, globalThis.undeclared1); }
            globalThis.pre1 = 1;
            function id(v) { return v; }
            function s2() { 'use strict'; pre1 = id(2); return pre1; }
            print('s2', s2());
            function s3() {
              'use strict';
              var it = { [Symbol.iterator]: function () {
                return {
                  next: function () { globalThis.undeclared3 = 0; return { value: 7, done: false }; },
                  return: function () { return {}; },
                };
              } };
              [undeclared3] = it;
            }
            try { s3(); print('s3 no throw'); }
            catch (e) { print('s3', e.constructor.name, globalThis.undeclared3); }
            function s4() {
              'use strict';
              ({ undeclared4 } = { get undeclared4() { globalThis.undeclared4 = 1; return 2; } });
            }
            try { s4(); print('s4 no throw'); }
            catch (e) { print('s4', e.constructor.name, globalThis.undeclared4); }
            function l1() { undeclared5 = (globalThis.undeclared5 = 5, 6); return undeclared5; }
            print('sloppy', l1());
            globalThis.pre5 = 1;
            function s5() { 'use strict'; pre5 = (delete globalThis.pre5, 2); }
            try { s5(); print('s5 no throw'); }
            catch (e) { print('s5', e.constructor.name, 'pre5' in globalThis); }
            var log6 = [];
            Object.defineProperty(globalThis, 'acc6', {
              get: function () { log6.push('get'); return 0; },
              set: function (v) { log6.push(v); },
              configurable: true,
            });
            function s6() { 'use strict'; acc6 = id(3); }
            s6(); s6();
            print('s6', log6.join());
            function s7() { 'use strict'; return pre1 = id(9); }
            print('s7', s7(), pre1);
            function l2() {
              try { (class { [undeclared7 = id(1)]() {} }); return 'no throw'; }
              catch (e) { return e.constructor.name + ' ' + typeof undeclared7; }
            }
            print('class key', l2());
            function l3() {
              try { (class { [undeclared8 = (0, 1)]() {} }); return 'no throw'; }
              catch (e) { return e.constructor.name + ' ' + typeof undeclared8; }
            }
            print('class key no code', l3());
            function s9() { 'use strict'; let i = 2; pre1 = i * 3; return pre1; }
            print('s9', s9());
            function s10() { 'use strict'; let i = 1; undeclared10 = i + 1; }
            try { s10(); print('s10 no throw'); }
            catch (e) { print('s10', e.constructor.name, typeof undeclared10); }
            "#
        ),
        lines(&[
            "s1 ReferenceError 5",
            "s2 2",
            "s3 ReferenceError 0",
            "s4 ReferenceError 1",
            "sloppy 6",
            "s5 ReferenceError false",
            "s6 3,3",
            "s7 9 9",
            "class key ReferenceError undefined",
            "class key no code ReferenceError undefined",
            "s9 6",
            "s10 ReferenceError undefined",
        ])
    );
}
