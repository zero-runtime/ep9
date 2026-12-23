// The calls of proxy traps: each kind of trap function and of handler, with `this`, the arguments,
// a throw and a wrong result.
var log = [], target = { a: 1, b: 2 };
function line(k, args, self, h) { log.push(k + '(' + args.length + (self === h ? ' h' : ' ?') + (args[0] === target ? ' t' : ' ?') + ' ' + args.slice(1).map(function (x) { return x === target ? 't' : x !== null && typeof x === 'object' ? 'o' : String(x); }) + ')'); }
var names = ['get', 'set', 'has', 'deleteProperty', 'ownKeys', 'getOwnPropertyDescriptor', 'defineProperty', 'getPrototypeOf', 'setPrototypeOf', 'isExtensible', 'preventExtensions'];
var h = {}; names.forEach(function (n) { h[n] = function () { line(n, Array.prototype.slice.call(arguments), this, h); return Reflect[n].apply(null, arguments); }; });
var p = new Proxy(target, h);
function use(p) { return [p.a, p.b = 3, 'a' in p, delete p.zz, Object.keys(p).join('+'), Object.getOwnPropertyDescriptor(p, 'a').value, Reflect.defineProperty(p, 'c', { value: 1, configurable: true, enumerable: true, writable: true }), Object.getPrototypeOf(p) === Object.prototype, Reflect.setPrototypeOf(p, Object.prototype), Object.isExtensible(p), p.toString === Object.prototype.toString, p[Symbol.iterator], delete p.c, JSON.stringify(p), Object.assign({}, p).b, (function () { var r = []; for (var k in p) r.push(k); return r.join('+'); })()].map(String).join(' '); }
for (var i = 0; i < 3; i++) { log = []; print(use(p)); print(log.join(' ')); }
// The kinds of a trap function.
class K { static get() { return 'static'; } } var other = createRealm(), bound = function (q, t, k) { return [this.q, q, k].join('/'); }.bind({ q: 'bound' }, 'first');
var traps = {
  arrow: (t, k) => 'arrow ' + String(k), sloppy: function (t, k) { return typeof this + String(k) + arguments.length; }, strict: function (t, k, r) { 'use strict'; return [this === hh, r === q, arguments.length].join(); }, bound: bound, class: K, method: K.get, host: Reflect.get, foreign: other.eval('(function (t, k) { return [this === globalThis, k, t.a].join(); })'),
  generator: function* () { yield 1; }, async: async function () { return 1; }, proxy: new Proxy(function (t, k) { return 'inner ' + String(k); }, {}), rest: (...r) => r.length, defaults: (t, k, r, z = 'z') => z, thrower: function () { throw new Error('get'); }, deep: function (t, k) { return k === 'end' ? 'deep' : q.end; }, number: 5, object: {}, nothing: undefined, nil: null
};
var hh, q; for (var k in traps) { hh = { get: traps[k] }; q = new Proxy({ a: 1, x: 'own' }, hh); for (var i = 0; i < 3; i++) if (i === 2) print(k, T(function () { var v = q.x; return Object.prototype.toString.call(v) + (v !== null && typeof v === 'object' ? '' : String(v)); })); else T(function () { return q.x; }); }
// The invariants are checked after the call; a trap that changes its handler and its target.
var fixed = Object.defineProperty({}, 'f', { value: 1 }); print(T(function () { return new Proxy(fixed, { get: function () { return 2; } }).f; }), T(function () { return new Proxy(fixed, { get: function () { return 1; } }).f; }), T(function () { return 'f' in new Proxy(fixed, { has: function () { return false; } }); }), T(function () { 'use strict'; new Proxy({}, { set: function () { return false; } }).x = 1; }), T(function () { return Object.keys(new Proxy({}, { ownKeys: function () { return ['a', 'a']; } })); }));
var ch = { get: function (t, k) { ch.get = function () { return 'second'; }; delete t.a; return 'first'; } }, ct = { a: 1 }, cp = new Proxy(ct, ch); print(cp.a, cp.a, Object.keys(ct).length); var rv = Proxy.revocable({}, { get: function () { rv.revoke(); return 'last'; } }); print(rv.proxy.x, T(function () { return rv.proxy.x; }));
var fp = new Proxy(function f(a) { return a; }, { apply: function (t, s, a) { return [typeof t, s === undefined, a.length, t.apply(s, a)].join(); }, construct: function (t, a, n) { return { n: n === fp, l: a.length }; } }); print(fp(5, 6), new fp(1).n, new fp(1, 2).l, [1, 2].map(fp).join('|'), Reflect.construct(fp, [], K).n);
// A long recursion through traps ends with a RangeError, and the next call works.
var rp = new Proxy({}, { get: function (t, k) { return rp[k]; } }); print(T(function () { return rp.x; }), new Proxy({}, { get: function () { return 'ok'; } }).x);
var sum = 0, ap = new Proxy([1, 2, 3], { get: function (t, k, r) { return Reflect.get(t, k, r); } }); for (var i = 0; i < N * 5; i++) { for (var x of ap) sum += x; sum += new Proxy({ v: i }, { get: function (t, k) { return [t[k]][0]; } }).v - i; } print(sum === N * 30);
