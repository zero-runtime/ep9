// The methods of Number, Math, BigInt and Symbol as a program calls them.
function put() {
  var s = Array.prototype.join.call(arguments, ' '), h = 0;
  for (var i = 160; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(s.length > 180 ? s.slice(0, 160) + ' ..' + s.length + ':' + h : s);
}
function show(a) { return typeof a === 'string' ? '"' + a + '"' : Object.is(a, -0) ? '-0' : typeof a === 'bigint' ? a + 'n' : String(a); }
function method(name, n) { return new Function('o', 'a', 'b', 'c', 'return o.' + name + '(' + ['a', 'b', 'c'].slice(0, n) + ')'); }
var numbers = [0, -0, 1, -1, 7, 10, 255, 256, 999, -12345, 0.1, 0.5, 1.5, -2.5, 1 / 3, 123.456, 1e21, 1e-7, 4.35, 1.005, 2147483647, 2147483648, -2147483648, 4294967295, 2 ** 53, 2 ** 53 - 1, 1.7976931348623157e308, 5e-324, 1e300, NaN, Infinity, -Infinity];
var others = [new Number(5.5), '5', null, undefined, true, {}, 5n, Symbol()];
var calls = { toString: [[], [10], [2], [16], [36], [3], [undefined], [37], [1], ['16'], [16.9]], toFixed: [[], [0], [1], [2], [20], [100], [101], [-1], [undefined], ['1'], [1.9]], toPrecision: [[], [1], [3], [21], [100], [0], [101], [undefined], ['2']], toExponential: [[], [0], [2], [20], [100], [101], [undefined], ['1']], valueOf: [[]] };
for (var name in calls) for (var kind of [numbers, others]) { var line = []; for (var x of kind) for (var a of calls[name]) { var f = kind === numbers ? method(name, a.length) : new Function('o', 'a', 'return Number.prototype.' + name + '.call(o' + ',a'.slice(0, 2 * a.length) + ')'), n = 0, r; do r = T(function () { return show(f(x, a[0])); }); while (++n < 2); line.push(r); } put(name, line.join('|')); }
// Math with 0 to 3 arguments. (Functions whose last digit may differ between machines are left out.)
var odd = numbers.concat(['3', null, undefined, true, [2], { valueOf: function () { return 6.5; } }]);
for (name of ['abs', 'ceil', 'floor', 'round', 'trunc', 'sign', 'sqrt', 'clz32', 'fround', 'imul', 'max', 'min', 'pow', 'hypot']) { var f0 = method(name, 0), f1 = method(name, 1), f2 = method(name, 2), f3 = method(name, 3), line = [T(function () { return show(f0(Math)); })]; for (var x of odd) { line.push(T(function () { return show(f1(Math, x)); })); if (/imul|max|min|pow|hypot/.test(name)) for (var y of odd) { if (name === 'pow' && !(Number.isInteger(+x) && Number.isInteger(+y) && Math.abs(x) < 300 && Math.abs(y) < 7)) continue; if (name === 'hypot' && !(Number.isInteger(+x) && Number.isInteger(+y) && Math.abs(x) < 300 && Math.abs(y) < 300)) continue; line.push(T(function () { return show(f2(Math, x, y)); }), T(function () { return show(f3(Math, x, y, 2)); })); } } put(name, line.join('|')); }
put([0, -0, 1, NaN, Infinity].map(function (x) { return ['sin', 'cos', 'tan', 'asin', 'atan', 'exp', 'log', 'log2', 'log10', 'cbrt', 'sinh', 'tanh', 'expm1', 'log1p'].map(function (n) { return x === 1 ? typeof Math[n](x) : show(Math[n](x)); }).join(); }).join('|'), T(function () { return Math.max(1, 5n); }), T(function () { return Math.abs(Symbol()); }), Math.max(), Math.min(), show(Math.max(-0, 0)), show(Math.min(0, -0)), Math.max(NaN, 1), Math.max(1, NaN, 3), Math.max(1, 2, 3, 4, 5), Math.min(5, 4, 3, 2, 1.5));
var log = []; function w(n) { return { valueOf: function () { log.push(n); return n; } }; } Math.max(w(1), w(NaN), w(3)); Math.pow(w(4), w(5)); Math.hypot(w(6), w(7), w(8)); Math.imul(w(9), w(10)); Math.atan2(w(11), w(12)); put(log);
// Exact powers, and powers next to them.
var line = []; for (var b of [2, 3, -3, 5, 7, 10, 15, 100, 1.5, -0.5, 0.1]) for (var e = -4; e < 24; e++) { var p = b ** e, q = Math.pow(b, e); line.push(p === q, Number.isInteger(b) && e >= 0 && Number.isSafeInteger(p) ? show(p) : ''); } put('pow', line.join('|'));
put([2 ** 0.5, 4 ** 0.5, (-8) ** (1 / 3), 0 ** 0, NaN ** 0, 1 ** Infinity, (-1) ** Infinity, (-0) ** -1, (-0) ** -2, (-0) ** 3, 0 ** -1, Infinity ** -1, (-Infinity) ** 3, (-Infinity) ** -3, 0.5 ** 1075, 0.5 ** 1074, 2 ** 1023, 2 ** 1024, 10 ** 308, 10 ** 309, 10 ** -5, 10 ** -323].map(show).join('|'));
// Tests of Number, the conversions of `|`, `%` and the like.
for (name of ['isInteger', 'isSafeInteger', 'isFinite', 'isNaN']) put(name, odd.concat(others).map(function (x) { return T(function () { return [Number[name](x), globalThis[name] ? T(function () { return globalThis[name](x); }) : ''].join(); }); }).join('|'));
put(numbers.map(function (x) { return [x | 0, x >>> 0, x >> 1, x << 3, ~x, x & 255, x ^ 1, x % 7, x % -2.5, -x % 3, x / 3 | 0].map(show).join(); }).join('|'));
put([undefined, null, true, false, '', ' ', 'x', '7', [], [7], [1, 2], {}, new Date(5), 5n, Object(5n), Symbol()].map(function (v) { return T(function () { return show(Number(v)); }) + '/' + T(function () { return show(+v); }) + '/' + T(function () { return Boolean(v) + '' + !v + new Boolean(v); }); }).join('|'), Number(), new Number().valueOf(), Boolean(), show(Number(2n ** 70n)));
// BigInt, one digit of 64 bits and more, at each edge of the short forms.
var bigs = [0n, 1n, -1n, 7n, -8n, 2n ** 31n, 2n ** 63n - 1n, 2n ** 63n, -(2n ** 63n), 2n ** 64n - 1n, 2n ** 64n, -(2n ** 64n), 2n ** 127n - 1n, -(2n ** 127n), 2n ** 127n, 2n ** 128n - 1n, 2n ** 128n, 3n ** 100n, -(5n ** 77n), 2n ** 1024n - 1n, 12345678901234567890n, 10n ** 31n, 10n ** 32n];
for (var op of ['+', '-', '*', '/', '%', '&', '|', '^', '<', '<=', '==', '===']) { f = new Function('a', 'b', 'return a ' + op + ' b'); put(op, bigs.map(function (a) { return bigs.map(function (b) { return T(function () { return show(f(a, b)); }); }).join(); }).join('|')); }
for (op of ['<<', '>>', '**']) { f = new Function('a', 'b', 'return a ' + op + ' b'); put(op, bigs.map(function (a) { return [0n, 1n, 5n, 63n, 64n, 65n, 127n, 128n, 200n, -1n, -64n, -130n].filter(function (b) { return op !== '**' || b >= -1n && b < 66n; }).map(function (b) { return T(function () { return show(f(a, b)); }); }).join(); }).join('|')); }
put(bigs.map(function (a) { var x = a, y = a, u = a; x++; y--; return [x, y, -a, ~a, a.toString(), a.toString(16), a.toString(2).length, a.toString(36), Number(a), a == 7, a < 7.5, a > '6', a == '7', BigInt.asIntN(64, a), BigInt.asUintN(64, a), BigInt.asIntN(8, a), BigInt.asUintN(127, a), BigInt.asUintN(0, a), !a, typeof a, a.toLocaleString('en')].map(show).join(); }).join('|'));
put(['0', '', ' 12 ', '-5', '+5', '0x1f', '0b11', '0o7', '-0x1', '1.5', 'x', '1n', '9'.repeat(31), '9'.repeat(32), '9'.repeat(33), '-' + '9'.repeat(40), '1'.repeat(200)].map(function (s) { return T(function () { return show(BigInt(s)); }); }).join('|'), [0, -0, 1.5, 1e21, NaN, true, null, undefined, {}, [5]].map(function (v) { return T(function () { return show(BigInt(v)); }); }).join('|'), T(function () { return new BigInt(1); }), T(function () { return 1n + 1; }), T(function () { return +1n; }), T(function () { return 1n >>> 0n; }), T(function () { return BigInt.asIntN(-1, 1n); }), 1n + 'x', `${2n}`);
// The remainder (a sum of the bits of the results), and a text with a number.
var pool = [0, -0, 1, 2.5, 3, 7.25, 10, 1000, 2147483647, 4294967296, 1e-7, 0.1, 123456789.125, 9007199254740991, 1e21, 1e300, 5e-324, 2.2250738585072014e-308, 1.7976931348623157e308, NaN, Infinity];
var bits = new DataView(new ArrayBuffer(8));
for (var y of pool) {
  var sum = 0, line = [];
  for (var x of pool) for (var s of [1, -1]) {
    var r = s * x % y;
    bits.setFloat64(0, r !== r ? 0.125 : r);
    sum = (sum * 31 + bits.getInt32(0) + bits.getInt32(4)) | 0;
    line.push(r);
  }
  print('%', y, sum, line.slice(4, 24).join(' '));
}
for (var i = 0, seed = 42, sum = 0; i < 200; i++) { seed = (seed * 16807) % 2147483647; sum += seed % 7.25; }
print('seed', seed, sum);
for (var x of [0, -0, 7, -15, 1234567, 4294967296, 0.5, 1e21, -1e-7, NaN, -Infinity]) print('text', '' + x, x + '', 'abcdefghijklm' + x, x + 'nopqrstuvwxyz', `${x}`, 'v' + x + x);
var log = [], v = { valueOf: function () { log.push('v'); return 3; }, toString: function () { log.push('s'); return 'o'; } };
print('orders', 'a' + v, v + 1, 1 + v, `${v}`, v % 2, 7 % v, v ** 2, null + 1, true + 'x', 'x' + null, undefined + 'y', [1] + 2, log.join(''));
// parseInt of a Number: its text has the digits of the integer part, or an exponent.
var near = [0, -0, 0.5, -0.5, 0.999999, 1, 1.5, -1.5, 12.5, 2147483647.5, -2147483648.5, 4294967296.25, 4503599627370495.5, 9007199254740991, -9007199254740991, 9007199254740992, 9007199254740994, 123456789012345680000, 1e21, -1.5e21, 0.000001, 1e-7, -5e-7, 5e-324, 1.7976931348623157e308, NaN, Infinity, -Infinity];
for (var radix of [undefined, 10, 0, 16, 2]) for (var n = 0; n < 2; n++) print('parseInt', radix, near.map(function (x) { var i = radix === undefined ? parseInt(x) : parseInt(x, radix); return Object.is(i, -0) ? '-0' : String(i); }).join());
