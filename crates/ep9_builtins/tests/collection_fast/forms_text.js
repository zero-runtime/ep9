// The String methods as a program calls them, on one-byte and two-byte texts, on ropes and slices and on other
// receivers; the URI functions, the case mappings, texts and numbers, and toLocaleString.
function put() {
  var s = Array.prototype.join.call(arguments, ' '), h = 0;
  for (var i = 160; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(escape(s.length > 180 ? s.slice(0, 160) + ' ..' + s.length + ':' + h : s));
}
function show(a) { return typeof a === 'string' ? '"' + a + '"' : Array.isArray(a) ? '[' + a.map(show) + ']' : Object.is(a, -0) ? '-0' : typeof a === 'bigint' ? a + 'n' : String(a); }
function method(name, n) { return new Function('o', 'a', 'b', 'c', 'return o.' + name + '(' + ['a', 'b', 'c'].slice(0, n) + ')'); }
var long = 'lorem ipsum dolor sit amet, consectetur ', rope = function (s) { var r = ''; for (var i = 0; i < 5; i++) r += s; return r; };
var texts = {
  empty: '', one: 'a', two: 'ab', words: 'a b  a b', spaces: ' \t\n x \u00a0\ufeff ', latin: '\u00c4\u00df\u00ff\u00b5 \u00e9', cyrillic: '\u0416\u0443\u043a \u0434\u043e\u043c', pair: 'x\ud83d\ude00y\ud83d', alone: '\ude00\ud83d', long: long, wide: long + '\u4e2d', slice: (long + long).slice(3, 60), number: ' 42.5 ', hex: '0x1F', upper: 'STRASSE \u1e9e \u03a3', sigma: '\u039f\u0394\u039f\u03a3 \u03a3', dollar: '$1$&$$'
};
for (var i = 0; i < 2; i++) texts['rope' + i] = rope(i ? 'ab\u0416' : 'ab ');
var receivers = { text: null, wrapped: null, array: [1, 'b'], number: 12.5, bool: true, object: { toString: function () { return 'obj'; } }, sym: Symbol('x'), nil: null, undef: undefined, big: 12n };
var one = [[], [0], [1], [2], [-1], [99], [1.5], ['1'], [NaN], [Infinity], [undefined], [null], [true], [{ valueOf: function () { return 1; } }]];
var both = [[0, 1], [1, 0], [2, 99], [-3, -1], [1, undefined], ['1', 2.9], [NaN, 1]];
var search = [['a'], ['b'], ['ab'], [''], [' '], ['zz'], ['a', 1], ['a', -1], ['a', 99], ['b', 1.5], ['', 99], [undefined], [null], [42], ['\u0416'], ['\ude00'], ['\ud83d'], ['a', undefined], ['t', NaN]];
var groups = {
  at: one, charAt: one, charCodeAt: one, codePointAt: one, slice: one.concat(both), substring: one.concat(both), substr: one.concat(both), indexOf: search, lastIndexOf: search, includes: search, startsWith: search, endsWith: search,
  split: [[], [''], [' '], ['a'], ['b', 1], ['', 2], ['', 0], [undefined], [undefined, 0], ['a', -1], [null], ['zz'], ['ab']], replace: [['a', 'X'], ['b', ''], ['', '-'], ['a', '$&$&'], ['a', "$'$`$$"], ['zz', 'q'], ['a', '\u0416'], ['a'], ['b', function (m, at, s) { return at + m + s.length; }], ['a', null]], replaceAll: [['a', 'X'], ['b', ''], ['', '-'], ['a', '$&$&'], [' ', '\u0416'], ['b', function (m, at) { return at + m; }]],
  concat: [[], ['x'], [1, null], ['\u0416', 'y', 2]], repeat: [[], [0], [1], [3], [2.9], [-1], [Infinity], ['2']], padStart: [[], [5], [12, 'ab'], [12, ''], [9, '\u0416'], [3, undefined]], padEnd: [[], [5], [12, 'ab'], [12, ''], [9, '\u0416']],
  toLowerCase: [[]], toUpperCase: [[]], toLocaleLowerCase: [[], ['tr'], ['lt'], [undefined]], toLocaleUpperCase: [[], ['tr'], ['el']], trim: [[]], trimStart: [[]], trimEnd: [[]], normalize: [[], ['NFD'], ['NFKC'], ['x']], localeCompare: [['a'], ['B'], ['\u00e4'], [''], ['\u0416'], ['lorem']],
  toString: [[]], valueOf: [[]], isWellFormed: [[]], toWellFormed: [[]], anchor: [[], ['q"q']], big: [[]], link: [['u']], search: [['a'], [/b/], ['zz']], match: [['a'], [/b/g], ['zz']]
};
for (var name in groups) for (var kind of ['texts', 'receivers']) {
  var line = [];
  for (var p in kind === 'texts' ? texts : receivers) for (var a of groups[name]) {
    if (p === 'text' || p === 'wrapped' || /ocale/.test(name) && a.length === 0 && p === 'sigma') continue;
    var o = kind === 'texts' ? texts[p] : receivers[p], f = kind === 'texts' ? method(name, a.length) : new Function('o', 'a', 'b', 'c', 'return String.prototype.' + name + '.call(o' + ',a,b,c'.slice(0, 2 * a.length) + ')'), n = 0, r;
    do r = T(function () { return show(f(o, a[0], a[1], a[2])); }); while (++n < 3);
    line.push(r);
    if (kind === 'receivers' && a === groups[name][3]) break;
  }
  put(name, kind, line.join('|'));
}
for (var t in texts) { var s = texts[t]; put(t, show([...s]), show(Array.from(s)), s.length, show(s[0]), show(s[1]), show(s['length']), show(s[-1]), show(s[1e10]), 0 in s.split(''), Number(s), +s, parseInt(s), parseFloat(s), s < 'b', s > '\u0416', s == 42.5, s + 1, s + null, s + 1.5, `${s}${s}`, String(s) === s, Object(s) == s); }
// (the elements of a kept split are new for each call)
for (var n = 0; n < 4; n++) { var parts = 'a-b-c-d-e-f-g-h-i-j-k-l-m-n-o-p-q-r-s'.split('-'); parts.push(n); parts[0] = n; put(parts, 'lorem ipsum'.split('').reverse().join('')); }
// Iteration with a changed step, and a done iterator.
var it = 'ab'[Symbol.iterator](), step = Object.getPrototypeOf(it); print(JSON.stringify([it.next(), it.next(), it.next(), it.next()]), T(function () { return step.next.call([][Symbol.iterator]()); }), T(function () { return step.next.call('ab'); }));
// fromCharCode, fromCodePoint, raw.
var of = String.fromCharCode, list = [[], [65], [65, 66], [65, 66, 67], [0x416, 65], [65, 0x416, 66], [65536 + 65], [-1], [65.9, '66', null], [NaN, Infinity], [255, 256], [0, 0, 0], [{ valueOf: function () { return 88; } }, 89]];
put(list.map(function (a) { return show(of.apply(null, a)) + of.apply(String, a).length; }).join('|'), of(97, 98, 99), of(97), of(), of(97, 98), of(1e10, 2 ** 53, -65), T(function () { return of(65, 1n); }), T(function () { return of(65, Symbol()); }));
var forty = []; for (i = 0; i < 40; i++) forty.push(60 + i); put(of.apply(null, forty), of.apply(null, forty.concat(0x416)), of(...forty.slice(0, 32)), of(...forty.slice(0, 33)));
put([[], [65], [0x1F600], [65, 0x1F600, 66], [0x10FFFF]].map(function (a) { return show(String.fromCodePoint.apply(null, a)); }).join('|'), T(function () { return String.fromCodePoint(0x110000); }), T(function () { return String.fromCodePoint(1.5); }), T(function () { return String.fromCodePoint(-1); }), String.raw`a\n${1}b`, String.raw({ raw: 'xyz' }, 1, 2, 3));
// The URI functions, for each unit below U+0100 and around the edges of UTF-8.
var units = []; for (i = 0; i < 256; i++) units.push(of(i)); units = units.join('');
var uri = [units, '', 'plain', 'a b&c=d/e?f#g', '\u0416 \u4e2d \ud83d\ude00', '\ud83d', 'x\ude00', '\u07ff\u0800\uffff', rope('a b'), rope('\u00e9 ')];
for (var f of [encodeURI, encodeURIComponent, escape]) { put(f.name, uri.map(function (s) { return T(function () { return f(s); }); }).join('|'), f(), f(null), f(5.5), f(true), T(function () { return f(Symbol()); })); }
var coded = ['%41', '%e9', '%C3%A9', '%c3%a9%20', '%', '%4', '%zz', '%F0%9F%98%80', '%F0%9F%98', '%C0%80', '%ED%A0%80', '%u0416', '%u041', '%uD83D%uDE00', 'a%2Fb%3Fc%23d%26', '%25%32%35', '+', '%00', '%7f%80', '%E4%B8%AD', '\u0416%41', rope('%41b'), '%ff'];
for (f of [decodeURI, decodeURIComponent, unescape]) put(f.name, coded.map(function (s) { return T(function () { return f(s); }); }).join('|'), f(encodeURI(units.slice(0, 128))), f(), f(null));
put(unescape(escape(units)) === units, decodeURIComponent(encodeURIComponent(units)) === units, decodeURI(encodeURI(units)) === units);
// The case of each letter below U+0600, alone and in a word.
for (var name of ['toLowerCase', 'toUpperCase']) { var line = ''; for (i = 0; i < 0x600; i++) line += of(i)[name]() + (i % 97 === 5 ? ('b' + of(i) + 'C')[name]() : ''); put(name, line.length, line); }
// Texts to numbers, and numbers equal to texts.
var numerals = ['0', '-0', '+5', ' 12 ', '1e3', '1E-7', '.5', '5.', '.', '-', '1_0', '0x', '0xfF', '0b101', '0o17', '-0x1', 'Infinity', '-Infinity', 'infinity', '1e1000', '-1e1000', '123456789012345678901234567890', '0.1234567890123456789', '9007199254740993', '4.35', '1 2', '1n', '\u00a07\ufeff', '\u0416', '00012', '1e', '2e+', '12px', '1'.repeat(400), '0.' + '0'.repeat(400) + '1', '5e-324', '2e-324', '1.7976931348623157e308', '1.7976931348623159e308'];
put(numerals.map(function (s) { return [Number(s), +s, s * 1, parseFloat(s), parseInt(s), parseInt(s, 16), parseInt(s, 2), s == 5, s == 12, 1000 == s, s >= 12].map(show).join(); }).join('|'));
put([10, 16, 2, 36, 37, 1, 0, undefined, null, '16', 16.9, NaN, -1].map(function (r) { return [parseInt('101', r), parseInt('0x1F', r), parseInt('zz', r), parseInt(-15.9, r), parseInt(1e21, r), parseInt(0.0000005, r)].join(); }).join('|'), parseInt(null), parseInt(), parseInt('-0') === 0 ? 1 / parseInt('-0') : '', 1 / parseInt(-0.5), 1 / parseFloat('-0'), 1 / Number('-0'), parseFloat(-0) === 0 ? 1 / parseFloat(-0) : '');
// Numbers to texts of a language.
var numbers = [0, -0, 1, -1, 12, 999, 1000, -1000, 1234.5, 1234567.891, 0.5, 0.0005, 0.00049, -0.0001, 0.9995, 999.9995, 999999.9996, 1e15, 1e20, 1e21, 1.5e300, 123456789012345680, 2 ** 53, 1e-7, 4.35, 1.0005, 1.0015, 2.0005, NaN, Infinity, -Infinity];
for (var l of [undefined, 'en', 'en-US', 'de', 'fr', 'de-CH', 'es', 'en-IN', 'pt-PT', 'ar', 'en-u-nu-thai', 'hi', 'pl', 'sv']) put(l, numbers.map(function (n) { return n.toLocaleString(l); }).join('|'), new Intl.NumberFormat(l).format(-9876543.215));
for (var o of [{ maximumFractionDigits: 0 }, { minimumFractionDigits: 2 }, { minimumFractionDigits: 2, maximumFractionDigits: 2 }, { maximumFractionDigits: 20 }, { minimumFractionDigits: 21 }, { useGrouping: false }, { useGrouping: 'min2' }, { useGrouping: 'always' }, { minimumIntegerDigits: 3 }, { signDisplay: 'always' }, { signDisplay: 'negative' }, { maximumSignificantDigits: 3 }, { roundingMode: 'floor' }, { roundingIncrement: 5, maximumFractionDigits: 2, minimumFractionDigits: 2 }, { trailingZeroDisplay: 'stripIfInteger', minimumFractionDigits: 2 }, { style: 'percent' }, { style: 'currency', currency: 'EUR' }, { notation: 'compact' }]) { var nf = new Intl.NumberFormat('en', o); put(JSON.stringify(o), numbers.map(nf.format).join('|'), nf.format('1234.5'), nf.format(12345678901234567890n), nf.format(), nf.format(null), nf.format(true)); }
put((1234.5).toLocaleString('en', { style: 'currency', currency: 'USD' }), 12345678901234567890n.toLocaleString(), [1234.5, 'x', null, 1e6].toLocaleString());
// The units of a two-byte text, one string each, and typeof of a name that comes and goes.
for (var t of ['\u0416', 'a\u0416', '\uD83D\uDE00z', '\u00e4\u0100\0', 'mixed \u4f60\u597d text \uD83D '.repeat(9), ('rope \u0416' + 'x'.repeat(20)) + '\u4e16'.repeat(20)]) {
  var parts = t.split(''), few = t.split('', 3);
  print('units', escape(few.join('|')), parts.length === t.length, parts.join('') === t, parts.every(function (c, i) { return c === t[i] && c.length === 1; }), parts.map(function (c) { return c.charCodeAt(0); }).reduce(function (a, b) { return (a * 31 + b) | 0; }));
}
function asks() { return typeof nowhereAtAll; }
function twice() { return asks() + ' ' + asks() + ' ' + asks(); }
var log = [twice()];
globalThis.nowhereAtAll = 1; log.push(twice()); delete globalThis.nowhereAtAll; log.push(twice());
Object.prototype.nowhereAtAll = 'p'; log.push(twice()); Object.prototype.nowhereAtAll = undefined; log.push(twice()); Object.prototype.nowhereAtAll = 1n; log.push(twice());
delete Object.prototype.nowhereAtAll; log.push(twice());
Object.defineProperty(globalThis, 'nowhereAtAll', { get: function () { log.push('get'); return asks; }, configurable: true }); log.push(twice()); delete globalThis.nowhereAtAll;
Object.defineProperty(Object.prototype, 'nowhereAtAll', { get: function () { return this === globalThis ? true : 0; }, configurable: true }); log.push(twice()); delete Object.prototype.nowhereAtAll;
log.push(twice()); (0, eval)('let nowhereAtAll = {}'); log.push(twice());
print('typeof', log.join('; '));
// Each length of a UTF-8 sequence, cut, too long, out of range, in short and long texts, and the units of `%u`.
var seqs = ['%C2%80', '%C3%A9', '%DF%BF', '%E0%A0%80', '%E4%BD%A0', '%ED%9F%BF', '%EE%80%80', '%EF%BF%BF', '%F0%90%80%80', '%F0%9F%98%80', '%F4%8F%BF%BF', '%c3%a9', '%C0%80', '%C1%BF', '%E0%9F%BF', '%ED%A0%80', '%F0%8F%BF%BF', '%F4%90%80%80', '%F5%80%80%80', '%F8%80%80%80%80', '%80', '%BF', '%FF', '%C3', '%C3%', '%C3%A', '%C3%41', '%C3x%A9', '%E4%BD', '%E4%BD%', '%E4%BDx', '%F0%9F%98', '%41%C3%A9%2F%3f%23', '%u0041', '%u00e9', '%u4F60', '%uD83D%uDE00', '%u00g0', '%u4F6', '%u', '%u%41', '%25u4F60', '%4', '%', '%%41', '%G1'];
for (f of [decodeURI, decodeURIComponent, unescape]) for (var around of [['', ''], ['plain ', ' text'], ['x'.repeat(300) + '%20', '%41' + 'y'.repeat(300)], ['%C3%A9', '%u0416']])
  put(f.name, around[0].length, seqs.map(function (s) { return T(function () { return escape(f(around[0] + s + around[1])); }); }).join('|'));
