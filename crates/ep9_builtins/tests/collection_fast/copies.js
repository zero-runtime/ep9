// concat, slice, splice's result and [...x]: each pair of element kinds, holes, integrity levels,
// lengths around the steps of the block copy, and each way out of the copy with no steps.
function show(a, d) {
  if (a === null || typeof a !== 'object') return Object.is(a, -0) ? '-0' : typeof a === 'string' ? '"' + a + '"' : typeof a === 'bigint' ? a + 'n' : String(a);
  if (!Array.isArray(a)) return '{' + Reflect.ownKeys(a).map(function (k) { return String(k) + ':' + show(a[k], 1); }) + '}';
  if (d > 3) return '..';
  var r = '', h = 0;
  for (var i = 0; i < a.length; i++) {
    var t = Object.hasOwn(a, i) ? show(a[i], (d || 0) + 1) : '_';
    if (i < 12) r += (i ? ' ' : '') + t; else for (var j = 0; j < t.length; j++) h = (h * 31 + t.charCodeAt(j)) | 0;
  }
  return '[' + r + (h ? ' ..' + h : '') + ']' + a.length + (Object.isExtensible(a) ? '' : 'X');
}
function fill(n, f) { var a = []; for (var i = 0; i < n; i++) a.push(f(i)); return a; }
function cut(a, i) { delete a[i]; return a; }
var o = { v: 1 };
var kinds = {
  none: function () { return []; }, int: function (n) { return fill(n, function (i) { return i * 3; }); },
  double: function (n) { return fill(n, function (i) { return [i + 0.5, -0, NaN, 1e300][i % 4]; }); },
  any: function (n) { return fill(n, function (i) { return ['s' + i, o, null, undefined, 7n, i, 0.25, true][i % 8]; }); },
  intHoles: function (n) { return cut(fill(n, function (i) { return i; }), n >> 1); },
  doubleHoles: function (n) { return cut(fill(n, function (i) { return i + 0.5; }), 0); },
  anyHoles: function (n) { return cut(fill(n, function (i) { return 'x' + i; }), n - 1); },
  long: function (n) { var a = [1, 2]; a.length = n + 3; return a; }, empty: function (n) { return new Array(n); },
  frozen: function (n) { return Object.freeze(fill(n, function (i) { return i + 'f'; })); }, sealed: function (n) { return Object.seal([1.5, 2]); },
  fixed: function (n) { return Object.preventExtensions([1, 'p', 3]); }, sparse: function () { var a = [1]; a[1200] = 'far'; return a; }
};
for (var p in kinds) for (var n of [1, 3, 4, 5, 9]) {
  var a = kinds[p](n);
  print(p, n, show(a.slice()), show(a.concat()), show([...a]), show(a.slice(1)), show(a.slice(-2)), show(a.slice(1, 3)), show(a.slice(2, 1)), show([].concat(a)));
  for (var q in kinds) if (n === 4) { var b = kinds[q](5); print(p, q, show(a.concat(b)), show(a.concat(b, 1)), show(b.concat(0.5, a, 'z')), show(a.concat(o, b, a))); }
}
// The result is a new plain array: later stores of each kind of value do not reach the source.
for (var p of ['none', 'int', 'double', 'any', 'intHoles', 'doubleHoles', 'empty']) {
  var a = kinds[p](4), line = [p];
  for (var c of [a.slice(), a.concat(), [...a], a.slice(1, 3), a.concat([8]), kinds[p](4).splice(0, 3)]) {
    c.push(1); c.push(0.5); c[0] = 'new'; c[c.length + 1] = o; line.push(show(c), Object.getPrototypeOf(c) === Array.prototype, Object.getOwnPropertyNames(c).length);
  }
  print(line.join(' '), show(a));
}
for (var n of [0, 1, 2, 3, 4, 5, 7, 8, 9, 63, 64, 65, 300]) {
  var a = fill(n, function (i) { return i; }), d = fill(n, function (i) { return i + 0.5; }), s = fill(n, function (i) { return 's' + i; });
  print(n, show(a.concat(s)), show(s.concat(d)), show(d.concat(a)), show(a.slice(1)), show(d.slice(0, -1)), show([...s]), show([...d]), show(a.concat(a, a)));
}
// What concat takes as one element, and what it spreads.
var one = { length: 2, 0: 'a', 1: 'b' }, spread = { length: 3, 0: 'a', 2: 'c', [Symbol.isConcatSpreadable]: true }, not = [1, 2];
not[Symbol.isConcatSpreadable] = false; var und = [1, 2]; und[Symbol.isConcatSpreadable] = undefined;
print(show([0].concat(one, spread, not, und, 'str', 5n, Symbol.iterator.description, null, undefined)), show(not.concat(1)), show([].concat(function () {}.length, new String('ab').length, new Set([1]).size)));
print(show([0].concat(Object.create(null)).length), show([0].concat(Object.create([1, 2])).length), show([0].concat(new Proxy([1, , 3], {}))), show([].concat(new Date(0), /x/).length));
var log = []; var px = new Proxy([1, , 3], { get: function (t, k) { log.push(String(k)); return t[k]; }, has: function (t, k) { log.push('?' + String(k)); return k in t; } });
print(show([0].concat(px)), log.join()); log = []; print(show([].slice.call(px, 1)), log.join()); log = []; print(show([...px]), log.join());
// Species, subclasses, a constructor of its own.
class Sub extends Array {} var sub = Sub.from([1, 2, 3]);
print(sub.slice(1) instanceof Sub, sub.concat([4]) instanceof Sub, sub.concat([4]).length, [...sub] instanceof Sub, [0].concat(sub).length, sub.splice(0, 1) instanceof Sub);
var own = [1, 2]; own.constructor = Sub; print(own.slice() instanceof Sub, own.concat() instanceof Sub); own.constructor = undefined; print(show(own.slice()), own.slice() instanceof Sub);
own.constructor = 5; print(T(function () { return own.slice(); })); own.constructor = { [Symbol.species]: null }; print(show(own.concat(own)));
var species = Object.getOwnPropertyDescriptor(Array, Symbol.species);
Object.defineProperty(Array, Symbol.species, { get: function () { log.push('species'); return Sub; }, configurable: true }); log = [];
print([1, 2].slice(1) instanceof Sub, [1].concat(2) instanceof Sub, [1, 2].splice(0, 1) instanceof Sub, log.join()); Object.defineProperty(Array, Symbol.species, species); print([1].slice() instanceof Sub);
Array.prototype.constructor = Sub; print([1].slice() instanceof Sub, [1].concat() instanceof Sub); Array.prototype.constructor = Array; print([1].slice() instanceof Sub);
// An accessor element, and a change of the source by JS in the arguments.
var acc = [1, 2, 3, 4]; Object.defineProperty(acc, 1, { get: function () { acc.length = 2; return 'got'; }, configurable: true });
print(show(acc.slice()), show(acc.concat([1]))); var src = [1, 2, 3, 4, 5];
print(show(src.slice({ valueOf: function () { src.length = 2; return 1; } })), show(src)); src = [1, 2, 3, 4, 5];
print(show(src.slice(0, { valueOf: function () { src[0] = 'now'; src.push(6); return 4; } }))); src = [1, 2, 3]; print(show(src.splice(0, { valueOf: function () { src.length = 1; return 2; } })), show(src));
// isConcatSpreadable and index keys on the prototypes: the last lines, they stay visible to the paths.
Array.prototype[Symbol.isConcatSpreadable] = false; print(show([1].concat([2]))); delete Array.prototype[Symbol.isConcatSpreadable]; print(show([1].concat([2])));
Object.prototype[Symbol.isConcatSpreadable] = true; print(show([1].concat({ length: 1, 0: 'z' }, [3]))); delete Object.prototype[Symbol.isConcatSpreadable]; print(show([1].concat({ q: 1 }, [3])));
Array.prototype[1] = 'A'; Object.prototype[2] = 'O'; var h = [1, , , 4];
print(show(h.slice()), show(h.concat(h)), show([...h]), show(h.splice(1, 2)), show(h), show(new Array(3).slice()), show([1, 2, 3, 4].slice(1))); delete Array.prototype[1]; delete Object.prototype[2];
h = [1, , , 4]; print(show(h.slice()), show(h.concat(h)), show([...h]), show(new Array(3).concat([1])));
// Arrays of another realm.
var other = createRealm(), oa = other.eval ? other.eval('[1, , 3]') : null;
print(show([0].concat(oa)), show(oa.slice()), Object.getPrototypeOf(oa.slice()) === other.Array.prototype, Object.getPrototypeOf(Array.prototype.slice.call(oa)) === Array.prototype, show([...oa]), Object.getPrototypeOf([...oa]) === Array.prototype);
print(Object.getPrototypeOf(other.Array.prototype.concat.call([1], [2])) === other.Array.prototype, show(oa.concat([1], oa)), Object.getPrototypeOf(other.Array.prototype.slice.call([1, 2])) === other.Array.prototype);
// Very large lengths: a TypeError or RangeError, and no memory for the holes.
var big = []; big.length = 4294967295; print(T(function () { return big.slice(4294967290).length; }), T(function () { return [].concat(new Array(20000)).length; }), T(function () { return new Array(50000000).slice(49999990).length; }), T(function () { return [1].concat(new Array(5000), [2]).indexOf(2); }));
// Items that are objects and no arrays: one element each, if nothing on the way up says something else.
class Item { constructor(v) { this.v = v; } } class More extends Item {} var bare = Object.create(null), log = []; bare.v = 0;
var others = { instance: new Item(1), sub: new More(2), bare: bare, fn: function () {}, arrow: () => 1, cls: More, date: new Date(0), re: /x/, map: new Map([[1, 2]]), typed: new Uint8Array([1, 2]), string: new String('ab'), number: new Number(3), onArray: Object.create([1, 2]), onProxy: Object.create(new Proxy({}, {})), args: (function () { return arguments; })(1, 2), error: new TypeError('e'), proto: Array.prototype, proxy: new Proxy([1, 2], {}), noArray: new Proxy({}, {}) };
function each(what) { var line = what; for (var k in others) { var x = others[k], r = [1, 2].concat(x, [3]); line += ' ' + k + r.length + (r[2] === x) + [0.5].concat(x, x).lastIndexOf(x); } print(line); }
each('plain'); others.sub.length = 1; others.sub[0] = 'in';
for (var [name, p] of Object.entries({ own: others.sub, more: More.prototype, item: Item.prototype, fn: Function.prototype, object: Object.prototype, array: Array.prototype })) {
  for (var v of [true, false, undefined, 0]) { Object.defineProperty(p, Symbol.isConcatSpreadable, { value: v, configurable: true }); each(name + v); }
  Object.defineProperty(p, Symbol.isConcatSpreadable, { get: function () { log.push(typeof this); return true; }, configurable: true }); each(name + ' getter'); print(log.join()); log = [];
  delete p[Symbol.isConcatSpreadable]; each(name + ' back');
}
var trapped = Object.create(new Proxy({}, { get: function (t, k) { log.push(String(k)); return k === 'length' ? 2 : k === Symbol.isConcatSpreadable; }, has: function (t, k) { log.push('?' + k); return k === '1'; } })); print(show([1].concat(trapped)), log.join());
Object.setPrototypeOf(More.prototype, { [Symbol.isConcatSpreadable]: true }); print(show([1].concat(others.sub))); Object.setPrototypeOf(More.prototype, null); print([1].concat(others.sub).length); Object.setPrototypeOf(More.prototype, Item.prototype); each('end');
var keep = []; for (var i = 0; i < N * 20; i++) { keep = keep.concat([{ i: i }], [i + 0.5]).slice(-9); if (keep[keep.length - 2].i !== i) print('lost', i); } print('done');
