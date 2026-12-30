// The methods of Date as a program calls them, and Date.parse. The lines hold for each time zone of the machine:
// a local value is shown only next to the value that the steps of the language give for it.
function put() {
  var s = Array.prototype.join.call(arguments, ' '), h = 0;
  for (var i = 160; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(s.length > 180 ? s.slice(0, 160) + ' ..' + s.length + ':' + h : s);
}
function method(name, n) { return new Function('o', 'a', 'b', 'c', 'd', 'return o.' + name + '(' + ['a', 'b', 'c', 'd'].slice(0, n) + ')'); }
var times = [0, 1, -1, 86399999, 86400000, -86400000, 951782400000, 951868799999, 951868800000, 4107542399999, 1709596800123, -62198755200000, -62167219200000, 8.64e15, -8.64e15, NaN, 1e12, 1234567890123, -1e13, 68169600000, 1078012800000];
var gets = ['getUTCFullYear', 'getUTCMonth', 'getUTCDate', 'getUTCDay', 'getUTCHours', 'getUTCMinutes', 'getUTCSeconds', 'getUTCMilliseconds', 'getTime', 'valueOf', 'toISOString', 'toUTCString', 'toJSON'];
for (var g of gets) { var f = method(g, 0); put(g, times.concat(times).map(function (t) { return T(function () { return f(new Date(t)); }); }).join('|'), T(function () { return f.call(null, { getTime: 1 }); }), T(function () { return Date.prototype[g].call({}); }), T(function () { return Date.prototype[g].call(5); })); }
// The fields of one Date and of many, in turn.
var kept = new Date(1709596800123), gy = method('getUTCFullYear', 0), gm = method('getUTCMonth', 0), gd = method('getUTCDate', 0), line = [];
for (var i = 0; i < 400; i++) { var d = new Date(i * 86400000 * 37 - 5e12); line.push(gy(d) + '-' + gm(d) + '-' + gd(d) + (gy(kept) === 2024 && gm(kept) === 2 && gd(kept) === 5 ? '' : 'BAD') + (new Date(Date.UTC(gy(d), gm(d), gd(d))).getTime() === d.getTime() ? '' : '!')); }
put(line.join(' '));
// Local fields against UTC fields of the shifted time.
var pairs = [['getFullYear', 'getUTCFullYear'], ['getMonth', 'getUTCMonth'], ['getDate', 'getUTCDate'], ['getDay', 'getUTCDay'], ['getHours', 'getUTCHours'], ['getMinutes', 'getUTCMinutes'], ['getMilliseconds', 'getUTCMilliseconds']];
for (var p of pairs) { var a = method(p[0], 0), b = method(p[1], 0), bad = 0; for (i = 0; i < 300; i++) { d = new Date(i * 86400000 * 61 + i * 1234567); if (a(d) !== b(new Date(d.getTime() - d.getTimezoneOffset() * 60000))) bad++; } print(p[0], bad, a(new Date(NaN))); }
// The setters: 0 to 4 arguments, values with a valueOf that changes the Date, NaN, far values.
var sets = { setUTCFullYear: 3, setUTCMonth: 2, setUTCDate: 1, setUTCHours: 4, setUTCMinutes: 3, setUTCSeconds: 2, setUTCMilliseconds: 1, setTime: 1, setFullYear: 3, setMonth: 2, setDate: 1, setHours: 4, setMinutes: 3, setSeconds: 2, setMilliseconds: 1 };
var args = [[], [0], [5], [-1], [31], [1.9], ['7'], [NaN], [undefined], [null], [1e9], [1e20], [Infinity], [1, 2], [2, 29], [70, -1], [1, 2, 3], [2023, 1, 29], [1, undefined], [1, 2, 3, 4], [23, 59, 59, 999], [24, 60, 60, 1000]];
for (var s in sets) {
  line = [];
  for (var x of args) { f = method(s, x.length); var g = Date.prototype[s.replace('set', 'get')]; for (var t of [1709596800123, NaN, 0]) { d = new Date(t); var n = 0; do { d.setTime(t); var r = f(d, x[0], x[1], x[2], x[3]); } while (++n < 2); line.push(/UTC|Time/.test(s) ? r + (r === d.getTime() || r !== r ? '' : 'BAD') : (x.length === 1 && x[0] === 5 && t > 1 ? g.call(d) : '') + (r === d.getTime() || r !== r && d.getTime() !== d.getTime() ? '' : 'BAD')); } }
  put(s, line.join('|'), T(function () { return Date.prototype[s].call({}, 1); }), T(function () { return method(s, 1)(new Date(0), 1n); }), T(function () { return method(s, 1)(new Date(0), { valueOf: function () { throw new Error('get'); } }); }));
}
put([[], [2020], [2020, 1], [99, 0], [0, 0], [100, 0], [2020, 13, 32, 25, 61, 61, 1001], [2020, NaN], [2020, undefined], [1970, 0, 1, 0, 0, 0, 0.9], [275760, 8, 13], [275760, 8, 13, 0, 0, 0, 1], [-271821, 3, 20], [1e9], ['2020', '2'], [2020, -1, 0], [2000, 1, 29], [1900, 1, 29], [1.5, 1.5]].map(function (a) { return Date.UTC.apply(null, a); }).join('|'), method('UTC', 3)(Date, 2024, 1, 29), method('UTC', 1)(Date, 2024), T(function () { return Date.UTC(1n); }));
// Date.parse: the plain form with each field at its edges, and what is next to it.
var dates = ['2024-03-05', '0000-01-01', '0099-12-31', '9999-12-31', '2023-02-28', '2023-02-29', '2024-02-29', '2024-02-30', '2024-04-31', '2024-13-01', '2024-00-10', '2024-01-00', '2024-1-01', '+002024-01-01', '-000001-01-01', '2024', '2024-05', '202a-01-01'];
var tails = ['', 'T00:00Z', 'T23:59Z', 'T10:11:12Z', 'T10:11:12.123Z', 'T24:00:00Z', 'T24:00:01Z', 'T10:60Z', 'T10:11:60Z', 'T10:11:12.1Z', 'T10:11:12.1234567Z', 'T10:11:12.123+01:30', 'T10:11-0800', 'T10', 't10:11:12z', ' 10:11Z', 'T10:11:12.Z', 'Z'];
for (var a of dates) { var parse = method('parse', 1); put(a, tails.map(function (z) { var x = parse(Date, a + z), y = new Date(a + z).getTime(); return (/Z$|[+-]\d\d:?\d\d$/i.test(a + z) || x !== x ? x : 'local') + (Object.is(x, y) ? '' : 'BAD'); }).join('|')); }
for (a of ['2024-03-05T10:11:12', '2024-07-05T10:11', '2024-12-31T23:59:59.999', '1969-12-31T00:00:00', '0050-06-01T00:00']) { d = new Date(a); var iso = new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString(); print(a, d.getSeconds(), d.getMinutes(), a.slice(0, 4) < '1900' || iso.indexOf(a) === 0, d.getTime() === new Date(+a.slice(0, 4) < 100 ? d.getTime() : +a.slice(0, 4), +a.slice(5, 7) - 1, +a.slice(8, 10), +a.slice(11, 13), +a.slice(14, 16), +a.slice(17, 19) || 0, +a.slice(20) || 0).getTime() || +a.slice(0, 4) < 100); }
put(['Tue, 05 Mar 2024 10:11:12 GMT', 'Mar 5, 2024 UTC', '5 March 2024 10:11 GMT+0200', '2024/03/05 Z', 'x', '', '\u0416', '2024-03-05T10:11:12\u0416', '1 2 3 4', '12:00'].map(function (x) { return Date.parse(x); }).join('|'), Date.parse(), Date.parse(null), Date.parse({ toString: function () { return '2024-01-01'; } }), T(function () { return Date.parse(Symbol()); }), Date.parse(new String('2024-01-01')), Date.parse('2024-' + '01-01'));
// A conversion to a primitive: own functions, a removed @@toPrimitive, changed methods.
d = new Date(5); var to = Date.prototype[Symbol.toPrimitive]; print(d - 0, +d, d * 2, d > 4, d < 5, d <= new Date(5), d == new Date(5), typeof (d + 1), T(function () { return to.call(d, 'number'); }), T(function () { return to.call(d, 'x'); }), T(function () { return to.call(5, 'number'); }), T(function () { return typeof to.call(d, 'default'); }), T(function () { return typeof to.call(d, 'string'); }));
d.valueOf = function () { return 77; }; print(d - 0, d + '' === String(d), +d); delete d.valueOf; d.toString = function () { return 'own'; }; print(d + 1, `${d}`, d - 0); delete d.toString; Object.defineProperty(d, Symbol.toPrimitive, { value: function (h) { return h; }, configurable: true }); print(d + '', `${d}`, d - 0); delete d[Symbol.toPrimitive];
var valueOf = Date.prototype.valueOf; Date.prototype.valueOf = function () { return 6; }; print(d - 0, +d, d < 6); Date.prototype.valueOf = valueOf; print(d - 0); delete Date.prototype[Symbol.toPrimitive]; print(d + 1, d - 1); Object.defineProperty(Date.prototype, Symbol.toPrimitive, { value: to, configurable: true }); print(typeof (d + 1), d - 1);
class D extends Date { getUTCDate() { return 'sub'; } } d = new D(5); print(d.getUTCDate(), d.getUTCDay(), d - 0, d instanceof D, Date.prototype.getUTCDate.call(d)); var n1 = Date.now(), n2 = method('now', 0)(Date), n3 = new Date().getTime(); print(n1 <= n2, n2 <= n3, Number.isInteger(n2), n3 - n1 < 60000);
