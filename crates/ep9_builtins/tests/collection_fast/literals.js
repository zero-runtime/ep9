// Nested array and object literals: a new array or object each time, with the kinds that later
// stores need, and the same objects from each run of the site.
function show(v) { return JSON.stringify(v, function (k, x) { return x === undefined ? 'undef' : typeof x === 'bigint' ? x + 'n' : Object.is(x, -0) ? '-0' : typeof x === 'number' && x !== x ? 'NaN' : x; }); }
var makers = [
  function () { return [[1, 2], [3, 4]]; }, function () { return [[1.5, 2], ['a', 'b'], [], [[]]]; }, function () { return [{ a: 1, b: 'x' }, { a: 2, b: 'y' }]; }, function () { return [{ a: 1, b: [1, 2] }, { a: 1, b: [0.5] }, { b: 1, a: 2 }]; },
  function () { return { p: { q: { r: [1, { s: 't' }] } }, u: [] }; }, function () { return [1, [2, , 3], , [, ,], 'z']; }, function () { return [{}, {}, { x: undefined }, [null, true, false]]; }, function () { return [{ '0': 'zero', a: 1 }, { 'a b': 1, 1.5: 2 }]; },
  function () { return [{ a: 1, a: 2 }, { b: 1, a: 1, b: 3 }]; }, function () { return [{ __proto__: null, a: 1 }, { ['__proto__']: 5 }]; }, function () { return [[1n], { n: 2n }, 'text', -0, NaN]; }, function (x) { return [[x, 1], { v: x, w: [x] }, [[x]]]; },
  function () { return { a: [1, 2.5, 'm'], b: { c: 1.5, d: [2.5] } }; }, function () { return [{ get g() { return 5; }, h: 1 }, { m() { return 1; }, h: [2] }]; }, function (x) { return [{ [x]: 1, k: 2 }, { ...{ s: 1 }, t: [1] }]; },
  function () { return [{ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9, j: 10, k: 11, l: 12 }, { a: 1 }]; }
];
for (var round = 0; round < 6; round++) for (var i = 0; i < makers.length; i++) { var v = makers[i]('arg'); if (round === 0 || round === 5) print(i, show(v), Object.keys(v).join()); }
// Each run gives new objects; a change of one is not seen in the next one.
for (var i = 0; i < makers.length; i++) { var f = makers[i], x = f(1), y = f(1), inner = Object.keys(x).filter(function (k) { return x[k] !== null && typeof x[k] === 'object'; });
  print(i, x !== y, inner.every(function (k) { return x[k] !== y[k]; })); inner.forEach(function (k) { if (Array.isArray(x[k])) { x[k].push('p', 0.5); x[k][0] = {}; } else { x[k].a = 'changed'; x[k].later = [1]; delete x[k].b; } }); if (Array.isArray(x)) x.length = 1; print(show(f(1)) === show(y), show(x)); }
// The attributes, the order of the keys, the holes; the setters of the prototypes do not run.
var v = makers[3](); print(JSON.stringify(Object.getOwnPropertyDescriptors(v[0])), Object.keys(v[2]).join(), 1 in makers[5]()[1], makers[5]()[3].length, 2 in makers[5]());
Object.defineProperty(Object.prototype, 'b', { set: function () { print('setter'); }, get: function () { return 'inherited'; }, configurable: true }); Object.defineProperty(Array.prototype, 1, { set: function () { print('setter'); }, configurable: true });
for (var i of [0, 2, 3, 5, 12]) print(show(makers[i]())); delete Object.prototype.b; delete Array.prototype[1]; print(makers[0]()[0].concat(makers[0]()[1]).join(), makers[1]()[0][0] + makers[1]()[0][1]);
// The same function text many times, and a site that a second realm runs too.
var sum = 0; for (var i = 0; i < N * 4; i++) { var f = new Function('x', 'return [{ a: ' + i + ', b: [x, ' + i + '] }, { c: { d: ' + i + ' } }];'); for (var j = 0; j < 4; j++) { var r = f(j); sum += r[0].a + r[0].b[0] + r[0].b[1] + r[1].c.d; } } print(sum === (N * 4 - 1) * N * 4 / 2 * 12 + N * 4 * 6);
var other = createRealm(), g = other.eval('(function () { return [{ a: 1, b: [2] }, [3, [4]]]; })'); for (var i = 0; i < 4; i++) { var r = g(); } print(show(r), Object.getPrototypeOf(r) === other.Array.prototype, Object.getPrototypeOf(r[0]) === other.Object.prototype, Object.getPrototypeOf(r[1][1]) === other.Array.prototype);
var keep = []; for (var i = 0; i < N * 10; i++) { keep.push(makers[4]()); if (keep.length > 20) keep.shift(); } print(keep.every(function (k) { return show(k) === show(makers[4]()); }));
