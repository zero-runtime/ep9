// sort and toSorted: lengths around the short form, each kind of element, comparators that throw,
// change the array or give strange answers, and the order of the comparisons of a short list.
function show(a) { var r = []; for (var i = 0; i < a.length; i++) r.push(i in a ? (a[i] !== null && typeof a[i] === 'object' ? '{' + a[i].k + a[i].i + '}' : Object.is(a[i], -0) ? '-0' : String(a[i])) : '_'); return r.length > 24 ? r.slice(0, 8).join() + '..' + r.join().split('').reduce(function (h, c) { return (h * 31 + c.charCodeAt(0)) | 0; }, 7) : r.join(); }
function up(x, y) { return x - y; } function down(x, y) { return y - x; }
for (var n of [0, 1, 2, 3, 4, 5, 6, 8, 13, 31, 32, 33, 62, 63, 64, 65, 127, 200]) {
  var line = [n];
  for (var f of [function (i) { return i; }, function (i) { return -i; }, function (i) { return (i * 7919) % 31; }, function (i) { return i % 3; }, function (i) { return ((i * 7919) % 31) + 0.5; }, function (i) { return i < n / 2 ? i : n - i; }]) {
    var a = []; for (var i = 0; i < n; i++) a.push(f(i));
    var b = a.slice(); line.push(show(a.slice().sort(up)), show(a.slice().sort(down)), show(a.slice().sort()), show(a.toSorted(up)), a.join() === b.join());
    var o = a.map(function (k, i) { return { k: k, i: i }; }); line.push(show(o.sort(function (x, y) { return x.k - y.k; })));
  }
  print(line.join(' '));
}
print(show([3, , 1, undefined, , 2, undefined].sort()), show([undefined, 3, undefined, 1].sort(up)), show([, , 1].sort()), show([undefined].sort()), show([, undefined].sort()), show([3, , undefined].toSorted()));
print(show(['b', 'a', 'ab', 'abc', '', 'B', 'é', 'z', '\u{1F600}', '\uffff', 'aé', 'a\u1234'].sort()), show([10, 9, 1, 100, -1, -10, 0.5, 1e21, NaN, Infinity].sort()), show([true, false, null, 'n', 1n, 10n, 9n].sort()));
print(T(function () { return [1, Symbol('s'), 0].sort(); }), T(function () { return [Symbol('s')].sort().length; }), T(function () { return [3, 2, 1].sort(null); }), T(function () { return [3, 2, 1].sort({}); }));
var long = 'a rope of many units, '.repeat(3); print(show([long + 'b', long + 'a', long, long + 'aa'].sort()).length, [long + 'b', long + 'a'].sort()[0] === long + 'a');
// The comparisons of a short list, in order.
for (var a of [[3, 1, 4, 2, 5], [1, 2, 3, 4], [4, 3, 2, 1], [2, 2, 1, 1], [5, 1, 5, 1, 5, 1]]) { var log = []; a.sort(function (x, y) { log.push(x + '' + y); return x - y; }); print(log.join(), a.join()); }
for (var c of [function () { return 1; }, function () { return -1; }, function () { return 0; }, function () { return NaN; }, function () { }, function (x, y) { return x > y; }, function (x, y) { return x < y; }, function (x, y) { return String(x - y); }, function (x, y) { return { valueOf: function () { return x - y; } }; }, function (x, y) { return BigInt(1); }, Math.min, up.bind(null)])
  print(T(function () { return show([3, 1, 4, 1.5, 9, 2, 6].sort(c)); }));
// A throw leaves the array as it was; changes of the array under the sort.
var a = [3, 1, 2]; print(T(function () { return a.sort(function () { throw new Error('cmp'); }); }), show(a)); var k = 0; a = [5, 4, 3, 2, 1]; print(T(function () { return a.sort(function (x, y) { if (++k > 4) throw new Error('cmp'); return x - y; }); }), show(a));
for (var act of [function (a) { a.length = 1; }, function (a) { a.push('p'); }, function (a) { a[0] = 0.5; }, function (a) { delete a[1]; }, function (a) { Object.freeze(a); }, function (a) { Object.seal(a); }, function (a) { Object.preventExtensions(a); }, function (a) { a[3000] = 1; }, function (a) { Object.defineProperty(a, 1, { get: function () { return 'g'; }, set: function (v) { print('set', v); }, configurable: true }); }, function (a) { Object.setPrototypeOf(a, null); }]) {
  for (var init of [[3, 1, 2], ['c', 'a', 'b'], [2.5, 1.5, 0.5]]) { a = init; var did = false; print(T(function () { Array.prototype.sort.call(a, function (x, y) { if (!did) { did = true; act(a); } return x < y ? -1 : 1; }); return 'ok'; }), show(Array.from({ length: Math.min(a.length, 6) }, function (_, i) { return a[i]; })), a.length); }
}
print(T(function () { return Object.freeze([2, 1]).sort(up); }), show(Object.seal([2, 1]).sort(up)), show(Object.preventExtensions([2, 1.5]).sort()), show(Array.from(Array.prototype.sort.call({ length: 3, 0: 'c', 2: 'a' }))), T(function () { return Array.prototype.sort.call('ba'); }));
var log = [], px = new Proxy([3, , 1], { get: function (t, k) { log.push(String(k)); return t[k]; }, has: function (t, k) { log.push('?' + String(k)); return k in t; }, set: function (t, k, v) { log.push('=' + k); t[k] = v; return true; }, deleteProperty: function (t, k) { log.push('-' + k); return delete t[k]; } }); px.sort(up); print(log.join());
Array.prototype[1] = 7; a = [9, , 3]; a.sort(up); delete Array.prototype[1]; print(show(a)); class Sub extends Array {} print(Sub.from([2, 1]).sort() instanceof Sub, Sub.from([2, 1]).toSorted() instanceof Sub);
var objects = ['b', 'a', 'c'].map(function (s) { return { toString: function () { log.push(s); return s; } }; }); log = []; print(objects.sort().map(String).join(), log.length); print(T(function () { return [{ toString: function () { throw new Error('zero'); } }, 1].sort(); }));
// Nothing to sort: the checks and the read of the length are still there.
print(show([].sort()), show([].sort(up)), show([, , ,].sort()), show([].toSorted()), Object.freeze([]).sort().length, T(function () { return [].sort(5); }), T(function () { return [].sort(null); }), T(function () { return Array.prototype.sort.call(undefined); }), T(function () { return Array.prototype.sort.call({ get length() { throw new Error('zero'); } }); }));
log = []; var none = { get length() { log.push('length'); return -1; }, get 0() { log.push('0'); return 1; } }; print(Array.prototype.sort.call(none, up) === none, log.join(), typeof Array.prototype.sort.call(5));
var keep = []; for (var i = 0; i < N * 4; i++) { keep = [{ k: i }, { k: i - 1 }, { k: i + 1 }, { k: 0.5 }].sort(function (x, y) { return x.k - y.k; }); if (i > 1 && keep[3].k !== i + 1) print('lost', i); } print(keep.length);
