// indexOf, lastIndexOf and includes: every kind of value in every kind of store, at each place
// around the steps of the vector loops.
var big = 9007199254740993n, sym = Symbol('q'), ob = {}, fn = function () {};
var vals = [0, -0, 1, -1, 5, 5.5, NaN, Infinity, -Infinity, 2147483647, -2147483648, 2147483648, 1e300, 5e-324, '', 'abc', 'a' + String('bc'), 'x'.repeat(40), 'é', '\u0416', true, false, null, undefined, 0n, 5n, -5n, big, sym, ob, fn, [], '5'];
function name(v) { return typeof v === 'symbol' ? 'sym' : Object.is(v, -0) ? '-0' : typeof v === 'bigint' ? v + 'n' : typeof v === 'object' && v ? 'ob' : typeof v === 'function' ? 'fn' : typeof v === 'string' ? '"' + v.slice(0, 5) + '"' : String(v); }
var stores = {
  ints: function () { return [0, 1, 5, -1, 2147483647, -2147483648]; },
  doubles: function () { return [0.5, -0, 5, 5.5, NaN, Infinity, 1e300, 5e-324, 2147483648, 1]; },
  zeros: function () { return [1.5, 0]; },
  all: function () { return vals.slice(); },
  boxed: function () { var a = ['s', 0.5, 5.5]; a[1] = 10 / 2; a.push(0 * -1, 2.5 * 2, 'ab' + 'c'); return a; },
  holes: function () { return [1, , 5, , undefined]; },
  strings: function () { return ['', 'ab', 'abc', 'é', '\u0416', 'x'.repeat(40), '5']; }
};
for (var s in stores) for (var v of vals) {
  var a = stores[s](); print(s, name(v), a.indexOf(v), a.lastIndexOf(v), a.includes(v), a.indexOf(v, 2), a.lastIndexOf(v, -2), a.includes(v, 3));
}
for (var n = 0; n < 45; n++) {
  var ints = [], dbl = [], obs = [], strs = [], line = [n];
  for (var i = 0; i < n; i++) { ints.push(i + 100); dbl.push(i + 100.5); obs.push({}); strs.push('k' + i); }
  line.push(ints.indexOf(7), dbl.indexOf(7), obs.indexOf(ob), strs.indexOf('z'), ints.lastIndexOf(7), dbl.lastIndexOf(7), ints.includes(NaN), dbl.includes(NaN));
  var ok = 0;
  for (var at = 0; at < n; at++) {
    var q = ints.slice(), d = dbl.slice(), o = obs.slice(), t = strs.slice(), h = ints.slice();
    q[at] = 7; d[at] = 7; o[at] = ob; t[at] = 'z' + 'z'; delete h[at];
    ok += q.indexOf(7) === at && d.indexOf(7) === at && o.indexOf(ob) === at && t.indexOf('zz') === at && q.lastIndexOf(7) === at && d.lastIndexOf(7) === at && o.lastIndexOf(ob) === at && t.lastIndexOf('zz') === at;
    ok += q.includes(7) && d.includes(7) && o.includes(ob) && t.includes('zz') && !q.includes(8) && h.includes(undefined) && h.indexOf(undefined) === -1 && h.lastIndexOf(undefined) === -1;
    ok += h.indexOf(100 + n - 1) === (at === n - 1 ? -1 : n - 1) && h.lastIndexOf(100) === (at === 0 ? -1 : 0);
    d[at] = NaN; ok += d.includes(NaN) && d.indexOf(NaN) === -1 && d.lastIndexOf(NaN) === -1;
    d[at] = -0; ok += d.includes(0) && d.indexOf(0) === at && d.lastIndexOf(-0) === at;
    if (at + 3 < n) { q[at + 3] = 7; ok += q.lastIndexOf(7) === at + 3 && q.indexOf(7) === at && q.indexOf(7, at + 1) === at + 3 && q.lastIndexOf(7, at + 2) === at; }
  }
  line.push(ok); print(line.join());
}
// a hole asks the prototype chain; an Array that changes in valueOf; other receivers
Array.prototype[1] = 'P'; Object.prototype[3] = 5.5;
print([0, , 2, , 4].indexOf('P'), [0, , 2, , 4].includes(5.5), [0, , 2, , 4].lastIndexOf('P'), [0, , 2, , 4].indexOf(5.5), [0].concat([,]).indexOf('P'));
delete Array.prototype[1]; delete Object.prototype[3];
var a = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]; print(a.indexOf(9, { valueOf: function () { a.length = 5; return 0; } }), a.includes(undefined, { valueOf: function () { a.length = 2; return 0; } }), a.lastIndexOf(2, { valueOf: function () { a.length = 1; return 5; } }));
for (var f of ['indexOf', 'lastIndexOf', 'includes']) {
  print(f, Array.prototype[f].call('abcabc', 'c'), Array.prototype[f].call({ length: 3, 1: 'q' }, 'q'), T(function () { return Array.prototype[f].call(null, 1); }), Object.freeze([1, 2, 3])[f](3), [][f](1), [1, 2, 3][f](1, 5), [1, 2, 3][f](3, -1), [1, 2, 3][f](1, -Infinity), [1, 2, 3][f](1, Infinity));
}
var log = []; var p = new Proxy([1, , 3], { has: function (t, k) { log.push('has ' + k); return k in t; }, get: function (t, k) { log.push('get ' + String(k)); return t[k]; } });
print(p.indexOf(3), p.includes(undefined), p.lastIndexOf(1), log.join());
var sparse = []; sparse[50000] = 'end'; sparse[3] = 1; print(sparse.indexOf('end'), sparse.lastIndexOf(1), sparse.includes('end'));
