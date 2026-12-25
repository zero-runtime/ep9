// Functions of Object, Reflect and Function as a program calls them, for each kind of value.
// A long line ends in the hash of its rest.
function put() {
  var s = Array.prototype.join.call(arguments, ' '), h = 0;
  for (var i = 160; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(s.length > 180 ? s.slice(0, 160) + ' ..' + s.length + ':' + h : s);
}
function show(a, d) {
  if (typeof a === 'string') return '"' + a + '"';
  if (typeof a === 'symbol') return a.toString();
  if (a === null || typeof a !== 'object') return Object.is(a, -0) ? '-0' : typeof a === 'function' ? 'fn' : typeof a === 'bigint' ? a + 'n' : String(a);
  if (d > 2) return '..';
  return (Array.isArray(a) ? 'A' : '') + '{' + Reflect.ownKeys(a).map(function (k) { var p = Object.getOwnPropertyDescriptor(a, k); return String(k) + (p.writable === false ? '!' : '') + (p.enumerable ? ':' : '#:') + ('value' in p ? show(p.value, (d || 0) + 1) : 'get'); }) + '}' + (Object.isExtensible(a) ? '' : 'X');
}
var s1 = Symbol('s1'), s2 = Symbol('s2');
class P { constructor() { this.x = 1; this.y = 'z'; } get g() { return 1; } }
var make = {
  empty: function () { return {}; }, small: function () { return { a: 1, b: 'x', c: null }; }, index: function () { return { 2: 'b', 1: 'a', z: 1 }; }, symbols: function () { return { a: 1, [s1]: 2, [s2]: 3 }; },
  hidden: function () { return Object.defineProperty({ a: 1, b: 2 }, 'a', { enumerable: false }); }, getter: function () { return { get a() { return 'got'; }, b: 2 }; }, throws: function () { return { get a() { throw new RangeError('get'); }, b: 2 }; },
  dict: function () { var o = {}; for (var i = 0; i < 40; i++) o['k' + i] = i; for (i = 0; i < 38; i++) delete o['k' + i]; return o; }, big: function () { var o = {}; for (var i = 0; i < 70; i++) o['k' + i] = i; return o; },
  inst: function () { return new P; }, nul: function () { return Object.create(null, { q: { value: 1, enumerable: true } }); }, frozen: function () { return Object.freeze({ a: 1 }); }, sealed: function () { return Object.seal({ a: 1 }); }, fixed: function () { return Object.preventExtensions({ a: 1 }); }, fixedEmpty: function () { return Object.preventExtensions({}); },
  array: function () { return [1, , 'x']; }, frozenArray: function () { return Object.freeze([1, 2]); }, fn: function () { return function nm(a, b) { 'use strict'; }; }, text: function () { return 'hi'; }, wrapped: function () { return new String('hi'); }, num: function () { return 5; }, bool: function () { return true; }, sym: function () { return s1; }, big1: function () { return 5n; }, undef: function () { return undefined; }, nil: function () { return null; },
  proxy: function () { return new Proxy({ a: 1, b: 2 }, {}); }, traps: function () { return new Proxy({ a: 1 }, { ownKeys: function () { return ['a', 'z']; }, getOwnPropertyDescriptor: function (t, k) { return k === 'z' ? undefined : Reflect.getOwnPropertyDescriptor(t, k); } }); },
  args: function () { return (function () { return arguments; })(1, 'b'); }, mapped: function () { return (function (a) { a = 9; return arguments; })(1, 'b'); }, map: function () { return new Map([[1, 2]]); }, typed: function () { return new Uint8Array([1, 2]); }, date: function () { return new Date(0); }, error: function () { var e = new Error('m'); delete e.stack; return e; }
};
var calls = {
  keys: 'Object.keys(o)', values: 'Object.values(o)', entries: 'Object.entries(o)', names: 'Object.getOwnPropertyNames(o)', syms: 'Object.getOwnPropertySymbols(o)', frozen: 'Object.isFrozen(o)', sealed: 'Object.isSealed(o)', ext: 'Object.isExtensible(o)',
  desc: 'Object.getOwnPropertyDescriptor(o, "a")', desc0: 'Object.getOwnPropertyDescriptor(o, 0)', descLength: 'Object.getOwnPropertyDescriptor(o, "length")', descNone: 'Object.getOwnPropertyDescriptor(o)', descs: 'Object.getOwnPropertyDescriptors(o)',
  hasOwn: 'Object.hasOwn(o, "a")', own: 'Object.prototype.hasOwnProperty.call(o, "a")', own0: 'Object.prototype.hasOwnProperty.call(o, 0)', ownSym: 'Object.prototype.hasOwnProperty.call(o, s1)', isEnum: 'Object.prototype.propertyIsEnumerable.call(o, "a")', isEnum0: 'Object.prototype.propertyIsEnumerable.call(o, 0)',
  proto: 'Object.getPrototypeOf(o) === Object.prototype', isProto: 'Object.prototype.isPrototypeOf.call(Object.prototype, o)', create: 'Object.create(o)', create2: 'Object.create(o, { n: { value: 1 } })', create3: 'Object.create(o, undefined)', assign: 'Object.assign({}, o)', assign2: 'Object.assign({ b: 0 }, o, { c: 1 })', assignTo: 'Object.assign(o, { a: "new", n: 1 })',
  freeze: 'Object.freeze(o)', seal: 'Object.seal(o)', object: 'Object(o) === o', tag: 'Object.prototype.toString.call(o)', valueOf: 'Object.prototype.valueOf.call(o) === o', spread: '({ ...o })', rest: '(function ({ a, ...r }) { return r; })(o)', forIn: '(function () { var r = []; for (var k in o) r.push(k); return r; })()', inA: '"a" in o', in0: '0 in o', is: 'Object.is(o, o)',
  rkeys: 'Reflect.ownKeys(o)', rhas: 'Reflect.has(o, "a")', rget: 'Reflect.get(o, "a")', rset: 'Reflect.set(o, "a", 7)', rdesc: 'Reflect.getOwnPropertyDescriptor(o, "a")', rdel: 'Reflect.deleteProperty(o, "a")', toStr: 'o + ""', key: '({ 5: 1, hi: 2, true: 3 })[o]'
};
for (var c in calls) {
  var f = new Function('o', 's1', 'return ' + calls[c]), line = [];
  for (var p in make) {
    if (c === 'toStr' && (p === 'fn' || p === 'date') || (c === 'descs' || c === 'names') && p === 'fn') continue;
    var r, n = 0;
    do { r = T(function () { return show(f(make[p](), s1)); }); } while (++n < 3);
    line.push(p + ' ' + r);
  }
  put(c, line.join(' | '));
}
// A prototype with an enumerable key, and with a symbol for the tag.
Object.prototype.extra = 1;
print('for-in', (function () { var r = []; for (var k in { a: 1 }) r.push(k); for (k in [5]) r.push(k); return r; })());
delete Object.prototype.extra;
var tag = Object.prototype.toString;
P.prototype[Symbol.toStringTag] = 'PP'; print(tag.call(new P), String(new P));
Object.defineProperty(P.prototype, Symbol.toStringTag, { get: function () { return this.x; } }); print(tag.call(new P));
Object.prototype[Symbol.toStringTag] = 'all'; print(tag.call({}), tag.call([]), tag.call(function () { }), tag.call(null), tag.call(5), tag.call(new Date(0)), '' + {}); delete Object.prototype[Symbol.toStringTag];
print(tag.call({}), '' + {}, `${{}}`, String({}), [{}].join());
var lost = { toString: null, valueOf: function () { return 'v'; } }; print('' + lost, `${lost}`, T(function () { return '' + { toString: null, valueOf: null }; }), T(function () { return '' + { toString: function () { return {}; } }; }));
// bind, call and apply.
function g(a, b, c) { return [this === globalThis ? 'global' : typeof this === 'object' && this ? show(this) : String(this), a, b, c, arguments.length].join('/'); }
var o = { t: 1 }, bind = [new Function('g', 'o', 'return g.bind()'), new Function('g', 'o', 'return g.bind(o)'), new Function('g', 'o', 'return g.bind(o, 1)'), new Function('g', 'o', 'return g.bind(o, 1, 2)'), new Function('g', 'o', 'return g.bind(o, 1, 2, 3, 4)')];
for (var b of bind) for (var n = 0; n < 2; n++) { var h = b(g, o); print(h.name, h.length, h(7, 8), show(Object.getOwnPropertyDescriptor(h, 'name')), 'prototype' in h, T(function () { return show(new h(5)); })); }
var named = function () { }; Object.defineProperty(named, 'name', { value: 5 }); print('[' + named.bind(o).name + ']', '[' + (function () { }).bind().name + ']'); Object.defineProperty(named, 'name', { get: function () { return 'dyn'; } }); Object.defineProperty(named, 'length', { value: 7.9 }); print(named.bind(o).name, named.bind(o, 1).length); Object.defineProperty(named, 'length', { value: -Infinity }); print(named.bind(o, 1).length); Object.defineProperty(named, 'length', { value: 'x' }); print(named.bind(o, 1).length);
class K { constructor(a) { this.a = a; } } var KB = K.bind(null, 'k'); print(show(new KB), KB.name, T(function () { return KB(); })); print(T(function () { return Function.prototype.bind.call(5, 1); }), new Proxy(g, {}).bind(o, 1).name);
Object.setPrototypeOf(K, null); print(Function.prototype.bind.call(K, 1).name, Object.getPrototypeOf(Function.prototype.bind.call(K, 1)));
// Primitives with their methods and with getters on the prototypes.
var prims = new Function('o', 'return [o.valueOf(), o.toString(), o.constructor && o.constructor.name].map(String).join()'); for (var n = 0; n < 3; n++) print([5, 'q', true, s1, 6n, -0, NaN].map(prims).join(' '));
for (var C of [Number, String, Boolean, Symbol, BigInt]) print(C.name, [1, 'x', false, s2, 3n, null, undefined, {}, Object(1), Object('x'), Object(false), Object(s2), Object(3n)].map(function (v) { return T(function () { return show(C.prototype.valueOf.call(v)); }) + '/' + T(function () { return C.prototype.toString.call(v); }); }).join(' '));
Object.defineProperty(Number.prototype, 'me', { get: function () { 'use strict'; return typeof this; }, configurable: true }); Object.defineProperty(String.prototype, 'me', { get: function () { return typeof this; }, configurable: true }); print((5).me, 'x'.me, 1.5.me); delete Number.prototype.me; delete String.prototype.me;
print(s1.description, Symbol().description, Symbol('').description === '', Object(s2).description, T(function () { return Object.getOwnPropertyDescriptor(Symbol.prototype, 'description').get.call(1); }));
print(T(function () { return missing; }), typeof missing, typeof undefined, typeof null, typeof s1); globalThis.missing = 1; print(typeof missing); delete globalThis.missing; Object.defineProperty(globalThis, 'late', { get: function () { return 'l'; }, configurable: true }); print(typeof late, late); delete globalThis.late;
// `in` for each kind of key and object.
var keysOf = [0, 1, 2, 3, 7, -1, -0, 1.5, 4294967295, '0', '1', 'length', 'x', Symbol.iterator, Symbol('no'), null, undefined, true, 5n, { toString: function () { return '1'; } }];
Object.prototype[7] = 'above';
var hosts = {
  dense: [1, 2, 3], holes: [1, , 3], doubles: [0.5, , 1.5], long: (function () { var a = [1]; a[9000] = 1; return a; })(), empty: [], frozen: Object.freeze([1, 2]), plain: { 1: 'a', x: 1 }, text: new String('ab'), args: (function () { return arguments; })(1, 2),
  bytes: new Uint8Array(3), detached: (function () { var b = new Uint8Array(3); b.buffer.transfer(); return b; })(), fn: function (a) { }, bare: Object.create(null), sub: new (class extends Array { })(3), own: Object.create({ x: 1, get 1() { return 2; } }),
  proxy: new Proxy([1, 2], { has: function (t, k) { return String(k) === '1'; } }),
};
for (var h in hosts) print('in', h, keysOf.map(function (k) { return T(function () { return (k in hosts[h]) ? 1 : 0; }); }).join(''));
delete Object.prototype[7];
print('in', [1, 'a', null, undefined, Symbol.iterator, 1n].map(function (v) { return T(function () { return 0 in v; }); }).join());
// `typeof` of a name that is nowhere at first: it comes as a global, on a prototype, as an accessor, and goes.
var kindOf = function () { return typeof comes; }, seen = function () { return [kindOf(), kindOf(), kindOf()].join(); }, all = [seen()];
globalThis.comes = 1; all.push(seen()); delete globalThis.comes; all.push(seen());
Object.prototype.comes = 'x'; all.push(seen()); delete Object.prototype.comes; all.push(seen());
Object.defineProperty(Object.prototype, 'comes', { get: function () { return seen; }, configurable: true }); all.push(seen()); delete Object.prototype.comes; all.push(seen());
globalThis.comes = 1n; all.push(seen()); globalThis.comes = null; all.push(seen()); delete globalThis.comes; all.push(seen());
print('typeof', all.join(' '));
var early = function () { return typeof dead; }; print('dead', T(early), T(early), T(early)); let dead = 5; print('dead', T(early), T(early));
// for-in over an Array that changes in the loop.
var changes = {
  pop: function (a) { a.pop(); }, shift: function (a) { a.shift(); }, push: function (a) { if (a.length < 9) a.push(1); }, next: function (a, k) { delete a[+k + 1]; }, back: function (a, k) { delete a[k]; }, cut: function (a) { a.length = 2; }, none: function (a) { a.length = 0; },
  freeze: function (a) { Object.freeze(a); }, named: function (a) { a.x = 1; }, splice: function (a) { a.splice(0, 1); }, kind: function (a) { a[0] = 'text'; }, far: function (a) { a[9000] = 1; }, above: function (a, k) { delete a[+k + 1]; Object.prototype[+k + 1] = 'p'; },
  proto: function (a) { Object.setPrototypeOf(a, { 1: 'q', y: 1 }); delete a[1]; }, copy: function (a) { a.length = 1; a.push(7, 8, 9); }
};
for (var ch in changes) print('for-in', ch, [[1, 2, 3, 4], [1.5, 2.5, 3.5, 4.5], ['a', 'b', 'c', 'd'], [1, , 3, 4], []].map(function (a) {
  var r = [];
  for (var n = 0; n < 2; n++) { var b = a.slice(); for (var k in b) { r.push(k); changes[ch](b, k); } r.push('/'); }
  for (var i = 0; i < 9; i++) delete Object.prototype[i];
  return r.join('');
}).join(' '));
// The tag of a chain that comes and goes: each answer is asked for 3 times in turn, more prototypes than places.
var asked = function (o) { return [tag.call(o), tag.call(o), tag.call(o)].map(function (t, i, a) { return i && t === a[0] ? '=' : t.slice(8, -1); }).join(''); }, sym = Symbol.toStringTag;
var top1 = {}, mid = Object.create(top1), low = Object.create(mid), log = [asked(low)];
top1[sym] = 'top'; log.push(asked(low)); mid[sym] = 'mid'; log.push(asked(low)); low[sym] = 'low'; log.push(asked(low));
delete low[sym]; log.push(asked(low)); mid[sym] = 7; log.push(asked(low)); delete mid[sym]; log.push(asked(low)); delete top1[sym]; log.push(asked(low));
Object.defineProperty(top1, sym, { get: function () { return this === low ? 'got' : 'other'; }, configurable: true }); log.push(asked(low), asked(mid)); delete top1[sym]; log.push(asked(low));
Object.setPrototypeOf(top1, { [Symbol.toStringTag]: 'new' }); log.push(asked(low)); Object.setPrototypeOf(top1, null); log.push(asked(low)); Object.setPrototypeOf(low, Map.prototype); log.push(asked(low)); print('tags', log.join());
var ownTag = Object.getOwnPropertyDescriptor(Map.prototype, sym), m = new Map; log = [asked(m)]; delete Map.prototype[sym]; log.push(asked(m), asked(low)); Object.defineProperty(Map.prototype, sym, ownTag); log.push(asked(m), asked(low)); print('tags', log.join());
var some = Array.from({ length: 20 }, function (_, i) { var p = {}; if (i % 3 === 0) p[sym] = 't' + i; return Object.create(p); });
for (var n = 0; n < 3; n++) print('tags', some.map(asked).join()); some.forEach(function (o, i) { var p = Object.getPrototypeOf(o); if (i % 2) p[sym] = 'u' + i; else delete p[sym]; }); for (var n = 0; n < 2; n++) print('tags', some.map(asked).join());
