// What a front hands on: a new key on a dictionary-mode object, string keys of an Array, and a
// trap that the handler inherits.
function warm(f, a, b, c) { var r; for (var i = 0; i < N; i++) r = T(() => f(a, b, c)); return r; }
function slow(o) { for (var i = 0; i < 40; i++) o['p' + i] = i; for (i = 0; i < 40; i++) delete o['p' + i]; o.p1 = 1; return o; }
var log = [];
function flush() { var s = log.join(); log = []; return s; }
// A new key: the site is warm and `n` is gone again before each store.
function add(o, v) { 'use strict'; o.n = v; return Object.hasOwn(o, 'n') + ' ' + o.n; }
function addSloppy(o, v) { o.n = v; return Object.hasOwn(o, 'n') + ' ' + o.n; }
function again(o, v) { delete o.n; return add(o, v); }
function againSloppy(o, v) { delete o.n; return addSloppy(o, v); }
function attrs(o) { return JSON.stringify(Object.getOwnPropertyDescriptor(o, 'n')); }
var d = slow({ a: 1 }); print(warm(again, d, 5), warm(againSloppy, d, 6), Object.keys(d).join(), attrs(d));
var up = {}, e = slow(Object.create(up)); print(warm(again, e, 1));
Object.defineProperty(up, 'n', { value: 'fixed', writable: false, configurable: true });
print(warm(again, e, 2), warm(againSloppy, e, 2));
Object.defineProperty(up, 'n', { get() { return 'got'; }, set: undefined });
print(warm(again, e, 3), warm(againSloppy, e, 3));
Object.defineProperty(up, 'n', { set(v) { if (log.length < 2) log.push(v, this === e); } });
print(warm(again, e, 4), flush());
Object.defineProperty(up, 'n', { set(v) { throw new RangeError('no ' + v); } });
print(warm(again, e, 5));
delete up.n; print(warm(again, e, 6), attrs(e));
var ways = {
  proxy: new Proxy({}, { set(t, k, v, r) { if (log.length < 3) log.push(k, v, r === ways.o); return Reflect.set(t, k, v, r); } }),
  refuse: new Proxy({}, { set() { return false; } }), plainProxy: new Proxy({}, {}),
  args: (function () { return arguments; })(1), array: [1], view: new Uint8Array(2), text: new String('ab'), fn: function () {}, none: null };
for (var w of Object.keys(ways)) { ways.o = slow(Object.create(ways[w])); print(w, warm(again, ways.o, w), T(() => againSloppy(ways.o, 2)), flush()); }
var shut = Object.preventExtensions(slow({ a: 1 })); print(warm(again, shut, 1), warm(againSloppy, shut, 1));
var F = slow(function () {}); print(warm(again, F, 'static'), typeof F.prototype);
function setProto(f, v) { 'use strict'; f.prototype = v; return f.prototype; }
print(warm(setProto, slow(function () {}), 3), warm(setProto, slow(() => 1), 4), warm(setProto, slow(class { }), 5).slice(0, 9));
// The table grows under the same sites, past 8 entries.
function fill(o, v) { o.k0 = v; o.k1 = v; o.k2 = v; o.k3 = v; o.k4 = v; o.k5 = v; o.k6 = v; o.k7 = v; o.k8 = v; o.k9 = v; return Object.keys(o).join('') + o.k9; }
function filled(v) { return fill(slow({}), v); }
print(warm(filled, 7));
// A setter that changes its receiver.
var c = slow(Object.create({ set n(v) { Object.defineProperty(this, 'n', { value: v * 2, configurable: true, writable: true }); } })); print(warm(again, c, 21), attrs(c));
// String keys of an Array, through one site.
function at(o, k) { return o[k]; }
var a = [1, , 3.5, 'x']; print(warm(at, a, '0'), warm(at, a, '1'), warm(at, a, '2'), warm(at, a, '9'), warm(at, a, 'length'), typeof warm(at, a, 'push'));
Array.prototype[1] = 'inherited'; print(at(a, '1'), at(a, '9')); delete Array.prototype[1]; print(at(a, '1'));
a.length = 1; print(at(a, '2'), at(a, 'length')); a.push(2); print(at(a, '1'), at(a, 'length'), at(a, '01'), at(a, '-0'), at(a, '1.0'));
Object.defineProperty(a, 1, { get() { return 'getter ' + (this === a); } }); print(warm(at, a, '1'), warm(at, a, '0'), at(a, 'length'));
print(warm(at, Object.freeze([5, 6]), '1'), warm(at, [0.5, 1.5], '1'), warm(at, slow([7, 8]), '1'), warm(at, slow([7, 8]), 'p1'));
var far = []; far[4294967294] = 'last'; print(warm(at, far, '4294967294'), warm(at, far, 'length'), warm(at, far, '4294967295'));
class Sub extends Array { get x() { return this.length; } } var sub = Sub.of(4, 5); print(warm(at, sub, 'x'), warm(at, sub, '1'), warm(at, sub, 'length'));
var on = Object.create([8, 9]); print(warm(at, on, '1'), warm(at, on, 'length'), warm(at, new String('abc'), '1'), warm(at, new String('abc'), 'length'));
var sum = ''; for (var i in [3, 4, 5]) sum += at([3, 4, 5], i); print(sum);
// A handler that is a class instance: the trap, its `this`, and each change on the way to it.
function get(p) { return p.v; }
function set(p, v) { 'use strict'; p.v = v; return p.v; }
class Base { constructor(n) { this.n = n; } get(t, k) { return this.n + ':' + String(k); } }
class Mid extends Base { set(t, k, v) { t[k] = v; if (log.length < 2) log.push(this.n, v); return true; } }
class Leaf extends Mid { }
var t = { v: 't' }, h = new Leaf('one'), p = new Proxy(t, h), q = new Proxy(t, new Leaf('two'));
print(warm(get, p), warm(get, q), warm(set, p, 3), flush(), t.v);
Mid.prototype.get = () => 'mid'; print(warm(get, p), get(q)); Mid.prototype.get = () => 'mid 2'; print(warm(get, p));
delete Mid.prototype.get; print(warm(get, p));
h.get = () => 'own'; print(warm(get, p), get(q)); delete h.get; print(warm(get, p));
Object.defineProperty(Leaf.prototype, 'get', { get() { var n = this.n; return () => 'accessor ' + n; }, configurable: true }); print(warm(get, p), get(q));
Object.defineProperty(Leaf.prototype, 'get', { get: undefined }); print(warm(get, p));
Object.defineProperty(Leaf.prototype, 'get', { value: undefined }); print(warm(get, p)); Object.defineProperty(Leaf.prototype, 'get', { value: null }); print(warm(get, p));
Object.defineProperty(Leaf.prototype, 'get', { value: 1 }); print(warm(get, p).slice(0, 9)); delete Leaf.prototype.get; print(warm(get, p));
Object.setPrototypeOf(Leaf.prototype, new Proxy({}, { get: (x, k, r) => k === 'get' ? () => 'from a proxy ' + (r === h) : undefined })); print(warm(get, p));
Object.setPrototypeOf(Leaf.prototype, null); print(warm(get, p), get(q)); Object.setPrototypeOf(Leaf.prototype, Base.prototype); print(warm(get, p));
// More handler shapes than the cache has rows, with and without a trap.
var ps = []; for (var i = 0; i < 24; i++) { var hi = {}; hi['s' + i] = i; if (i % 3 === 0) hi.get = () => 'x'; ps.push(new Proxy({ v: i }, hi)); }
print(warm(() => ps.map(get).join('')));
