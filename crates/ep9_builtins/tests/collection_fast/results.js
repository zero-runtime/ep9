// The arrays that map and filter make: each order of kinds, holes, far indexes, growth, callbacks
// that throw or change the source, and a result that is not a plain array.
function show(a, d) {
  if (a === null || typeof a !== 'object') return Object.is(a, -0) ? '-0' : typeof a === 'string' ? '"' + a + '"' : typeof a === 'bigint' ? a + 'n' : String(a);
  if (!Array.isArray(a)) return '{' + Object.keys(a).map(function (k) { return k + ':' + show(a[k], 1); }) + '}';
  var r = '', keys = Object.keys(a); for (var k of keys.slice(0, 14)) r += (r ? ' ' : '') + k + '=' + show(a[k], 1); return '[' + r + ']' + keys.length + '/' + a.length;
}
function fill(n, f) { var a = []; for (var i = 0; i < n; i++) a.push(f(i)); return a; }
var o = { v: 1 }, id = function (x) { return x; };
var values = { int: 7, double: 1.5, minus: -0, nan: NaN, string: 's', object: o, undef: undefined, nil: null, big: 5n, max: 2147483647, over: 2147483648, yes: true };
for (var p in values) for (var q in values) {
  var x = values[p], y = values[q], a = [0, 1, 2, 3].map(function (v, i) { return i < 2 ? x : y; }), b = [x, y, x, y, x, y].filter(function (v, i) { return i > 0; });
  a.push(0.5, 'p'); b.push(1); b[0] = o; print(p, q, show(a), show(b), show([x].map(function () { return y; })));
}
for (var n of [0, 1, 2, 3, 4, 5, 8, 9, 16, 17, 40, 300]) {
  var s = fill(n, function (i) { return i; });
  print(n, show(s.map(id)), show(s.map(function (v) { return v + 0.5; })), show(s.map(function (v) { return v === n - 1 ? 'last' : v; })), show(s.map(function (v) { return v < n / 2 ? v : v + 0.5; })), show(s.filter(function (v) { return v % 3; })), show(s.filter(function () { return false; })), show(s.filter(function (v) { return v === n - 1; })), s.map(id) !== s);
}
// Holes: they stay holes in a map and go in a filter; the length of a map is that of the source.
var h = [1, , 3, , , 6]; h.length = 9; print(show(h.map(id)), show(h.map(String)), show(h.filter(function () { return true; })), show(new Array(5).map(id)), show(new Array(5).filter(id)), show([, 1.5].map(id)), show([, 'a', ,].map(id)));
var far = [1, 2]; far[5000] = 'far'; print(show(far.map(id)), show(far.filter(function () { return true; }))); far[1100] = 0.5; print(show(far.map(id)), show(far.map(function (v) { return 1; }))); var gap = new Array(3000); gap[2500] = 1; gap[2999] = 2; print(show(gap.map(id)), show(gap.filter(id)));
var late = new Array(1500); late[1023] = 1; late[1024] = 2; print(show(late.map(id))); late = []; late[1000000] = 1; print(show(late.map(id)), show(late.filter(id)));
// A Number that is no int32 comes first, then each other kind: at each place, also where the room ends, and behind holes.
for (var q in values) for (var at of [1, 3, 4, 5, 8, 9]) { var y = values[q], src = fill(12, function (i) { return i === at ? y : i + 0.5; }), m = src.map(id), f = src.filter(function () { return true; }), g = src.map(function (v, i) { return i < at ? 0.25 : y; }); m.push('p'); f.push(-0.5); g[0] = o; print(q, at, show(m), show(f), show(g)); }
print(show([0.5, , 1, , -0, NaN, 2].map(id)), show([, 1.5, , 's', 2.5].map(id)), show([, NaN, 3].map(id)), show([1.5, 2, 4294967296, 2147483647, -2147483649].map(id)), show([0.5, 'a', , 1.5].filter(function () { return true; })));
var df = [0.5, 1]; df[2000] = 2.5; print(show(df.map(id)), show(df.filter(function () { return true; }))); df[1500] = 's'; print(show(df.map(id))); df = [0.5]; df.length = 6; print(show(df.map(id)), show(df.map(String))); for (var n of [100, 3000]) { df = fill(n, function (i) { return i / 4; }); var dm = df.map(function (v) { return v + 0.125; }), dd = df.filter(function (v) { return v % 1; }); print(show(dm), show(dd), dm.reduce(function (s, v) { return s + v; }), dd.reduce(function (s, v) { return s + v; })); }
// Changes of the source under the loop, a throw, and what the callback gets.
var a = [1, 2, 3, 4]; print(show(a.map(function (v, i, s) { if (i === 1) s.length = 3; return s === a ? v * 2 : 'other'; })), show(a)); a = [1, 2, 3]; print(show(a.map(function (v, i) { if (i === 0) { a.push(9); a[2] = 'now'; } return v; })), show(a)); a = [1, 2, 3]; print(show(a.filter(function (v, i) { a[i] = 0; delete a[2]; return true; })), show(a));
print(T(function () { return [1, 2].map(function () { throw new Error('mapper'); }); }), T(function () { return [1, 2].filter(function (v) { if (v > 1) throw new Error('mapper'); return true; }); }), T(function () { return [1].map(5); }), T(function () { return [].map(); }), T(function () { return [].filter({}); }), T(function () { return Array.prototype.map.call(null, id); }));
print(show([3, 4].map(function (v) { return [v, this.q]; }, { q: 'this' })), show([[1, 2], [3]].map(function (r) { return r.map(function (v) { return v * 10; }); })), show([1, 2, 3].map(function (v) { return [v, v + 1].filter(function (w) { return w > 2; }); })));
// The result is not a plain array, or JS can see how it is made.
class Sub extends Array {} var sub = Sub.from([1, 2, 3]); print(sub.map(id) instanceof Sub, sub.filter(id) instanceof Sub, show(sub.map(id)), show(sub.filter(function (v) { return v > 1; })));
var log = [], own = [1, 2, 3]; own.constructor = { [Symbol.species]: function (n) { log.push('new ' + n); return new Proxy({}, { defineProperty: function (t, k, d) { log.push(k + '=' + d.value); return Reflect.defineProperty(t, k, d); }, set: function (t, k, v) { log.push('set ' + k); t[k] = v; return true; } }); } };
own.map(function (v) { log.push('cb' + v); return v; }); own.filter(function (v) { log.push('cf' + v); return v > 1; }); print(log.join()); own.constructor = { [Symbol.species]: function () { return Object.freeze([]); } }; print(T(function () { return own.map(id); }), T(function () { return own.filter(id); }), T(function () { return own.filter(function () {}).length; }));
print(show(Array.prototype.map.call({ length: 3, 0: 'a', 2: 'c' }, id)), show(Array.prototype.map.call('str', id)), show(Array.prototype.filter.call({ length: 3, 0: 'a', 2: 'c' }, id)), T(function () { return Array.prototype.map.call({ length: 4294967296 }, id); }), show(new Proxy([1, , 3], {}).map(id)));
Array.prototype[1] = 'P'; print(show([1, , 3].map(id)), show([1, , 3].filter(id)), show(new Array(3).map(id))); delete Array.prototype[1]; Object.defineProperty(Array.prototype, 0, { set: function () { print('setter'); }, configurable: true }); print(show([1, 2].map(id)), show([1, 2].filter(id))); delete Array.prototype[0];
var other = createRealm(), oa = other.eval('[1, 2]'); print(Object.getPrototypeOf(oa.map(id)) === other.Array.prototype, Object.getPrototypeOf(Array.prototype.map.call(oa, id)) === Array.prototype, Object.getPrototypeOf(Array.prototype.filter.call(oa, id)) === Array.prototype);
// Each value stays alive while the callbacks make garbage.
var keep = []; for (var i = 0; i < N * 4; i++) { var r = fill(9, function (j) { return { i: i * j }; }).map(function (v) { return { w: v.i, t: 'x' + v.i }; }), f = r.filter(function (v) { return [v.w, 'y' + v.t].length && v.w % 2 === 0; }); for (var j = 0; j < 9; j++) if (r[j].w !== i * j || r[j].t !== 'x' + i * j) print('lost', i, j); keep = keep.concat(f).slice(-5); } print(keep.length);
