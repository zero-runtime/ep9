// A property named searchParams or searchParamsModified on Object.prototype does not change a URL.
// node keeps the URLSearchParams link of a URL in private fields; R39 ticket A-2 (S-MIN) moves it
// to the URL's state, so a write of either name there must not reach Object.prototype (a
// read-only property, a setter, a getter). The other writes of a new state reach it, as in node.
'use strict';
const P = Object.prototype;
const t = (label, f) => {
  try { print(label, f()); } catch (e) { print(label, `${e.constructor.name}: ${e.message}`); }
};
const all = (u) => [u.href, u.search, String(u), JSON.stringify(u), u.searchParams.get('x'), u.searchParams.size].join(' ');

Object.defineProperty(P, 'searchParams', { value: null, writable: false, configurable: true });
t('read-only searchParams: new', () => all(new URL('http://a/?x=1#h')));
t('read-only searchParams: no search', () => all(new URL('http://a/p')));
t('read-only searchParams: parse', () => `${URL.parse('http://a/?x=2')?.href} ${URL.parse('bad')}`);
t('read-only searchParams: subclass', () => all(new (class extends URL {})('http://a/?x=3')));
delete P.searchParams;

Object.defineProperty(P, 'searchParamsModified', { get() { return true; }, set(v) {}, configurable: true });
t('accessor searchParamsModified', () => all(new URL('http://a/?x=4#h')));
t('accessor searchParamsModified: parse', () => `${URL.parse('http://a/?x=5')?.href} ${URL.parse('bad')}`);
delete P.searchParamsModified;

let calls = 0;
Object.defineProperty(P, 'searchParams', { set(v) { calls++; }, configurable: true });
t('setter searchParams', () => `${all(new URL('http://a/?x=6'))} setter calls ${calls}`);
delete P.searchParams;

const fake = { size: 1, get() { return 'fake'; }, toString() { return 'x=fake'; } };
Object.defineProperty(P, 'searchParams', { get() { return fake; }, set(v) { calls++; }, configurable: true });
t('getter searchParams', () => {
  const u = new URL('http://a/?x=7');
  const sp = u.searchParams;
  sp.set('x', '8');
  return `${sp === fake} ${sp === u.searchParams} ${u.href} setter calls ${calls}`;
});
delete P.searchParams;

const seen = [];
Object.defineProperty(P, 'protocol_end', { set(v) { seen.push(typeof v); }, configurable: true });
new URL('http://a/?x=9');
delete P.protocol_end;
print('a write of node\'s state still reaches Object.prototype:', seen.join(',') || '-');
