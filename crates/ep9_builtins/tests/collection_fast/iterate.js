// for-of, destructuring and [...x] over arrays, maps, sets, their iterators, generators and own
// iterables: each way in which the iteration can be another one than the realm's.
function list(x) { var r = []; for (var v of x) r.push(v === null || typeof v !== 'object' ? String(v) : '(' + v + ')'); return r.join(); }
function both(x) { return list(x()) + ' | ' + [...x()].map(function (v) { return v === null || typeof v !== 'object' ? String(v) : '(' + v + ')'; }).join() + ' | ' + (function () { var [a, , b = 'none', ...c] = x(); return [a, b, c.length].join(); })(); }
var m = new Map([['k', 1], [2, 'v'], [NaN, null], [0, 4]]), s = new Set(['a', 2, 2.5, 'a', undefined]);
function* gen(n) { for (var i = 0; i < n; i++) yield i; return 'end'; }
class Own { constructor(n) { this.n = n; } *[Symbol.iterator]() { for (var i = 0; i < this.n; i++) yield 'o' + i; } }
class Deep extends Own {} class Self { constructor() { this.i = 0; } [Symbol.iterator]() { return this; } next() { return { done: ++this.i > 3, value: this.i }; } }
var sources = {
  ints: function () { return [1, 2, 3]; }, doubles: function () { return [0.5, NaN]; }, mixed: function () { return ['a', null, 1, undefined, { }]; }, holes: function () { return [1, , 3, , 5]; }, none: function () { return []; },
  frozen: function () { return Object.freeze([1, 'f']); }, keys: function () { return ['x', 'y'].keys(); }, entries: function () { return ['x', 1.5, , 7].entries(); }, values: function () { return [4, 5, 6].values(); },
  map: function () { return m; }, set: function () { return s; }, mapKeys: function () { return m.keys(); }, mapValues: function () { return m.values(); }, mapEntries: function () { return m.entries(); }, setValues: function () { return s.values(); }, setEntries: function () { return s.entries(); },
  empties: function () { return new Map(); }, emptySet: function () { return new Set(); }, gen: function () { return gen(4); }, own: function () { return new Own(3); }, deep: function () { return new Deep(4); }, self: function () { return new Self(); },
  string: function () { return 'h\u{1F600}i'; }, wrapped: function () { return new String('ab'); }, typed: function () { return new Uint8Array([1, 2, 300]); }, args: function () { return (function () { return arguments; })(1, 'b'); },
  half: function () { var it = s.values(); it.next(); return it; }, halfMap: function () { var it = m.entries(); it.next(); return it; }, halfArray: function () { var it = [1, 2, 3].values(); it.next(); return it; }, done: function () { var it = s.values(); while (!it.next().done); return it; },
  proto: function () { return Object.create([7, 8]); }, bare: function () { var a = [1, 2]; Object.setPrototypeOf(a, { __proto__: null, [Symbol.iterator]: Array.prototype.values }); return a; }
};
function all(what) { for (var k in sources) print(what, k, T(function () { return both(sources[k]); })); }
all('plain'); all('again');
print(T(function () { for (var x of {}); }), T(function () { for (var x of 5); }), T(function () { [...undefined]; }), T(function () { for (var x of { [Symbol.iterator]: 1 }); }), T(function () { for (var x of { [Symbol.iterator]: function () { return 1; } }); }));
// The iterator object itself: the same state from outside, a second step after the end.
var arr = [1, 2], it = arr[Symbol.iterator](); print(JSON.stringify(it.next()), arr.push(3), JSON.stringify([it.next(), it.next(), it.next()]), arr.push(4), JSON.stringify(it.next()), it[Symbol.iterator]() === it);
var r1 = [5].values(), n1 = r1.next(), n2 = r1.next(); n1.value = 6; n1.extra = 1; print(JSON.stringify([n1, n2]), Object.keys([1].values().next()).join(), Object.getPrototypeOf(n1) === Object.prototype);
// Changes under the loop.
var a = [1, 2, 3, 4]; var seen = []; for (var x of a) { seen.push(x); if (x === 2) a.length = 3; if (x === 3 && a.length < 6) { a.push('p'); a[4] = 0.5; } } print(seen.join());
seen = []; a = [1, , 3]; for (var x of a) { seen.push(String(x)); a[1] = 'filled'; } print(seen.join()); s = new Set([1, 2, 3]); seen = []; for (var x of s) { seen.push(x); if (x < 3) s.add(x + 10); s.delete(2); } print(seen.join());
var getters = [1, 2, 3]; Object.defineProperty(getters, 1, { get: function () { return 'g' + this.length; } }); print(list(getters), [...getters].join());
seen = []; a = [1, 2, 3]; var AI = Object.getPrototypeOf([].values()), next = AI.next; for (var x of a) { seen.push(x); AI.next = function () { seen.push('late'); return next.call(this); }; } AI.next = next; print(seen.join());
print(T(function () { return AI.next.call({}); }), T(function () { return AI.next.call(new Set().values()); }), T(function () { var it = [1].values(); return AI.next.call(Object.create(it)); }));
// Each property that a step reads, changed and put back: for the array, the set, the map, a generator.
function changed(what, o, k, v) { var d = Object.getOwnPropertyDescriptor(o, k); Object.defineProperty(o, k, typeof v === 'function' && v.get ? { get: v.get, configurable: true } : { value: v, writable: true, enumerable: false, configurable: true }); all(what); if (d) Object.defineProperty(o, k, d); else delete o[k]; }
var SI = Object.getPrototypeOf(new Set().values()), MI = Object.getPrototypeOf(new Map().values()), I = Object.getPrototypeOf(AI), once = function () { return { __proto__: I, i: 0, next: function () { return { done: this.i++ > 1, value: 'n' + this.i }; } }; };
changed('array iterator', Array.prototype, Symbol.iterator, once); changed('array next', AI, 'next', function () { this.q = (this.q || 0) + 1; return { done: this.q > 2, value: 'a' + this.q }; });
changed('set iterator', Set.prototype, Symbol.iterator, once); changed('set next', SI, 'next', function () { return { done: true }; }); changed('map iterator', Map.prototype, Symbol.iterator, Map.prototype.keys); changed('map next', MI, 'next', function () { return { done: true }; });
changed('iterator iterator', I, Symbol.iterator, function () { return [9, 8][Symbol.iterator](); }); changed('own iterator', Own.prototype, Symbol.iterator, function () { return 'xy'[Symbol.iterator](); }); changed('nearer', Deep.prototype, Symbol.iterator, once);
var getter = function () {}; getter.get = function () { return once; }; changed('a getter', Array.prototype, Symbol.iterator, getter); all('back');
var od = new Deep(2); print(list(od)); od[Symbol.iterator] = function () { return [1][Symbol.iterator](); }; print(list(od)); Object.setPrototypeOf(Deep.prototype, { [Symbol.iterator]: once }); print(list(new Deep(2))); Array.prototype[1] = 'P'; print(both(sources.holes)); delete Array.prototype[1]; print(both(sources.holes));
var other = createRealm(); print(list(other.eval('[1, , 3]')), list(other.eval('new Set([1, 2])')), [...other.eval('new Map([[1, 2]])')].join(), [...other.eval('[4, 5].entries()')].join('/'), [...other.eval('(function* () { yield 1; yield 2; })()')].join());
// Spreads in a second realm, in turn with the first one, with its methods changed and put back.
var inner = createRealm(); inner.eval('function copy(a) { return [...a]; } function most(a) { return Math.max(...a); } var AP = Array.prototype, NP = Object.getPrototypeOf([][Symbol.iterator]()), values = AP[Symbol.iterator], next = NP.next, two = [1, 2, 3];');
function turns(what) { for (var i = 0; i < 3; i++) print(what, T(function () { return inner.copy(inner.two).join() + ' ' + inner.most(inner.two); }), inner.copy([4, 5]).join(), inner.most([4, 5]), T(function () { return [...inner.two].join() + ' ' + Math.max(...inner.two); }), Math.max(...[6, 7])); }
turns('plain'); var step = 0; inner.NP.next = function () { return step++ % 3 < 2 ? { value: step, done: false } : { value: 0, done: true }; }; turns('its next'); inner.NP.next = AI.next; turns('the next of the first realm'); inner.NP.next = 1; turns('no next'); inner.NP.next = inner.next; turns('back');
inner.AP[Symbol.iterator] = Array.prototype[Symbol.iterator]; turns('the values of the first realm'); inner.AP[Symbol.iterator] = inner.AP.keys; turns('keys'); inner.AP[Symbol.iterator] = inner.values; turns('back again');
var values = Array.prototype[Symbol.iterator]; Array.prototype[Symbol.iterator] = inner.values; turns('the first with the values of the second'); Array.prototype[Symbol.iterator] = values; turns('end');
var keep = 0; for (var i = 0; i < N * 10; i++) { for (var x of [{ i: i }, { i: 1 }]) keep += x.i; for (var [k, v] of new Map([['a', { i: i }]])) keep += v.i; keep += [...new Set([{ i: i }])][0].i; for (var e of [i, 'x'].entries()) keep += e.length; } print(keep === N * 10 * (N * 10 - 1) / 2 * 3 + N * 10 * 5);
