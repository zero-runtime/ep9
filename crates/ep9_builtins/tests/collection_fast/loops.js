// The callback loops: the callee kinds, this, the arguments, a callback that changes the Array,
// and results of each kind.
var sloppy = function () { return typeof this + (this === globalThis); };
(function () {
'use strict';
var log = [];
function str(a) { if (!Array.isArray(a)) return Object.is(a, -0) ? '-0' : String(a); var r = []; for (var i = 0; i < a.length; i++) r.push(i in a ? str(a[i]) : '_'); return '[' + r.join() + ']' + a.length; }
var M = ['map', 'filter', 'forEach', 'some', 'every', 'find', 'findIndex', 'findLast', 'findLastIndex', 'reduce', 'reduceRight', 'flatMap'];
var srcs = [[], [1], [1, 2, 3, 4], [0.5, 1, NaN], ['a', 'b', 'c'], [1, , 3], [, ,], [{}, null, undefined], [0, -0]];
for (var m of M) for (var s of srcs) {
  print(m, str(s), T(function () { return str(s[m](function (x) { return x; })); }), T(function () { return str(s[m](function (x, y) { return arguments.length + ':' + typeof x + typeof y; })); }), T(function () { return str(s[m](function (x, i, a) { return m[0] === 'r' ? x : a === s && i % 2 === 0; }, 5)); }));
}
class K { static make() { return 1; } } function strict() { return typeof this; }  var arrow = () => typeof this;
function* gen() { yield 1; } async function asy() {} var bound = strict.bind('b', 9), host = Math.max, prox = new Proxy(strict, {});
for (var f of [strict, sloppy, arrow, K, K.make, gen, asy, bound, host, prox, String, Array, undefined, 5, {}]) for (var t of [undefined, null, 1, 's', { o: 1 }, true]) {
  print(typeof f, String(t), T(function () { return str([1, 2].map(f, t)); }), T(function () { return [1, 2].some(f, t); }));
}
// the Array changes under the loop
function change(m, f) { var a = [1, 2, 3, 4, 5], n = 0; var r = T(function () { return str(a[m](function (x, i) { if (n++ < 40) f(a, i, x); return m === 'filter' || m === 'every' ? true : m === 'map' ? x : false; })); }); print(m, r, n, str(a)); }
for (var m of ['map', 'filter', 'forEach', 'some', 'every', 'find', 'findLast', 'reduce', 'reduceRight']) {
  change(m, function (a) { a.pop(); }); change(m, function (a) { a.push(9); }); change(m, function (a, i) { delete a[i + 1]; }); change(m, function (a) { a.length = 0; });
  change(m, function (a, i) { a[i + 1] = 'x'; }); change(m, function (a, i) { a[i + 1] = 0.5; }); change(m, function (a) { a.shift(); }); change(m, function (a) { a.unshift(0); });
  change(m, function (a, i) { Object.defineProperty(a, i + 1, { get: function () { return 'G' + i; }, configurable: true }); }); change(m, function (a) { Object.freeze(a); }); change(m, function (a, i) { if (i === 2) throw new Error('stop'); });
  change(m, function (a) { a[2000] = 1; a.length = 6; });
}
// results of a species constructor, a subclass, a foreign receiver
class S extends Array { constructor(n) { super(n); log.push('new ' + n); } }
var s = S.from([1, 2, 3]); log = []; print(s.map(x => x + 1) instanceof S, s.filter(x => x > 1) instanceof S, s.filter(x => x > 1).length, log.join());
var c = [1, 2, 3]; c.constructor = { [Symbol.species]: function (n) { return { length: n, tag: 1 }; } }; print(JSON.stringify(c.map(x => x * 2)), JSON.stringify(c.filter(x => x > 1)));
c = [1, 2]; c.constructor = undefined; print(str(c.map(x => x)), c.map(x => x).constructor === Array); c.constructor = 5; print(T(() => c.map(x => x)));
for (var m of M) print(m, T(function () { return str(Array.prototype[m].call({ length: 3, 0: 'a', 2: 'c' }, function (x) { return x; })); }), T(function () { return str(Array.prototype[m].call('xyz', function (x) { return x; })); }), T(function () { return Array.prototype[m].call(null, function () {}); }), T(function () { return [1][m](); }));
Array.prototype[1] = 'P'; for (var m of M) print(m, T(function () { return str([1, , 3][m](function (x) { return x; })); })); delete Array.prototype[1];
print(str([1, 2, , 4, ,].map(x => x)), str([1, 2, , 4].map(x => undefined)), str([3, 1, 2].map((x, i) => i === 1 ? 0.5 : x)), str([3, 1, 2].map((x, i) => i === 1 ? 'q' : x)), str([, 1].map(x => x + 0.5)));
var big = []; for (var i = 0; i < 30000; i++) big.push(i); print(big.map(x => x * 2)[29999], big.filter(x => x % 3 === 0).length, big.reduce((a, x) => a + x, 0), big.some(x => x === 29999), big.every(x => x < 29999)); big = null;
// a stack overflow and a throw inside a callback; the frame of the caller stays as it was
function deep(x) { return [x].map(deep); } print(T(function () { deep(1); })); function deep2(x) { return [x].reduce(deep2, 1); } print(T(function () { deep2(1); }));
print(T(function () { return [1, 2, 3].map(function (x) { if (x === 2) throw new RangeError('two'); return x; }); }), T(function () { return [3, 1, 2].sort(function (a, b) { throw new RangeError('cmp'); }); }));
print([3, 1, 2, 10].sort((a, b) => a - b).join(), [3, 1, 2].sort(function () { return NaN; }).join(), [3, 1, , 2].sort((a, b) => b - a).join(), ['b', 'a', undefined].sort((a, b) => a < b ? -1 : 1).join(), [5, 4, 6].sort(function (a, b) { return a - b; }.bind(1)).join(), ["b", "a"].sort(Function.prototype.call.bind(String.prototype.localeCompare)).join(), T(() => [2, 1].sort(5)));
// nested loops and a callback that calls through apply
print([1, 2].map(x => [3, 4].map(y => [5].map(z => x * y + z).join()).join('/')).join(';'), [1, 2].map(function () { return Array.prototype.slice.call(arguments).length; }).join(), [[1, 2], [3]].map(a => Math.max.apply(null, a)).join());
var st = new Set([1, 'b', 3]), mp = new Map([[1, 'x'], ['k', 'y']]);
for (var f of [strict, sloppy, bound, host, K, undefined]) print(T(function () { return st.forEach(f, 1); }), T(function () { return mp.forEach(f, null); }));
log = []; st.forEach(function (v, k, o) { log.push(v, k, o === st, typeof this); if (v === 1) { st.delete('b'); st.add('late'); } }, 'T'); print(log.join());
log = []; mp.forEach((v, k, o) => { log.push(v, k, o === mp); if (k === 1) { mp.clear(); mp.set('n', 1); } }); print(log.join());
})();
