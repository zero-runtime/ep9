// The parts of the engine that keep a shape, an accessor or a key: each at a warm site, on objects that lost a property,
// changed an attribute, got a new prototype or a lock.
var put = (o, k, v) => { 'use strict'; o[k] = v; return 'ok'; };
var dump = o => Reflect.ownKeys(o).map(k => { var d = Object.getOwnPropertyDescriptor(o, k); return String(k) + (d.writable ? 'w' : '') + (d.enumerable ? 'e' : '') + (d.configurable ? 'c' : '') + ('value' in d ? '=' + (typeof d.value === 'object' ? 'o' : typeof d.value === 'function' ? 'f' : String(d.value)) : '=' + (d.get ? 'g' : '') + (d.set ? 's' : '')); }).join() + (Object.isExtensible(o) ? '' : '!');
var made = () => ({ a: 1, b: 2, c: 3 });
var CHANGE = {
  none: o => o, del: o => { delete o.a; return o; }, last: o => { delete o.c; return o; }, back: o => { delete o.a; o.a = 9; return o; },
  ro: o => Object.defineProperty(o, 'b', { writable: false }), hidden: o => Object.defineProperty(o, 'b', { enumerable: false }),
  acc: o => Object.defineProperty(o, 'b', { get() { return this.c + 40; }, set(v) { this.c = v; }, enumerable: true, configurable: true }),
  proto: o => Object.setPrototypeOf(o, { p: 7, get q() { return this.c; } }), lock: Object.preventExtensions, seal: Object.seal, freeze: Object.freeze,
  delfreeze: o => { delete o.a; return Object.freeze(o); }
};
// Each site sees one kind of change N times, then all kinds in turn: one shape, a few, many.
function at(name, site) {
  var fresh = () => new Function('return ' + site)(), S = [fresh, fresh, fresh].map(f => f()), out = [];
  for (var k in CHANGE) { var one = fresh(), r; for (var i = 0; i < N; i++) r = T(() => one(CHANGE[k](made()))); out.push(k + ':' + r); }
  print(name, out.join(' | '));
  var keys = Object.keys(CHANGE), bad = [];
  S.forEach((f, w) => { var use = keys.slice(0, w === 0 ? 2 : w === 1 ? 4 : keys.length); for (var i = 0; i < N; i++) use.forEach((k, j) => { var got = k + ':' + T(() => f(CHANGE[k](made()))); if (got !== out[j]) bad.push(w + ' ' + i + ' ' + got); }); });
  if (bad.length) print(name, 'WRONG', bad.slice(0, 3).join(' / '));
}
globalThis.D = dump; globalThis.TT = f => T(f).replace(/^(\w+Error): .*/, '$1'); globalThis.SRC = { b: 20, d: 30 }; globalThis.SRC2 = Object.freeze({ a: 5, z: 6 });
at('load', 'function (o) { return [o.a, o.b, o.c, o.d, o.p, o.q].join(); }');
at('store', 'function (o) { "use strict"; var r = TT(function () { o.b = 5; return o.b; }); return r + " " + D(o); }');
at('add', 'function (o) { "use strict"; var r = TT(function () { o.d = 5; return o.d; }); return r + " " + D(o); }');
at('sloppy add', 'function (o) { o.d = 5; o.a = 6; return D(o); }');
at('keyed', 'function (o) { var s = ""; for (var k of ["a", "b", "c", "d"]) { o[k] = k; s += o[k]; } return s + D(o); }');
at('assign', 'function (o) { "use strict"; return TT(function () { Object.assign(o, SRC); return "ok"; }) + " " + D(o); }');
at('assign from', 'function (o) { return D(Object.assign({}, o)) + " " + D(Object.assign({ b: 0 }, SRC2, o)); }');
at('spread', 'function (o) { var { b, ...rest } = o; return D({ ...o, y: 1 }) + " " + b + " " + D(rest); }');
at('JSON', 'function (o) { return JSON.stringify(o) + JSON.stringify([o, o]) + JSON.stringify({ o: o }, null, 1).length; }');
at('keys', 'function (o) { var s = Object.keys(o).join() + Object.values(o).join() + Object.entries(o).length + Object.getOwnPropertyNames(o).join(); for (var k in o) s += k; return s; }');
at('Map key', 'function (o) { var m = new Map([[o, 1]]), w = new WeakMap([[o, 2]]), s = new Set([o]); o.d = 1; Object.freeze(o); return [m.get(o), w.get(o), s.has(o), new WeakSet([o]).has(o), D(o)].join(); }');
at('private', 'function (o) { class R { constructor(x) { return x; } } class P extends R { #p = 1; static add(x) { new P(x); return x.#p++ + x.#p; } static has(x) { return #p in x; } } return P.has(o) + (Object.isExtensible(o) ? P.add(o) : "-") + P.has(o) + D(o); }');
at('super', 'function (o) { "use strict"; var h = { __proto__: { set b(v) { this.via = v; } }, s(v) { super.b = v; super.n = v; return super.b; } }; return TT(function () { return h.s.call(o, 8); }) + D(o); }');
at('reflect', 'function (o) { return [Reflect.set(o, "b", 1), Reflect.set(o, "n", 1), Reflect.set({}, "b", 4, o), Reflect.defineProperty(o, "b", { value: 5 }), Reflect.deleteProperty(o, "c"), Reflect.has(o, "a"), D(o)].join(); }');
at('proto of', 'function (o) { var c = Object.create(o), r = TT(function () { "use strict"; c.b = 1; return "ok"; }); return [c.a, c.b, c.c, r, D(c)].join(); }');
at('freeze again', 'function (o) { Object.seal(o); Object.freeze(o); Object.preventExtensions(o); return [Object.isFrozen(o), Object.isSealed(o), D(o)].join(); }');

