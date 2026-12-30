// More keys in turn than a kept list has places, and the inputs that leave a short way after its first test.
function T(f) { try { return f(); } catch (e) { return e.name; } }
function show(a) {
  if (Array.isArray(a)) { var r = []; for (var i = 0; i < a.length; i++) r.push(i in a ? show(a[i]) : '_'); return '[' + r.join() + ']'; }
  return typeof a === 'string' ? '"' + a + '"' : Object.is(a, -0) ? '-0' : typeof a === 'bigint' ? a + 'n' : String(a);
}
var lists = ['keys', 'values', 'entries', 'getOwnPropertyNames', 'getOwnPropertySymbols'];
// The lists of an Array: a store that is shorter than `length`, holes, no store, more than a short list.
var sym = Symbol('s'), long = function (a, n) { a.length = n; return a; };
var arrays = {
  dense: [1, 2, 3], short: long([1, 2, 3], 1000), far: long([1, , 3], 20000000), none: new Array(10000000), empty: [], holes: [, 1, , 2, ,], doubles: long([0.5, , 1.5], 70),
  texts: long(['a', 'b'], 3), cut: long([1, 2, 3, 4], 2), named: Object.assign([1, 2], { x: 1 }), marked: Object.assign([1, 2], { [sym]: 1 }), frozen: Object.freeze([1, 2]),
  sub: long(new (class extends Array { })(1, 2, 3), 9), sparse: (function () { var a = [1]; a[9000000] = 2; return a; })(), pops: (function () { var a = [1, 2, 3, 4, 5]; a.pop(); a.shift(); return a; })(),
};
for (var name in arrays) for (var list of lists) print(name, list, show(Object[list](arrays[name])), Object[list](arrays[name]).length, T(function () { return show(Object[list].apply(null, [arrays[name]])); }).length);
var many = long(Array.from({ length: 100 }, function (_, i) { return i * 3; }), 300); for (var list of lists) print('many', list, show(Object[list](many)).length, Object[list](many).length);
many[250] = 'x'; delete many[7]; for (var list of lists) print('many', list, show(Object[list](many)).length, Object[list](many).length);
// 70 shapes in turn, and 150: each list for each of them, 3 times.
function shaped(n) {
  return Array.from({ length: n }, function (_, i) {
    var o = {}; for (var k = 0; k < i % 7; k++) o['k' + (i * 5 + k)] = i + k;
    if (i % 5 === 1) Object.defineProperty(o, 'hidden', { value: i });
    if (i % 5 === 2) o[sym] = i;
    if (i % 5 === 3) Object.defineProperty(o, 'got' + i, { get: function () { return 'g' + i; }, enumerable: true });
    if (i % 5 === 4) o[i] = 'index';
    return o;
  });
}
for (var n of [70, 150]) for (var list of lists) {
  var all = shaped(n), h = 0, rounds = [];
  for (var r = 0; r < 3; r++) { for (var o of all) for (var c of show(Object[list](o))) h = (h * 31 + c.charCodeAt(0)) | 0; rounds.push(h); }
  print('shapes', n, list, rounds.join());
}
for (var n of [9, 90]) { var h = 0; for (var r = 0; r < 3; r++) for (var o of shaped(n)) for (var to of [{}, { k5: 1, b: 2 }]) for (var c of show(Object.entries(Object.assign(to, o)))) h = (h * 31 + c.charCodeAt(0)) | 0; print('assign', n, h); }
// A Set without the elements of a small one, and of one that is as large.
var numbers = function (n, f) { return new Set(Array.from({ length: n }, function (_, i) { return f(i); })); };
var gaps = numbers(200, function (i) { return i; }); for (var i = 0; i < 200; i += 3) gaps.delete(i); gaps.add(0);
var firsts = { ints: numbers(100, function (i) { return i; }), texts: numbers(100, function (i) { return 't' + i; }), gaps: gaps, few: new Set([1, 2]), none: new Set(), mixed: new Set([1, '1', 1n, NaN, -0, null, undefined, true]) };
var seconds = [[], [0], [5, 200, 7], ['t3', 't99', 't100'], [99, 98, 97, 0], [NaN, 0, 1n, '1'], Array.from({ length: 25 }, function (_, i) { return 4 * i; }), Array.from({ length: 26 }, function (_, i) { return 4 * i; }), Array.from({ length: 101 }, function (_, i) { return 't' + i; })];
for (var name in firsts) for (var k = 0; k < seconds.length; k++) for (var op of ['difference', 'symmetricDifference', 'union', 'intersection']) {
  var a = new Set(firsts[name]), b = new Set(seconds[k]), r = a[op](b), t = show([...r]); r.add('new'); r.delete([...r][0]);
  print(op, name, k, t.length > 60 ? t.slice(0, 25) + '..' + t.length + t.slice(-30) : t, r.size, show([...r].slice(-2)), a.size, b.size);
}
var same = firsts.ints; print(same.difference(same).size, same.symmetricDifference(same).size, same.difference(firsts.texts).size);
// Texts to numbers.
var digits = ['12px', '1.2.3', '2024-01-01', 'abc', '0xff', '0XFf', '0x10', '-0x10', '0b101', '0o17', '0b12', '0x', '1 2', '1\t', '\n1', '5e', '5e+', '5.e1', '.', '-.5', '+-5', '1_000', 'Infinity', '-Infinity', 'Infinit', 'inf', 'NaN', '1e400', '-1e400',
  '1e-400', '-0', '-', '', ' ', '00012.50', '12345678901234567890', '123456789012345678901234567890', '0.1234567890123456789012345678901', '0000000000000000000000000000001', '1.7976931348623159e308', '2.4703282292062328e-324', '9007199254740993', '\xa05', '5\xa0', '1\u2028', '\u0661', 'z', 'ZZ9', '1012', '7f', '-7F.5', '999999999999999', '1000000000000000', '\xe15', '5\xe1', '@5', '[5', '`5', '{5'];
