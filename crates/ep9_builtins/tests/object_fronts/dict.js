function getA(o) { return o.a; }
function getZ(o) { return o.z; }
function getS(o, k) { return o[k]; }
function setA(o, v) { 'use strict'; o.a = v; return o.a; }
function setSloppy(o, v) { o.a = v; return o.a; }
function len(o) { return o.length; }
function proto(f) { return typeof f.prototype; }
// `slow`: an object in dictionary mode (it was used as a map).
function slow(o) { for (var i = 0; i < 40; i++) o['p' + i] = i; for (i = 0; i < 40; i++) delete o['p' + i]; o.p1 = 1; return o; }
var s = Symbol('s'), log = [];
function warm(f, a, b) { var r; for (var i = 0; i < N; i++) r = T(() => f(a, b)); return r; }
var d = slow({ a: 1, b: 2, [s]: 's' });
print(warm(getA, d), warm(getZ, d), warm(getS, d, s), warm(getS, d, 'b'));
// The value, the kind and the presence of the property change under the warm site.
d.a = 5; print(getA(d));
Object.defineProperty(d, 'a', { get() { return 'get ' + (this === d); }, set(v) { log.push(v); }, configurable: true, enumerable: true });
print(warm(getA, d), setA(d, 7), log.join());
Object.defineProperty(d, 'a', { get: undefined });
print(getA(d), T(() => setA(d, 8)), log.join());
Object.defineProperty(d, 'a', { set: undefined });
print(getA(d), T(() => setA(d, 8)), T(() => setSloppy(d, 8)));
Object.defineProperty(d, 'a', { value: 3, writable: false });
print(getA(d), T(() => setA(d, 8)), T(() => setSloppy(d, 9)));
delete d.a; print(getA(d));
Object.prototype.a = 'inherited'; print(getA(d), T(() => setA(d, 'own')), Object.hasOwn(d, 'a'));
delete d.a;
Object.defineProperty(Object.prototype, 'a', { get() { return this === d; }, set(v) { log.push('proto ' + v); }, configurable: true });
print(getA(d), setA(d, 4), log.join(), Object.hasOwn(d, 'a'));
delete Object.prototype.a; print(getA(d), setA(d, 4), Object.hasOwn(d, 'a'));
// A frozen, a sealed and a non-extensible one.
Object.freeze(d); print(getA(d), T(() => setA(d, 1)), T(() => setSloppy(d, 1)));
var e = Object.preventExtensions(slow({ b: 1 }));
print(warm(getA, e), T(() => setA(e, 1)), T(() => setSloppy(e, 1)));
// Functions: the lazy prototype, the statics; no prototype on an arrow function.
var F = slow(function (x, y) {}); F.a = 1;
print(warm(getA, F), warm(len, F), warm(proto, F), warm(proto, slow(() => 1)), warm(proto, slow(function () {})));
F.prototype = 1; print(proto(F));
// Arrays, wrappers and arguments objects answer `length` and the indices in any mode.
var arr = slow([1, 2, 3]), str = slow(new String('abcd')), args = slow((function () { return arguments; })(1, 2, 3, 4, 5));
print(warm(len, arr), warm(len, str), warm(len, args), warm(len, slow({ length: 'own' })));
arr.push(4); print(len(arr), getS(arr, '3'), getS(arr, '4'), getS(str, '1'), getS(str, 'length'), getS(args, '4'));
arr.length = 1; print(len(arr), getS(arr, '1'));
// A chain with a proxy, an arguments object and elements.
var viaProxy = slow(Object.create(new Proxy({}, { get: (t, k, r) => String(k) + (r === viaProxy) })));
print(warm(getA, viaProxy), warm(getS, viaProxy, s), warm(getS, viaProxy, '1'));
var viaArgs = slow(Object.create(args)); print(warm(getS, viaArgs, '2'), warm(getS, viaArgs, '9'), warm(len, viaArgs));
var viaEls = slow(Object.create(slow({ 0: 'el', a: 'up' }))); print(warm(getS, viaEls, '0'), warm(getS, viaEls, '1'), warm(getA, viaEls));
var bare = slow(Object.create(null)); print(warm(getA, bare), warm(getS, bare, 'toString'), warm(getS, bare, s));
// A getter that changes its own object, one that throws, and one that recurses.
var g = slow({ get a() { delete this.a; this.a = 'made'; return 'first'; } });
print(getA(g), getA(g), Object.keys(g).join());
var t = slow({ get a() { throw new RangeError('from a'); }, set a(v) { throw new TypeError('to a ' + v); } });
print(warm(getA, t), warm(setA, t, 2));
var r = slow({ n: 0, get a() { return this.n++ < 50 ? getA(this) + 1 : 0; } }); print(getA(r));
// A megamorphic site: 40 shapes, then the dictionary-mode ones again.
var many = []; for (var i = 0; i < 40; i++) { var m = { a: i }; m['q' + i] = i; many.push(m, slow({ a: -i })); }
var sum = 0; for (var i = 0; i < 4; i++) for (var m of many) sum += getA(m) * (setA(m, m.a) === m.a);
print(sum, len(arr), getA(viaEls), many.map(getA).join());