// groupBy and fromEntries make objects with own adds; a frozen result takes no more.
for (var i = 0, last; i < N; i++) {
  var g = Object.groupBy([1, 2, 3, 4], v => ['odd', 'even', 1][v % 3]), e = Object.fromEntries([['x', 1], ['y', 2], ['x', 3], [0, 4]]);
  delete e.x; Object.freeze(g); last = [dump(g), dump(e), T(() => put(g, 'more', 1)), T(() => { e.x = 1; return dump(e); })].join(' ');
}
print('own adds', last);

// The name and the length of a bound function come from a kept answer for the shape of the target.
var BIND = Function.prototype.bind, bound = f => { var b = BIND.call(f, null, 1); return b.name + '/' + b.length + '/' + ('prototype' in b); };
var F = [f => f, f => { delete f.name; return f; }, f => { delete f.length; return f; }, f => Object.defineProperty(f, 'name', { value: 'other' }), f => Object.defineProperty(f, 'length', { value: 7 }), f => Object.defineProperty(f, 'name', { get: () => 'got' }), f => Object.setPrototypeOf(f, { name: 'up', length: 9 }), f => { Object.setPrototypeOf(f, { name: 'up', length: 9 }); delete f.name; delete f.length; return f; }, Object.freeze, f => { f.x = 1; delete f.name; f.name = 'late'; return f; }];
F.forEach((c, i) => { for (var j = 0, r; j < N; j++) r = T(() => bound(c(function plain(a, b, c) {}))) + ' ' + T(() => bound(c((a, b) => a))); print('bind', i, r); });

// Default constructors, a class whose parent changes, fields after a changed prototype.
for (var i = 0, r; i < N; i++) {
  class A { x = 1; } class B extends A {} class C extends B { y = 2; z = 'k'; } class E { w = 5; get v() { return this.w; } }
  r = [dump(new C)]; delete C.name; r.push(dump(new C)); Object.setPrototypeOf(B, E); r.push(dump(new C), new C instanceof A); Object.freeze(C); Object.freeze(C.prototype); r.push(dump(new C), T(() => put(C, 's', 1)));
  Object.setPrototypeOf(B.prototype, E.prototype); r.push(new C().v, T(() => { Object.setPrototypeOf(B, () => 1); return dump(new C); }).slice(0, 9));
}
print('classes', r.join(' '));

// Fields that hold the same constant in each object of a class, in objects that left the shape and came back.
class K { constructor(v) { this.k = 1; this.n = v; if (v === 2) { delete this.k; this.k = 7; } if (v === 3) { delete this.n; this.n = 8; } } }
var read = o => o.k * 100 + o.n; for (var i = 0, r; i < N; i++) r = [0, 1, 2, 3, 4].map(v => read(new K(v))).join(); print('constants', r);

