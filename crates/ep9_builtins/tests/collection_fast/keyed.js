// Map, Set, WeakMap and WeakSet: the keys of each kind, the receivers that are none, and the
// identity hash of an object whose shape changes after it was a key.
var big = 12345678901234567890n, sym = Symbol('s'), reg = Symbol.for('r'), fn = function () {};
var keys = [0, -0, 1, -1, 4095, 4096, 5000, 2147483647, 2147483648, 0.5, NaN, Infinity, '', 'a', 'ab' + 'c', 'x'.repeat(50), '5', true, false, null, undefined, 5n, big, sym, reg, {}, [], fn, new Proxy({}, {}), new Proxy(fn, {}), new Set(), Object.freeze({ f: 1 }), Object.create(null)];
var m = new Map(), s = new Set(), w = new WeakMap(), ws = new WeakSet();
for (var round = 0; round < 3; round++) {
  var line = [];
  for (var i = 0; i < keys.length; i++) {
    var k = keys[i];
    line.push(m.has(k), m.get(k), s.has(k), w.has(k), w.get(k), ws.has(k)); m.set(k, i + round); s.add(k); line.push(m.get(k), s.has(k), m.size, s.size);
    line.push(T(function () { w.set(k, i); return w.get(k); }), T(function () { ws.add(k); return ws.has(k); }));
  }
  print(line.join());
}
print(m.get('abc'), m.get('a' + 'bc'), m.get(12345678901234567889n + 1n), m.get(-0), m.get(0 / 0), m.get('nope'), m.get({}), m.get([]), w.get({}), w.get(1), w.has('a'), ws.has(null));
var line = []; for (var i = 0; i < keys.length; i += 2) line.push(m.delete(keys[i]), m.delete(keys[i]), s.delete(keys[i]), w.delete(keys[i]), ws.delete(keys[i]), m.size, s.size, m.has(keys[i])); print(line.join());
line = []; for (var i = 0; i < keys.length; i++) { m.set(keys[i], 'n' + i); line.push(m.get(keys[i]), m.size); } print(line.join()); m.clear(); print(m.size, m.get(1), m.has('a'), m.delete('a'), m.set('a', 1).size, s.add(1) === s, w.set(fn, 2) === w, ws.add(fn) === ws);
// receivers
var M = Map.prototype, S = Set.prototype, W = WeakMap.prototype, WS = WeakSet.prototype, sizeM = Object.getOwnPropertyDescriptor(M, 'size').get, sizeS = Object.getOwnPropertyDescriptor(S, 'size').get;
for (var r of [undefined, null, 1, 'm', {}, [], new Map([[1, 2]]), new Set([1]), new WeakMap(), new WeakSet(), M, S, new Proxy(new Map(), {}), new Date(0), new Map([[1, 2]]).keys(), fn, Object.create(new Map())]) {
  print([M.get, M.has, M.set, M.delete, M.clear, sizeM, S.has, S.add, S.delete, S.clear, sizeS, W.get, W.has, W.set, W.delete, WS.has, WS.add, WS.delete].map(function (f) { return T(function () { var x = f.call(r, 1); return x === r ? 'self' : x; }); }).join());
}
print(T(() => new Map().set.call(new WeakMap(), 1, 2)), T(() => new WeakMap().set({}, 1).get({})), T(() => new WeakMap([[1, 2]])), T(() => new WeakSet([1])), T(() => new WeakMap([[fn, 2]]).get(fn)), T(() => new WeakSet([fn, sym]).has(sym)), T(() => new WeakSet([reg])));
// one key of one shape at a warm site, then the same key after its shape changed
function get(c, k) { return c.get(k); } var P = function (i) { this.i = i; }, pts = [], pm = new Map(), pw = new WeakMap();
for (var i = 0; i < N; i++) { var p = new P(i); pts.push(p); pm.set(p, i); pw.set(p, -i); }
var sum = 0; for (var r = 0; r < 3; r++) for (var i = 0; i < N; i++) sum += get(pm, pts[i]) - get(pw, pts[i]) - 2 * i; print(sum, pm.size === N, pm.get(new P(1)));
var ch = [function (o) { o.a = 1; }, function (o) { delete o.i; }, function (o) { o[5] = 1; }, function (o) { Object.freeze(o); }, function (o) { Object.create(o); }, function (o) { Object.setPrototypeOf(o, {}); }, function (o) { for (var j = 0; j < 200; j++) o['p' + j] = j; }, function (o) { Object.defineProperty(o, 'i', { get: function () { return 0; } }); }];
line = []; for (var c = 0; c < ch.length; c++) { var o = pts[c]; ch[c](o); line.push(get(pm, o), get(pw, o), get(pm, pts[c + 8 < N ? c + 8 : 0]) !== undefined, Object.keys(o).length, Reflect.ownKeys(o).length); if (c !== 3) { o.zz = 1; line.push(get(pm, o)); } } print(line.join());
// many keys: growth, deletes between, the order, a walk that sees both
var g = new Map(), gs = new Set(); for (var i = 0; i < 300; i++) { g.set(i * 7, i); gs.add('k' + i); if (i % 3 === 0) { g.delete(i * 7 - 21); gs.delete('k' + (i - 5)); } } print(g.size, gs.size, [...g.keys()].slice(0, 9).join(), [...gs].slice(-5).join(), g.get(7 * 299), g.get(7 * 297), g.has(7 * 296));
var seen = []; for (var e of g) { if (seen.length > 5) break; seen.push(e[0]); g.delete(e[0] + 7); g.set('n' + e[0], 1); } print(seen.join(), g.size);
print(new Map([[1, 2]]).getOrInsert ? 'up' : 'up', Object.getOwnPropertyNames(new Map()).length, JSON.stringify(new Set([1])), Object.prototype.toString.call(new WeakMap()));