for (var t of digits) for (var f of [String, function (s) { return ('~' + s).slice(1); }]) print(JSON.stringify(t), [Number, parseFloat, function (s) { return +s; }].map(function (g) { return show(g(f(t))); }).join(), [undefined, 0, 2, 8, 10, 16, 36, 1, 37, '16', 16.9, 4294967312].map(function (r) { return show(parseInt(f(t), r)); }).join());
print([12, 12.5, -0, 1e21, 255].map(function (x) { return [0, 10, 16, 36, 2].map(function (r) { return show(parseInt(x, r)); }).join(); }).join(' '));
// Numbers to texts in a radix, on both sides of 2^53 and 2^112.
for (var x of [2 ** 53, 2 ** 53 + 2, 1e21, 2 ** 111 * 1.5, 2 ** 112, 1e40, 1.5e300, -1e21, 2 ** -60, 2 ** -61, 123.456]) print([2, 3, 7, 16, 36].map(function (r) { var t = x.toString(r); return t.length > 40 ? t.slice(0, 20) + '..' + t.length + t.slice(-9) : t; }).join(' '));
print([[1e300, 3], [1e300, 7], [1e17, 3.7], [-1e300, 3], [5.5, 3], [2 ** 1000, 2 ** 10], [1.7e308, 5e-324], [9, 3]].map(function (p) { return show(p[0] % p[1]); }).join());
// The arguments of slice, substring and substr as Numbers that are no int32.
var odd = [1.5, NaN, -1.5, Infinity, -Infinity, 1e300, -1e300, -0, 0.99, 4294967297, 2 ** 53, undefined, null, '2', true];
for (var m of ['slice', 'substring', 'substr']) for (var s of ['the quick brown fox', 'w\u4e16x', '']) print(m, odd.map(function (a) { return odd.map(function (b) { return s[m](a, b).length + s[m](a).slice(0, 1); }).join(); }).join('|').replace(/(\d+),/g, '$1 ').length, odd.map(function (a) { return show(s[m](a, 3.7)); }).join());
// The search of a text and of a BigInt in each kind of store.
var rope = 'a longer text that is made of ' + ['two', 'parts'].join(' '), two = 'w\u4e16', parts = function (t) { return (t + '!').slice(0, -1); };
var stores = { objects: [{}, [], rope, {}, two, sym, null, undefined, rope, 5, 0.5, true, 7n], holes: [, 'x', , rope, , two, , ''], texts: ['k1', 'k2', rope, two, 'k1', '', 'K1'], ints: [1, 2, 3], doubles: [0.5, 1.5], big: [1n, 2n ** 70n, 7n, 2n ** 70n, -7n] };
for (var name in stores) for (var q of ['k1', parts('k1'), rope, parts(rope), two, parts(two), '', 'none', 7n, -7n, 2n ** 70n, 8n]) print(name, show(q).slice(0, 12), ['includes', 'indexOf', 'lastIndexOf'].map(function (m) { return [stores[name][m](q), stores[name][m](q, 3), stores[name][m](q, -2)].join(); }).join(' '));
Array.prototype[2] = rope; print([, , , 1].indexOf(rope), [, , , 1].lastIndexOf(parts(rope)), [{}, , , 1].includes(rope)); delete Array.prototype[2];
// `set` of a typed array: BigInts, texts, a value in the middle that throws or changes the Array.
for (var C of [BigInt64Array, BigUint64Array, Float64Array, Uint8Array, Int32Array, Uint8ClampedArray, Float32Array]) for (var from of [[1n, -2n, 2n ** 64n + 5n], [1, 2, 3], ['1', '2', '3'], [1, '2', 3], [1n, true, '7'], [1, 2n, 3], [1n, 2, 3n], [1, , 3], [0.5, NaN, -1.5], [null, undefined, {}], { length: 2, 0: 5, 1: '6' }]) {
  var u = new C(5); print(C.name, T(function () { u.set(from, 1); return 'done'; }), show([...u]), T(function () { return show([...new C(from)]); }), T(function () { return show([...C.from(from)]); }));
}
var list = [1, 2, { valueOf: function () { list[3] = 'x'; list.length = 5; return 9; } }, 4, 5, 6], u = new Float64Array(6); u.set(list); print(show([...u]), list.length);
// `source`, plain and with something to escape.
for (var r of [/ab+c/, /a\/b/, /[/]x/, new RegExp('a/b'), new RegExp('\n'), new RegExp('\\\n\r'), new RegExp('\u2028[/\u2029]/'), new RegExp(''), new RegExp('w\u4e16/'), new RegExp('[[x]y]/', 'v'), new RegExp(rope + '/')]) print(r.source, show([r.source, r.source].join()), String(r));
print(RegExp.prototype.source, T(function () { return Object.getOwnPropertyDescriptor(RegExp.prototype, 'source').get.call({}); }));
