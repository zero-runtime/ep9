function get(p) { return p.a; }
function set(p, v) { 'use strict'; p.a = v; return 'set'; }
function has(p) { return 'a' in p; }
function warm(f, a, b) { var r; for (var i = 0; i < N; i++) r = T(() => f(a, b)); return r; }
var h = {}, target = { a: 't' }, p = new Proxy(target, h);
print(warm(get, p), warm(set, p, 'u'), warm(has, p), target.a);
// "No trap" ends when the handler, its prototype or Object.prototype gets one.
h.get = () => 1; print(get(p)); h.get = () => 2; print(warm(get, p)); h.get = undefined; print(get(p));
h.get = null; print(get(p)); delete h.get; print(warm(get, p));
Object.prototype.get = () => 'from Object.prototype'; print(get(p)); delete Object.prototype.get; print(warm(get, p));
Object.prototype.has = () => true; delete target.a; print(has(p)); delete Object.prototype.has; print(has(p));
target.a = 'back';
var base = {}, h2 = Object.create(base), p2 = new Proxy(target, h2);
print(warm(get, p2)); base.get = () => 'base'; print(warm(get, p2)); base.get = () => 'base 2'; print(get(p2));
Object.setPrototypeOf(h2, null); print(get(p2)); Object.setPrototypeOf(h2, base); print(get(p2)); delete base.get; print(get(p2));
// A trap that is not a function, and an accessor on the handler: read at every use.
h.get = 7; print(warm(get, p)); h.get = {}; print(warm(get, p)); delete h.get;
var reads = 0; Object.defineProperty(h, 'get', { get() { reads++; return () => reads; }, configurable: true });
print(get(p), get(p), get(p), reads); delete h.get; print(get(p));
// A handler that is a prototype, one with many properties (fields out of line), one in
// dictionary mode, a class instance, a frozen one, a namespace object, a proxy.
var up = { get: () => 'up' }, down = Object.create(up), pu = new Proxy({}, up); print(warm(get, pu), down.x);
up.get = () => 'up 2'; print(get(pu)); delete up.get; print(get(pu));
var big = {}; for (var i = 0; i < 30; i++) big['k' + i] = i; big.get = () => 'big'; big.set = () => true;
var pb = new Proxy({}, big); print(warm(get, pb), warm(set, pb, 1)); big.get = () => 'big 2'; print(get(pb));
delete big.k3; print(warm(get, pb)); delete big.get; print(get(pb));
class H { get(t, k) { return this.n + k; } constructor(n) { this.n = n; } }
var pc = new Proxy({}, new H('one ')), pd = new Proxy({}, new H('two ')); print(warm(get, pc), get(pd));
H.prototype.get = () => 'patched'; print(get(pc), get(pd));
print(warm(get, new Proxy({ a: 'plain' }, Object.freeze({}))), warm(get, new Proxy({ a: 'reflect' }, Reflect)), warm(has, new Proxy({ a: 1 }, Reflect)));
var names = []; print(warm(get, new Proxy({ a: 'end' }, new Proxy({}, { get(t, k) { if (names.length < 3) names.push(k); return undefined; } }))), names.join());
var rv = Proxy.revocable({ a: 1 }, h); print(warm(get, rv.proxy)); rv.revoke(); print(T(() => get(rv.proxy)), T(() => has(rv.proxy)));
// The other traps: a warm "no trap", then a trap.
var fn = new Proxy(function (x) { return x; }, h);
var ops = {
  apply: () => fn(1), construct: () => typeof new fn(1), deleteProperty: () => delete fn.zz, ownKeys: () => Object.keys(fn).length,
  getOwnPropertyDescriptor: () => typeof Object.getOwnPropertyDescriptor(fn, 'length'), defineProperty: () => Reflect.defineProperty(fn, 'yy', { value: 1, configurable: true }),
  getPrototypeOf: () => Object.getPrototypeOf(fn) === Function.prototype, setPrototypeOf: () => Reflect.setPrototypeOf(fn, Function.prototype),
  isExtensible: () => Reflect.isExtensible(fn), preventExtensions: () => T(() => { throw new Error('not run'); }) };
for (var k in ops) {
  var before = warm(ops[k]);
  h[k] = () => { throw new RangeError('trap ' + k); };
  var during = k === 'preventExtensions' ? T(() => Reflect.preventExtensions(fn)) : warm(ops[k]);
  delete h[k]; print(k, before, during, warm(ops[k]) === before);
}
