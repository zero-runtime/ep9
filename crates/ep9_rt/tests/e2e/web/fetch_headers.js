// Headers (R40 W2-1): the constructor forms; get, set, append, delete, has; the joined values
// (", ", and "; " for cookie); the sorted iteration; set-cookie; getSetCookie; entries, keys,
// values and forEach; an iterator while the list changes.
const show = (v) => JSON.stringify(v);
const all = (h) => show([...h]);
// The constructor forms.
print('empty', all(new Headers()), all(new Headers(undefined)));
const pairs = [['b', '1'], ['a', '2'], ['B', '3'], ['set-cookie', 'x'], ['set-cookie', 'y']];
print('pairs', all(new Headers(pairs)));
print('record', all(new Headers({ 'X-B': 'v', a: ' w ', 'Content-Type': 'text/html' })));
const src = new Headers(pairs);
const copy = new Headers(src);
copy.append('c', '9');
print('copy', all(copy), all(src));
print('from map', all(new Headers(new Map([['k', 'v'], ['K', 'w']]))));
function* gen() {
  yield ['g', '1'];
  yield new Set(['h', '2']);
}
print('from generator', all(new Headers(gen())));
print('from array-likes', all(new Headers([{ 0: 'q', 1: 'r', length: 2, [Symbol.iterator]: Array.prototype[Symbol.iterator] }])));
print('values made strings', all(new Headers([[1, 2], [true, null]])), all(new Headers({ n: 5, u: undefined })));
// A Headers whose entries method was replaced is read as a sequence.
const odd = new Headers({ a: '1' });
odd[Symbol.iterator] = function* () { yield ['z', '26']; };
print('own iterator', all(new Headers(odd)));
// get, has, set, append, delete.
const h = new Headers();
h.append('Accept', 'text/html');
h.append('accept', 'application/json');
h.append('Cookie', 'a=1');
h.append('cookie', 'b=2');
h.append('X-Empty', '');
h.append('X-Pad', ' \t pad \r\n');
print('get', show(h.get('ACCEPT')), show(h.get('cookie')), show(h.get('x-empty')), show(h.get('x-pad')), show(h.get('none')));
print('has', h.has('Accept'), h.has('x-empty'), h.has('none'));
h.set('Accept', 'one');
print('set', show(h.get('accept')), all(h));
h.delete('COOKIE');
h.delete('none');
print('delete', all(h));
h.set('New', 'v');
print('set new', all(h));
print('value kept', show(new Headers({ a: 'é' }).get('a')), show(new Headers({ a: 'a b\tc' }).get('a')));
// set-cookie: never joined in iteration; getSetCookie gives a new array each time.
const c = new Headers();
c.append('Set-Cookie', 'a=1');
c.append('X', '1');
c.append('set-cookie', 'b=2');
c.append('Set-Cookie', 'c=3');
print('set-cookie get', show(c.get('set-cookie')));
print('set-cookie iteration', all(c));
const sc = c.getSetCookie();
sc.push('extra');
print('getSetCookie', show(c.getSetCookie()), show(new Headers().getSetCookie()));
c.set('set-cookie', 'only');
print('set-cookie set', all(c), show(c.getSetCookie()));
c.delete('set-cookie');
print('set-cookie delete', all(c), show(c.getSetCookie()));
const one = new Headers([['set-cookie', 'solo'], ['a', '1']]);
print('one set-cookie', all(one));
// keys, values, entries, forEach.
const s = new Headers({ c: '3', a: '1', b: '2' });
print('keys', show([...s.keys()]), 'values', show([...s.values()]), 'entries', show([...s.entries()]));
const seen = [];
s.forEach(function (value, key, target) {
  seen.push([value, key, target === s, this === globalThis]);
});
print('forEach', show(seen));
const ctx = { tag: 'ctx' };
s.forEach(function () { seen.push(this.tag); }, ctx);
print('forEach thisArg', show(seen[seen.length - 1]));
// An iterator reads the list again at each step.
const live = new Headers({ b: '2', d: '4' });
const it = live.keys();
print('step', show(it.next()));
live.append('a', '1');
print('step after append', show(it.next()));
live.delete('d');
print('step after delete', show(it.next()), show(it.next()));
const order = [];
const f = new Headers({ a: '1', c: '3' });
f.forEach((v, k) => {
  order.push(k);
  if (k === 'a') f.append('b', '2');
});
print('forEach sees a change', show(order));
// Names: lower case; a sort by code unit; many names.
const many = new Headers();
for (const n of ['Zeta', 'alpha', 'X-1', 'x-0', '_u', '~t', '9n', '!b']) many.append(n, n);
print('sorted', show([...many.keys()]));
let big = new Headers();
for (let i = 0; i < 40; i++) big.append(`h${(i * 7) % 40}`, String(i));
print('40 sorted', [...big.keys()].join(','));
print('40 get', big.get('h0'), big.get('h39'));
