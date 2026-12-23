// URLSearchParams parsing (map M4 W7 piece P4a USP): node's application/x-www-form-urlencoded
// parser (a leading '?', empty pairs, '+', %XX, a bad %), the path where node's
// decodeURIComponent throws (the bytes, then UTF-8 with one U+FFFD per maximal subpart), lone
// surrogates, and the constructor's other inputs (a sequence of pairs, a record, another
// URLSearchParams). A bad %XX next to a raw character that is not ASCII is not here: node loses
// that character, ep9 keeps it as the URL Standard does (web/url_params/tests.rs).
const j = (sp) => JSON.stringify([...sp]);
const esc = (s) => s.replace(/[^\x20-\x7e]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
const row = (input) => print(esc(JSON.stringify(input)), '->', esc(j(new URLSearchParams(input))));

print('-- plain');
for (const s of ['', '?', '??', '?a', 'a', 'a=', '=a', '=', '&', '&&a&&b=&&', 'a=b=c', 'a==b', '?a=1&?b=2',
  'a=1&a=2&a=3', ' a = b ', 'a;b=c', '#a=b', 'a=b#c', '\t\n=\r']) row(s);

print('-- plus and percent');
for (const s of ['a+b=c+d', '+=+', '%20=%2B', 'a=%41%42%43', 'a=%e2%82%ac', 'a=%E2%82%AC%F0%9F%98%80',
  '%3D=%26', 'a=%', 'a=%4', 'a=%4g', 'a=%%41', 'a=%%', 'a=%2', 'a=100%', 'k=%7e%7E', 'a=%00%7f',
  'a+%2b+b=x', 'a=%25zz']) row(s);

print('-- bad UTF-8 in %XX (decodeURIComponent throws: the bytes path)');
for (const s of ['a=%FF', 'a=%C3', 'a=%C3%28', 'a=%E2%82', 'a=%E2%82%28', 'a=%F0%9F%98', 'a=%ED%A0%80',
  'a=%F4%90%80%80', 'a=%C0%AF', 'a=%E0%80%AF', 'a=%F0%80%80%AF', 'a=%F8%88%80%80%80', 'a=%80%80',
  'a=%FE%FF', 'a=%C2%A9%FF%C2%A9', 'a=%EF%BB%BF', 'a=%F0%9F%98%80%F0%9F']) row(s);

print('-- a bad %XX and a good one (the bytes path)');
for (const s of ['a=%zz%41', 'a=%41%zz', 'a=%G0%C3%A9', 'a=x%y%41z', 'a=%C3%A9%', 'a=%C3%A9%2', 'a=%%C3%A9',
  'a=%E2%82%zz%AC']) row(s);

print('-- lone surrogates');
for (const s of ['\uD800', 'a=\uDC00', '😀=\uDE00\uD83D', 'a\uD800b=c', '%ED%A0%BD%ED%B8%80']) row(s);
print(esc(new URLSearchParams('\uD800=\uDFFF').toString()));

print('-- non-string inputs (ToString)');
for (const v of [null, false, true, 0, -0, 1.5, NaN, 1n]) {
  print(String(v), '->', j(new URLSearchParams(v)));
}
print('undefined ->', j(new URLSearchParams(undefined)), j(new URLSearchParams()));
// An object is never a string input: { [Symbol.iterator]: undefined } is a record.
print('record ->', j(new URLSearchParams(Object.defineProperty({ a: 'b', [Symbol.iterator]: undefined }, Symbol.iterator, { enumerable: false }))));

print('-- a sequence of pairs');
print(j(new URLSearchParams([])), j(new URLSearchParams([['a', 'b'], ['a', 'c']])));
print(j(new URLSearchParams([['x', 1], [2, null], [undefined, {}], ['\uD800', '\uDC00']])));
print(j(new URLSearchParams(new Set([['s', 't']]))), j(new URLSearchParams(new Map([['m', 'n'], ['o', 'p']]))));
print(j(new URLSearchParams([new Set(['p', 'q']), ['r', 's']])));
function* gen() {
  yield ['g1', 'v1'];
  yield (function* () { yield 'g2'; yield 'v2'; })();
}
print(j(new URLSearchParams(gen())));
const fn = Object.assign(() => {}, { [Symbol.iterator]: function* () { yield ['f', 'n']; } });
print(j(new URLSearchParams(fn)));

print('-- a record');
print(j(new URLSearchParams({})), j(new URLSearchParams({ a: 1, b: '2', c: undefined, d: null })));
print(j(new URLSearchParams({ 2: 'two', 1: 'one', z: 'z', a: 'a' })));
const rec = Object.create({ inherited: 1 }, {
  own: { value: 'yes', enumerable: true },
  hidden: { value: 'no', enumerable: false },
  getter: { get() { return 'got'; }, enumerable: true },
});
print(j(new URLSearchParams(rec)));
print(esc(j(new URLSearchParams({ 'a\uD800': 1, 'a�': 2, b: 3 }))));
print(esc(j(new URLSearchParams({ '�x': 1, '\uDC00x': 2, '\uD800x': 3 }))));
const fnRec = Object.assign(function () {}, { k: 'v' });
print(j(new URLSearchParams(fnRec)));
const order = [];
const prox = new Proxy({ p: 1, q: 2 }, {
  ownKeys(t) { order.push('ownKeys'); return Reflect.ownKeys(t); },
  getOwnPropertyDescriptor(t, k) { order.push(`gopd ${String(k)}`); return Reflect.getOwnPropertyDescriptor(t, k); },
  get(t, k) { order.push(`get ${String(k)}`); return Reflect.get(t, k); },
});
print(j(new URLSearchParams(prox)), order.join(', '));

print('-- another URLSearchParams (a copy)');
const src = new URLSearchParams('a=1&b=2');
const copy = new URLSearchParams(src);
src.append('c', '3');
print(j(copy), j(src), copy.toString(), src.toString());
const serialized = new URLSearchParams('x=%20y');
serialized.toString();
print(new URLSearchParams(serialized).toString());
// A patched @@iterator makes the copy go through the iterator protocol.
const odd = new URLSearchParams('o=1');
odd[Symbol.iterator] = function* () { yield ['from', 'iterator']; };
print(j(new URLSearchParams(odd)));

print('-- long inputs');
const many = Array.from({ length: 300 }, (_, i) => `k${i}=v%20${i}`).join('&');
const big = new URLSearchParams(many);
print(big.size, big.get('k0'), big.get('k299'), big.toString().length);
const long = 'x'.repeat(10000);
const lp = new URLSearchParams(`${long}=${long}%41`);
print(lp.size, [...lp.keys()][0].length, [...lp.values()][0].length, [...lp.values()][0].slice(-2));
const lb = new URLSearchParams(`a=${'%zz'.repeat(3000)}%C3%A9`);
print(lb.get('a').length, lb.get('a').slice(-4));
