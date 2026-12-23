var log = [], conv = { valueOf: function () { log.push('v'); return -2.5; } };
var v = [0, -0, 1, -1, 2147483647, -2147483648, 0.5, -0.5, 1.5, 2.5, -1.5, 0.49999999999999994, 4503599627370497.5, 1e300, -1e300, 5e-324, NaN, Infinity, -Infinity, '7.5', 'x', null, undefined, true, conv];
function t(x) { return Object.is(x, -0) ? '-0' : String(x); }
var one = ['abs', 'ceil', 'floor', 'round', 'sign', 'sqrt', 'trunc'];
for (var n of one) { var f = Math[n], out = []; for (var k = 0; k < R; k++) { out = []; for (var x of v) { var r = Math[n](x); if (!Object.is(r, f(x))) print('differs', n); out.push(t(r)); } } print(n, out.join()); }
function floor(x) { return Math.floor(x); } function abs(x) { return Math.abs(x); } var s = 0;
for (var i = 0; i < 400; i++) s += floor(i / 3) + abs(-i) + Math.sqrt(i) + Math.sign(-i); print(s);
var h = 0; for (var a of v) for (var b of v) { var m = Math.max(a, b), q = Math.min(a, b), u = Math.imul(a, b); h = (h * 31 + (t(m) + t(q) + t(u)).length) | 0; if (typeof a !== 'object' && typeof b !== 'object') { if (t(m) !== t(Math.max(b, a)) || t(q) !== t(Math.min(b, a))) print('order', t(a), t(b)); } }
print(h, t(Math.max(0, -0)), t(Math.max(-0, 0)), t(Math.min(0, -0)), t(Math.min(-0, 0)), t(Math.max(-0, -0)), Math.max(1, NaN), Math.min(NaN, 1), Math.max(3, 2.5), Math.min(-3, 2.5), Math.imul(65537, 65537), Math.imul(-5, 12));
print(Math.floor(), Math.floor(1.5, 2), Math.max(), Math.max(4), Math.max(1, 2, 3), log.length);
for (var bad of [Symbol(), 1n, { valueOf: function () { throw new EvalError('t'); } }]) for (var n of one) try { Math[n](bad); } catch (e) { print(n, e.name, e.message); }
var r = Math.random(), r2 = Math.random(); print(r >= 0 && r < 1, r !== r2, typeof Math.random(1));
var keep = Math.floor; Math.floor = function (x) { return 'mine ' + x; }; print(floor(1.5)); Math.floor = keep; print(floor(1.5));