// A getter that only reads a field, and one that does more; the receiver and the holder change.
class G { constructor() { this.f = 1; this.g = 2; } get one() { return this.f; } get two() { return this.g + this.f; } set one(v) { this.f = v; } }
var gets = o => o.one + '/' + o.two, sets = (o, v) => { 'use strict'; o.one = v; return o.f; }; var GS = [o => o, o => { delete o.f; return o; }, o => { delete o.f; o.f = 4; return o; }, Object.freeze, o => Object.setPrototypeOf(o, Object.create(G.prototype)), o => Object.setPrototypeOf(o, { one: 5 }), o => Object.defineProperty(o, 'one', { value: 6 }), o => Object.defineProperty(o, 'f', { get: () => 11 })];
var each = () => GS.map(c => T(() => gets(c(new G))) + ' ' + T(() => sets(c(new G), 3))).join(' | ');
for (var i = 0, r; i < N; i++) r = each(); print('getters', r);
Object.defineProperty(G.prototype, 'one', { get() { return 'new'; } }); for (var i = 0; i < N; i++) r = each(); print('new getter', r); delete G.prototype.two; for (var i = 0; i < N; i++) r = each(); print('no getter', r);
Object.freeze(G.prototype); for (var i = 0; i < N; i++) r = each(); print('frozen getter', r, T(() => put(G.prototype, 'two', 1)));

// `typeof` and loads of a global name that comes, changes and goes.
var ty = () => typeof late1, lo = () => late1, tg = () => { for (var i = 0, s; i < N; i++) s = ty() + T(lo); return s; }, r = [tg()];
globalThis.late1 = 1; r.push(tg()); delete globalThis.late1; r.push(tg()); Object.defineProperty(globalThis, 'late1', { get: () => 'g', configurable: true }); r.push(tg()); Object.defineProperty(globalThis, 'late1', { value: 3, writable: false }); r.push(tg(), T(() => put(globalThis, 'late1', 4)).slice(0, 47)); delete globalThis.late1; r.push(tg());
print('global', r.join(' '));

// RegExp objects: the index is an own property of its own kind.
[x => x, x => Object.defineProperty(x, 'lastIndex', { writable: false }), Object.freeze, x => { x.u = 1; x.v = 2; delete x.u; return x; }, x => Object.setPrototypeOf(x, Object.create(RegExp.prototype))].forEach((c, i) => { for (var j = 0, r; j < N; j++) { var x = c(/b/g); r = [T(() => x.exec('abc').index), x.lastIndex, T(() => x.test('abc')), T(() => 'abcb'.replace(x, '-')), x.lastIndex, dump(x)].map(t => String(t).slice(0, 9)).join(); } print('RegExp', i, r); });

// Object.prototype.toString, instanceof, and an iterator that a prototype gets, loses and gets again.
class Tag { get [Symbol.toStringTag]() { return 'T' + (this.n | 0); } static [Symbol.hasInstance](o) { return o.n === 1; } } var str = o => Object.prototype.toString.call(o), ins = o => o instanceof Tag, r = [];
for (var c of [o => o, o => { delete o.n; return o; }, Object.freeze, o => Object.setPrototypeOf(o, null), o => Object.defineProperty(o, Symbol.toStringTag, { value: 'own' }), o => { delete Tag.prototype[Symbol.toStringTag]; return o; }, o => { delete Tag[Symbol.hasInstance]; return o; }]) { for (var i = 0, s; i < N; i++) { var o = new Tag; o.m = 1; o.n = 1; o = c(o); s = str(o) + ins(o); } r.push(s); } print('tags', r.join(' '));
class List { *[Symbol.iterator]() { yield this.v; } } var all = o => { var s = ''; for (var x of o) s += x; return s + [...o].length; };
for (var i = 0, r; i < N; i++) { var l = new List; l.v = 1; l.w = 2; r = [T(() => all(l))]; delete l.v; r.push(T(() => all(l))); var it = List.prototype[Symbol.iterator]; delete List.prototype[Symbol.iterator]; r.push(T(() => all(l)).slice(0, 9)); List.prototype[Symbol.iterator] = it; r.push(T(() => all(Object.freeze(l)))); } print('iterators', r.join(' '));
