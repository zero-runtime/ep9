// Array.from, new Set and new Map over each iterable, before and after each property that the
// walk reads is changed; the closing of the iterator; the order of the steps.
var log = [];
function show(x) { if (x instanceof Map) return 'Map{' + [...x].map(function (e) { return e.map(show).join('=>'); }).join() + '}'; if (x instanceof Set) return 'Set{' + [...x].map(show).join() + '}'; if (Array.isArray(x)) { var r = []; for (var i = 0; i < x.length; i++) r.push(i in x ? show(x[i]) : '_'); return '[' + r.join() + ']'; } return Object.is(x, -0) ? '-0' : typeof x === 'object' && x ? '{}' : String(x); }
function sources() {
  var weird = new Set([1, 2]); weird.extra = 1; var arr = [1, 2]; arr.extra = 1;
  return {
    empty: [], ints: [3, 1, 3, 2], doubles: [0.5, 1, NaN, NaN, -0, 0], holes: [1, , 3], pairs: [[1, 'a'], ['k', 0.5], [1, 'b']], strs: ['b', 'a', 'b'], set: new Set([1, 'x', -0, NaN]), map: new Map([[1, 'one'], ['two', 2]]),
    setpairs: new Set([[1, 2], [3, 4]]), emptyset: new Set(), emptymap: new Map(), values: new Map([[1, 'one'], [2, 'two']]).values(), keys: new Map([[1, 'one'], [2, 'two']]).keys(), entries: new Map([[1, 'one'], [2, 'two']]).entries(),
    sv: new Set([5, 6]).values(), se: new Set([5, 6]).entries(), used: (function () { var i = new Set([5, 6, 7]).values(); i.next(); return i; })(), done: (function () { var i = new Set([5]).values(); i.next(); i.next(); return i; })(),
    ai: [7, 8].values(), ae: ['p', 'q'].entries(), str: 'aé\u{1F600}', gen: (function* () { yield [1, 2]; yield [3, 4]; })(), args: (function () { return arguments; })(1, 2), ta: new Uint8Array([1, 2]), like: { length: 2, 0: 'x', 1: 'y' }, weird: weird, arr: arr,
    num: 5, nul: null, und: undefined, obj: {}, prox: new Proxy([1, 2], {}), frozen: Object.freeze([1, 2])
  };
}
function all(tag) {
  for (var k in sources()) print(tag, k, T(function () { return show(Array.from(sources()[k])); }), T(function () { return show(new Set(sources()[k])); }), T(function () { return show(new Map(sources()[k])); }), T(function () { return show(Array.from(sources()[k], function (x, i) { return show(x) + i + (this === undefined ? 'u' : typeof this); }, 's')); }));
}
all('plain');
// the caller's `this`
function C(n) { log.push('C ' + arguments.length); this.n = n; } class A2 extends Array {} var from = Array.from;
for (var c of [Array, undefined, null, 1, Object, C, A2, Array.from]) print(T(function () { var r = from.call(c, [1, 2]); return r.constructor.name + r.length + Object.keys(r).join(); }), T(function () { var r = from.call(c, new Set([1])); return r.constructor.name + r.length; }));
print(T(() => Array.from([1], 5)), T(() => Array.from([1], null)), Array.from([1], undefined).length, T(() => Array.from()));
// each property of the walk, changed and put back
function patch(o, k, v, tag) { var d = Object.getOwnPropertyDescriptor(o, k); Object.defineProperty(o, k, { value: v, configurable: true, writable: true }); try { all(tag); } finally { if (d) Object.defineProperty(o, k, d); else delete o[k]; } }
var AI = Object.getPrototypeOf([][Symbol.iterator]()), SI = Object.getPrototypeOf(new Set().values()), MI = Object.getPrototypeOf(new Map().values()), I = Object.getPrototypeOf(AI);
function wrapNext(p) { var n = p.next; return function () { var r = n.call(this); return r.done ? r : { value: r.value, done: false, x: log.push('n') }; }; }
patch(AI, 'next', wrapNext(AI), 'AI.next'); patch(SI, 'next', wrapNext(SI), 'SI.next'); patch(MI, 'next', wrapNext(MI), 'MI.next');
patch(Array.prototype, Symbol.iterator, function () { return [['own', 1]][Symbol.iterator === 0 ? 0 : 'values'](); }, 'A.it'); patch(Set.prototype, Symbol.iterator, function () { return [['own', 2]].values(); }, 'S.it');
patch(Map.prototype, Symbol.iterator, Map.prototype.keys, 'M.it'); patch(I, Symbol.iterator, function () { return [['I', 3]].values(); }, 'I.it'); patch(SI, Symbol.iterator, function () { return [['SI', 3]].values(); }, 'SI.it');
patch(Set.prototype, 'add', function (v) { log.push('add'); return this; }, 'S.add'); patch(Map.prototype, 'set', function (k, v) { log.push('set'); return this; }, 'M.set');
var add = Set.prototype.add; Set.prototype.add = 5; print(T(() => new Set([1])), T(() => new Set().size), T(() => new Set(null).size)); Set.prototype.add = add;
print(log.length); all('again');
var own = [1, 2]; own[Symbol.iterator] = function* () { yield ['o', 1]; }; print(show(Array.from(own)), show(new Set(own)), show(new Map(own)));
var os = new Set([1]); os[Symbol.iterator] = function* () { yield ['s', 1]; }; print(show(Array.from(os)), show(new Map(os))); os = new Set([1]); os.next = 1; new WeakMap().set(os, 1); print(show(Array.from(os)));
var it = new Set([1, 2]).values(); it.next = function () { return { done: true }; }; print(show(Array.from(it))); it = new Set([1, 2]).values(); it.extra = 1; print(show(Array.from(it)));
var np = new Set([1]); Object.setPrototypeOf(np, null); print(T(() => show(Array.from(np)))); np = [1, 2]; Object.setPrototypeOf(np, { __proto__: Array.prototype }); print(show(Array.from(np)), show(new Set(np)));
class S2 extends Set { add(v) { log.push('S2 ' + v); return super.add(v); } } class M2 extends Map {} log = []; print(show(new S2([1, 2])), show(new M2([[1, 2]])), new M2() instanceof M2, log.join());
print(T(() => Set([1])), T(() => Map()), T(() => Reflect.construct(Set, [[1]], Object)), Object.getPrototypeOf(Reflect.construct(Set, [], Object)) === Object.prototype, Object.getPrototypeOf(new Set()) === Set.prototype);
// the source changes in the mapper or in a getter
var s = new Set([1, 2, 3]); print(show(Array.from(s, function (x) { if (x < 5) s.add(x + 10); s.delete(2); return x; }))); var a = [1, 2, 3]; print(show(Array.from(a, function (x) { if (a.length < 6) a.push(x * 2); return x; }))); a = [1, 2, 3]; print(show(Array.from(a, function (x) { a.length = 1; return x; })));
var m = new Map([[1, 2], [3, 4]]); var left = 4; print(show(Array.from(m, function (e) { if (left-- > 0) { m.clear(); m.set('z' + left, e[0]); } return e.join('/') + m.size; }))); it = new Set([1, 2, 3, 4]).values(); print(show(Array.from(it, function (x) { it.next(); return x; })));
var h = [1, , 3]; Object.defineProperty(Array.prototype, 1, { get: function () { h.push('g'); return 'hole'; }, configurable: true }); var r1 = Array.from(h); h = [1, , 3]; var r2 = new Set(h); delete Array.prototype[1]; print(show(r1), show(r2));
var e = [1, 2]; Object.defineProperty(e, 1, { get: function () { throw new RangeError('get'); } }); print(T(() => Array.from(e)), T(() => new Set(e)));
// IteratorClose: `return` on the prototypes, for an entry that is no object, a getter that throws, a mapper that throws
for (var P of [AI, SI, MI, I]) P.return = function () { log.push('return ' + Object.prototype.toString.call(this)); return {}; };
log = []; for (var bad of [[1], new Set([1]), new Map([[1, 2]]).keys(), new Set([1]).values(), [[1, 2], 5], ['ab']]) { print(T(() => new Map(bad))); }
var thrower = [[1, 2]]; Object.defineProperty(thrower[0], 0, { get: function () { throw new RangeError('zero'); } }); print(T(() => new Map(thrower)), T(() => new Map(new Set(thrower))));
for (var src of [[1], new Set([1]), new Map([[1, 2]]), new Set([1]).values(), new Map([[1, 2]]).entries(), 'q']) print(T(() => Array.from(src, function () { throw new RangeError('mapper'); })));
print(log.join('|')); AI.return = function () { throw new Error('close'); }; print(T(() => new Map([1])), T(() => Array.from([1], function () { throw new RangeError('first'); })));
// the iterator that `return` gets stands behind the values that the walk gave
log = []; for (var P of [AI, SI, MI]) P.return = function () { var r = [], x; while (!(x = this.next()).done) r.push(show(x.value)); log.push(Object.prototype.toString.call(this) + r.join('+')); return 5; };
function third(x, i) { if (i === 2) throw new RangeError('mapper'); return x; }
for (var src of [[1, 2, 3, 4, 5], new Set([1, 2, 3, 4, 5]), new Map([[1, 'a'], [2, 'b'], [3, 'c'], [4, 'd']]), new Set([1, 2, 3, 4]).values(), new Map([[1, 'a'], [2, 'b'], [3, 'c'], [4, 'd']]).keys(), new Set([1, 2, 3, 4]).entries()]) print(T(() => Array.from(src, third)));
var gs = new Set([1, 2, 3, 4]); print(T(() => Array.from(gs, function (x, i) { if (i === 1) { gs.delete(1); gs.delete(3); gs.add(9); } return third(x, i); }))); gs = new Set([1, 2, 3, 4]); print(T(() => Array.from(gs, function (x, i) { if (i === 1) { gs.clear(); gs.add('n').add('m').add('o'); } return third(x, i); })));
var ga = [1, 2, 3, 4]; print(T(() => Array.from(ga, function (x, i) { ga.unshift(i); return third(x, i); })), T(() => new Map([[1, 2], 7, [3, 4]])), T(() => new Map(new Set([[1, 2], 7, [3, 4]])))); print(log.join('|'));
for (var P of [AI, SI, MI, I]) delete P.return;
var big = []; for (var i = 0; i < 5000; i++) big.push(i % 3000); print(new Set(big).size, Array.from(new Set(big)).length, new Map(new Set(big.map(x => [x, x]))).size, Array.from(big, x => x + 0.5)[4999]);
var pairs = new Map(); for (var i = 0; i < 100; i++) pairs.set('k' + i, i); var copy = new Map(pairs); copy.set('k0', 'c'); print(copy.size, pairs.get('k0'), copy.get('k0'), copy.get('k99'), [...copy.keys()].join() === [...pairs.keys()].join());
// the copy of a whole table: each kind of value, deleted entries, a table that grew or was cleared, an iterator that is on its way
function some(n, f) { var m = new Map(); for (var i = 0; i < n; i++) m.set(f(i), f(n - i)); return m; } var makers = { ints: function (i) { return i; }, halves: function (i) { return i / 2; }, texts: function (i) { return 't' + i; }, mixed: function (i) { return i % 3 ? i : { i: i }; } };
for (var k in makers) for (var n of [0, 1, 2, 7, 40]) { var m = some(n, makers[k]), s = new Set(m.keys()), ln = [k + n]; for (var round = 0; round < 3; round++) { ln.push(show(Array.from(s).slice(-3)), Array.from(s).length, show(Array.from(m.values()).slice(-3)), Array.from(m.keys()).length, show(Array.from(m).slice(-1)), Array.from(m.entries()).length); s.delete(makers[k](round)); m.delete(makers[k](2)); if (round === 1) { s.add('new'); m.set('new', 'v'); } } print(ln.join(' ')); }
var g = new Set([1, 2, 3, 4]), gi = g.values(); gi.next(); g.delete(2); for (var i = 0; i < 50; i++) g.add('g' + i); print(Array.from(gi).length, gi.next().done, Array.from(gi).length); gi = g.values(); gi.next(); gi.next(); g.clear(); g.add('after'); print(show(Array.from(gi)), Array.from(gi).length, gi.next().done);
g.add('more'); print(gi.next().done, Array.from(g).join()); var arr0 = Array.from(new Set([1, 2])); arr0.push('s'); arr0[5] = 0.5; print(show(arr0), show(Array.from(new Set()).concat([1])), show(Array.from(new Set([1, 'a'])).map(function (x) { return x; })));
// Arrays with few and with many distinct values: the collection stays usable, in order, with a live iterator
for (var n of [3, 9, 200, 257, 3000]) for (var d of [1, 2, 9, 200, 256, 3000]) {
  var list = []; for (var i = 0; i < n; i++) list.push(i * 7 % d); var s = new Set(list), m = new Map(list.map(function (x, i) { return [x, i]; })), si = s.values(), m2 = new Map(new Set([[1, 'a'], [2, 'b'], [1, 'c']]));
  si.next(); s.delete(list[0]); for (var i = 0; i < 40; i++) { s.add('n' + i); m.set(-1 - i, i); }
  print(n, d, s.size, m.size, m.get(list[n - 1]), m.get(-40), Array.from(si).slice(0, 3).join(), Array.from(si).length, Array.from(s).slice(-2).join(), Array.from(m.keys()).slice(0, 3).join(), m2.size + m2.get(1), new Set(m).size, new Set(s).size, new Map(m).size);
}
