// Arrays made from a Map, a Set and their iterators at once, whole copies of them, and splice with as many
// elements in as out: each kind of key and value, entries that are deleted, added and moved to a new table under an
// iterator, and each property that the program can change before.
function put() {
  var s = Array.prototype.join.call(arguments, ' '), h = 0;
  for (var i = 160; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(s.length > 180 ? s.slice(0, 160) + ' ..' + s.length + ':' + h : s);
}
function show(a) {
  if (Array.isArray(a)) { var r = []; for (var i = 0; i < a.length; i++) r.push(i in a ? show(a[i]) : '~'); return '[' + r + ']'; }
  if (a instanceof Map) return 'M' + show(Array.from(a)); if (a instanceof Set) return 'S' + show(Array.from(a));
  return typeof a === 'string' ? '"' + a + '"' : Object.is(a, -0) ? '-0' : typeof a === 'object' && a ? 'O' + Object.keys(a) : String(a);
}
var o = { k: 1 }, fill = {
  none: function () { return []; }, one: function () { return [[1, 2]]; }, ints: function (n) { return each(n, function (i) { return [i * 3, i]; }); }, doubles: function (n) { return each(n, function (i) { return [i + .5, i / 4]; }); },
  mixed: function (n) { return each(n, function (i) { return [i, i + .5]; }); }, texts: function (n) { return each(n, function (i) { return ['k' + i, 'v' + i]; }); }, late: function (n) { return each(n, function (i) { return [i < n - 1 ? i : 'end', i < n - 2 ? .5 : o]; }); },
  odd: function () { return [[-0, -0], [NaN, NaN], [undefined, undefined], [null, null], [true, 1n], [2 ** 31, 2 ** 31], [o, o], ['', ''], [Symbol.iterator, 's']].concat([[1, 1]]); }
};
function each(n, f) { var r = []; for (var i = 0; i < n; i++) r.push(f(i)); return r; }
var ways = {
  spread: function (m) { return [...m]; }, entries: function (m) { return [...m.entries()]; }, keys: function (m) { return [...m.keys()]; }, values: function (m) { return [...m.values()]; }, from: function (m) { return Array.from(m); }, fromEntries: function (m) { return Array.from(m.entries()); }, fromKeys: function (m) { return Array.from(m.keys()); }, mapped: function (m) { return Array.from(m, function (x, i) { return [i, x]; }); },
  two: function (m) { return [0, ...m, ...m.keys(), 9]; }, call: function (m) { return (function () { return [].slice.call(arguments); })(...m); }, copy: function (m) { return new m.constructor(m); }, copyAdd: function (m) { var c = new m.constructor(m); if (c.add) { c.add('new'); c.delete(3); } else { c.set('new', 1); c.set(3, 'three'); } return [c, m]; },
  toArray: function (m) { return m.values().toArray(); }, step1: function (m) { var it = m.entries(); it.next(); return [[...it], [...it], it.next().done]; }, step2: function (m) { var it = m.keys(); it.next(); it.next(); return [Array.from(it), it.next().done]; }
};
var changes = {
  no: function () { }, deleted: function (m) { var i = 0; for (var k of [...m.keys()]) if (i++ % 3 === 1) m.delete(k); }, first: function (m) { for (var k of m.keys()) { m.delete(k); break; } }, last: function (m) { var l = [...m.keys()].pop(); m.delete(l); }, all: function (m) { for (var k of [...m.keys()]) m.delete(k); }, cleared: function (m) { m.clear(); }, again: function (m) { m.clear(); m.set ? m.set('x', 1.5) : m.add('x'); }, moved: function (m) { for (var k of [...m.keys()]) { m.delete(k); m.set ? m.set(k, k) : m.add(k); break; } }
};
for (var size of [3, 5, 40]) for (var f in fill) {
  if (size !== 40 && /none|one|odd/.test(f)) continue; var line = [];
  for (var c in changes) for (var w in ways) for (var C of [Map, Set]) line.push(T(function () { var l = fill[f](size), m = new C(C === Map ? l : l.map(function (x) { return x[0]; })); changes[c](m); return show(ways[w](m)); }));
  put(size, f, line.join('|'));
}
// The iterator stands in a table that changes, and [...it] goes on from there.
for (C of [Map, Set]) for (c in changes) { line = []; for (n of [1, 2, 7, 11]) for (kind of ['entries', 'keys', 'values']) for (more of [0, 1, 50]) line.push(T(function () { var l = fill.ints(12), m = new C(C === Map ? l : l.map(function (x) { return x[0]; })), it = m[kind](); for (var i = 0; i < n; i++) it.next(); changes[c](m); for (i = 0; i < more; i++) m.set ? m.set('m' + i, i) : m.add('m' + i); var r = show([...it]); m.set ? m.set('z', 1) : m.add('z'); return r + it.next().done; })); put(C.name, c, line.join('|')); }
var n, kind, more;
// The pairs are Arrays of their own.
var m1 = new Map([[1, 2], [3, 4]]), p1 = [...m1], p2 = [...m1]; p1[0][0] = 'x'; p1[1].push(5); p1[0].length = 1; print(show(p1), show(p2), show(m1), p2[0] !== p2[1], p1[0] !== p2[0], Object.getPrototypeOf(p2[0]) === Array.prototype, JSON.stringify(Object.getOwnPropertyDescriptor(p2[0], 1)), Object.isExtensible(p2[1])); p2[0][5] = 'far'; p2[0][1] = 2.5; p2.push('t'); print(show(p2), p2.length, p2[0].length);
// What a program can change: each way leaves the direct copy.
function around(what, change, back) { var m = new Map([[1, 'a'], [2, 'b'], [3, 'c']]), s = new Set([4, 5, 6]), line = []; for (var u of [change, back]) { u(m, s); for (var g of [function () { return m; }, function () { return s; }, function () { return m.entries(); }, function () { return s.entries(); }, function () { return s.values(); }, function () { return m.keys(); }]) for (var f of [function (x) { return [...x]; }, function (x) { return Array.from(x); }, function (x) { return new Set(x); }, function (x) { return new Map(x); }]) line.push(T(function () { return show(f(g())); })); } put(what, line.join('|')); }
var MI = Object.getPrototypeOf(new Map().entries()), SI = Object.getPrototypeOf(new Set().values()), It = Object.getPrototypeOf(MI), mn = MI.next, sn = SI.next, mi = Map.prototype[Symbol.iterator], si = Set.prototype[Symbol.iterator], ii = It[Symbol.iterator], add = Set.prototype.add, set = Map.prototype.set;
around('next', function () { MI.next = function () { var r = mn.call(this); if (!r.done && Array.isArray(r.value)) r.value.push('n'); return r; }; SI.next = function () { var r = sn.call(this); if (!r.done) r.value = [r.value, 'n']; return r; }; }, function () { MI.next = mn; SI.next = sn; });
around('iterator', function () { Map.prototype[Symbol.iterator] = Map.prototype.keys; Set.prototype[Symbol.iterator] = function* () { yield [1, 2]; }; }, function () { Map.prototype[Symbol.iterator] = mi; Set.prototype[Symbol.iterator] = si; });
around('above', function () { It[Symbol.iterator] = function () { return [[7, 8]].values(); }; }, function () { It[Symbol.iterator] = ii; });
around('own', function (m, s) { m[Symbol.iterator] = function () { return [['own', 1]].values(); }; s[Symbol.iterator] = 5; }, function (m, s) { delete m[Symbol.iterator]; delete s[Symbol.iterator]; });
around('adders', function () { Set.prototype.add = function (x) { return add.call(this, String(x)); }; Map.prototype.set = function (k, v) { return set.call(this, k, 'set' + v); }; }, function () { Set.prototype.add = add; Map.prototype.set = set; });
around('shape', function (m, s) { m.x = 1; s.y = 2; Object.freeze(m); Object.setPrototypeOf(s, Map.prototype); }, function (m, s) { Object.setPrototypeOf(s, Set.prototype); });
around('sub', function (m, s) { Object.setPrototypeOf(m, class M extends Map { }.prototype); Object.setPrototypeOf(s, class S extends Set { *[Symbol.iterator]() { yield* super.values(); yield ['sub', 0]; } }.prototype); }, function () { });
around('return', function () { MI.return = SI.return = function () { print('closed'); return {}; }; }, function () { delete MI.return; delete SI.return; });
print(T(function () { var it = new Map([[1, 2]]).entries(); it.next = null; return show([...it]); }), T(function () { var it = new Map([[1, 2]]).entries(); return show([...it, ...it]); }), T(function () { return show([...mi.call(new Set([1]))]); }));
// splice with as many elements in as out.
var makes = { ints: function () { return [1, 2, 3, 4, 5, 6]; }, doubles: function () { return [.5, 1.5, 2.5, 3.5, 4.5, 5.5]; }, texts: function () { return ['a', 'b', 'c', 'd', 'e', 'f']; }, holes: function () { return [1, , 3, 4, , 6]; }, far: function () { var a = [1, 2, 3]; a[5000] = 4; return a; }, frozen: function () { return Object.freeze([1, 2, 3]); }, sealed: function () { return Object.seal([1, 2, 3, 4]); }, closed: function () { return Object.preventExtensions([1, 2, 3, , 5]); }, fixed: function () { return Object.defineProperty([1, 2, 3, 4], 'length', { writable: false }); }, getter: function () { return Object.defineProperty([1, 2, 3, 4], 1, { get: function () { return 'get'; }, configurable: true, enumerable: true }); }, readonly: function () { return Object.defineProperty([1, 2, 3, 4], 2, { value: 'ro', writable: false }); }, sub: function () { return (class A extends Array { }).of(1, 2, 3, 4); }, like: function () { return { __proto__: Array.prototype, length: 4, 0: 'a', 1: 'b', 3: 'd' }; }, args: function () { return (function () { return Object.setPrototypeOf(arguments, Array.prototype); })(1, 2, 3, 4); }, species: function () { var a = [1, 2, 3, 4]; a.constructor = { [Symbol.species]: function (n) { a[1] = 'sp'; this.n = n; } }; return a; }, proxy: function () { return new Proxy([1, 2, 3, 4], {}); }, shared: function () { var a = [1, 2, 3, 4]; a.push(5); return a; } };
function text(a) { return show(Array.from(a)) + (Array.isArray(a) ? '' : Object.keys(a)) + a.length + Object.keys(a); }
for (var name in makes) { line = []; for (var turn = 0; turn < 3; turn++) for (var args of [[0, 1, 9], [1, 1, 'x'], [1, 2, .5, 1.5], [2, 2, 7, 8], [-1, 1, 'l'], [-2, 9, 1, 2], [0, 0], [1, 0], [0, 4, o, null, undefined, -0], [1, 1, undefined], [3, 1, 2 ** 31], [9, 0], [0, 1, NaN]]) { var a = makes[name](), r = T(function () { var r = args.length === 2 ? a.splice(args[0], args[1]) : args.length === 3 ? a.splice(args[0], args[1], args[2]) : a.splice.apply(a, args); return (r === a) + text(r); }); line.push(r + '>' + text(a)); } put(name, line.join('|')); }
a = [1, 2, 3]; r = a.splice({ valueOf: function () { a.length = 1; return 1; } }, 1, 'v'); print(text(r), text(a)); a = [1, 2, 3]; r = a.splice(0, { valueOf: function () { a.push(4); return 1; } }, 'w'); print(text(r), text(a));
// Many copies of a table with deleted entries, and their order.
line = []; for (n = 0; n < N; n++) { var s = new Set(); for (var i = 0; i < n; i++) s.add(i * 7 % 31); if (n & 1) s.delete(7); if (n % 5 === 0) s.add('t' + n); var c1 = new Set(s), c2 = new Set(c1); c1.add('c'); c2.delete(14); line.push(c1.size, c2.size, [...c1].length === c1.size, [...c2].every(function (x) { return c2.has(x) && s.has(x); }), s.has('c')); if (n === 7) var keep = line.join() + show(c1) + show(c2); } print(keep);
// Last: an index key on a prototype turns off, for the rest of the program, the short ways that rely on having none.
Array.prototype[1] = 'proto'; print(show([...new Map([[1, 2], [3, 4]])]), show([...new Set([1, 2, 3])])); delete Array.prototype[1];
Array.prototype[2] = 'P'; line = []; for (args of [[1, 1, 'x'], [1, 2, 'x', 'y'], [2, 1, 'z']]) { a = [1, 2, , 4]; r = a.splice.apply(a, args); line.push(text(r) + text(a)); } delete Array.prototype[2]; print(line.join('|'));
