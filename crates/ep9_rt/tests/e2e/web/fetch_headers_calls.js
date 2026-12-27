// stress-every: 5
// Each method of Headers with arguments and receivers of many kinds; frozen and changed objects,
// subclasses, live iterators, a long list.
const show = (v) => (v && typeof v === 'object' ? Object.prototype.toString.call(v) : JSON.stringify(v));
const t = (name, f) => {
  try { print(name, 'ok', show(f())); } catch (e) { print(name, e.name, '|', e.message, '|', e.code, e.constructor === TypeError); }
};
const H = (h) => JSON.stringify([...h]);
const conv = (name, v) => ({ toString() { print('  toString', name); return v; } });
const long = 'X'.repeat(300);
const calls = [
  ['append'], ['append', 'a'], ['append', 'a', 'b', 'c'], ['append', Symbol('x'), 'b'], ['append', 'a', Symbol('y')],
  ['append', 'a b', 'c'], ['append', 'a b', '\u0100'], ['append', '\u0100', 'a'], ['append', 'a', 'x\0'], ['append', 'a', '  z  '],
  ['append', conv('name', 'N'), conv('value', 'V')], ['set'], ['set', 'a'], ['set', 'A', '9'], ['set', 'new', '1'], ['set', 'bad name', '1'],
  ['get'], ['get', 'a'], ['get', 'A'], ['get', ''], ['get', 'a b'], ['get', '\u0100'], ['get', Symbol('q')], ['get', null], ['get', 1],
  ['has'], ['has', 'a'], ['has', 'zz'], ['has', ' '], ['delete'], ['delete', 'a'], ['delete', 'zz'], ['delete', 'a b'],
  ['getSetCookie'], ['getSetCookie', 1], ['forEach'], ['forEach', 1], ['forEach', null], ['keys', 1],
  ['get', long], ['append', long, 'long'], ['get', long.toLowerCase()], ['get', '\u00e9'], ['has', 'constructor'],
  ['get', '__proto__'], ['set', '__proto__', 'p'], ['get', '__PROTO__'],
];
const h = new Headers([['a', '1'], ['b', '2'], ['a', '3'], ['set-cookie', 'q=1'], ['set-cookie', 'q=2']]);
for (const [name, ...args] of calls) {
  const text = (x) => (typeof x === 'object' && x ? 'object' : String(x).slice(0, 12).replace('\0', 'NUL'));
  t(`${name}(${args.map(text)})`, () => h[name](...args));
}
print(H(h).replaceAll(long.toLowerCase(), 'long'));
for (const name of ['append', 'delete', 'get', 'has', 'set', 'getSetCookie', 'keys', 'values', 'entries', 'forEach']) {
  for (const self of [undefined, {}, Headers.prototype, new Response()]) t(`${name}, wrong this`, () => Headers.prototype[name].call(self, 'a', 'b'));
}
t('forEach', () => {
  const h = new Headers({ b: '1', a: '2' });
  h.forEach(function (...a) { print('  ', this === globalThis, a.length, a[0], a[1], a[2] === h); });
  h.forEach(function () { 'use strict'; print('  ', this); }, 5);
  h.forEach((v, k) => { h.append(`c${k.length}${k}`, v); if (k.length > 4) throw new Error('stop'); });
});
t('forEach, globalThis replaced', () => {
  const g = globalThis;
  const d = Object.getOwnPropertyDescriptor(g, 'globalThis');
  g.globalThis = { fake: 1 };
  try { new Headers({ a: '1' }).forEach(function () { print('  ', Object.keys(this)); }); } finally { Object.defineProperty(g, 'globalThis', d); }
});
t('a live iterator', () => {
  const h = new Headers({ b: '1', d: '2' });
  const it = h.entries();
  const out = [it.next().value];
  h.append('c', 'x');
  out.push(it.next().value);
  h.delete('b');
  out.push(it.next());
  h.append('zz', '1');
  out.push(it.next(), it.next());
  return JSON.stringify(out);
});
t('next, wrong this', () => new Headers().keys().next.call({}));
t('next, a Headers', () => new Headers().keys().next.call(new Headers()));
t('next of another iterator', () => new Headers().keys().next.call(new Headers({ a: '1' }).entries()).value.join());
t('frozen', () => { const h = Object.freeze(new Headers({ a: '1' })); h.append('b', '2'); h.set('a', '3'); h.delete('b'); return H(h); });
t('sealed', () => { const h = Object.seal(new Headers({ a: '1' })); h.append('b', '2'); return H(h) + h.get('b'); });
t('more properties', () => {
  const h = new Headers({ a: '1' });
  for (let i = 0; i < 40; i++) h[`p${i}`] = i;
  h.append('b', '2');
  delete h.p3;
  h.append('c', '3');
  return H(h) + h.get('b') + Object.keys(h).length;
});
class Sub extends Headers {
  #own = 5;
  extra = 'e';
  constructor(init) { super(init); this.append('sub', '1'); }
  get(name) { return `sub ${super.get(name)}`; }
  own() { return this.#own; }
}
t('subclass', () => {
  const h = new Sub({ a: '1' });
  h.set('b', '2');
  return [H(h), h.get('a'), h.own(), h.extra, Object.keys(h), h instanceof Headers, Object.getPrototypeOf(h) === Sub.prototype, H(new Headers(h))].join(' ');
});
t('subclass, more properties', () => {
  const h = new Sub({ a: '1' });
  const r = new (class extends Response { x = 1; })('text', { status: 201 });
  for (let i = 0; i < 300; i++) { h[`p${i}`] = i; r[`p${i}`] = i; }
  for (let i = 0; i < 300; i += 3) { delete h[`p${i}`]; delete r[`p${i}`]; }
  h.append('b', '2');
  r.headers.set('c', '3');
  return [H(h), h.own(), r.status, r.ok, r.bodyUsed, H(r.headers), H(new Response(null, r).headers), Object.keys(h).length].join(' ');
});
t('subclass, frozen', () => { const h = Object.freeze(new Sub({ a: '1' })); h.set('b', '2'); return H(h) + h.own(); });
t('subclass of a subclass', () => { class Deep extends Sub { constructor() { super({ z: '1' }); } } const h = new Deep(); return H(h) + h.own(); });
t('new target', () => {
  function F() {}
  return Object.getPrototypeOf(Reflect.construct(Headers, [{ a: '1' }], F)) === F.prototype;
});
t('new target with no prototype', () => {
  const F = new Proxy(function () {}, { get(o, k) { print('  get', k); return k === 'prototype' ? 5 : o[k]; } });
  return Object.getPrototypeOf(Reflect.construct(Headers, [], F)) === Headers.prototype;
});
// The conversion of a name or a value changes the list of the same Headers (its own list, or one that a
// second Headers has too).
for (const shared of [false, true]) {
  for (const [name, at] of [['get', 0], ['has', 0], ['delete', 0], ['set', 0], ['set', 1], ['append', 0], ['append', 1]]) {
    t(`${name}, argument ${at} changes the list, shared ${shared}`, () => {
      const h = new Headers({ a: '1', c: '3' });
      const other = shared ? new Headers(h) : undefined;
      const change = { toString() { h.append('b', '2'); h.delete('a'); h.set('c', '4'); return 'b'; } };
      const args = ['b', 'x'];
      args[at] = change;
      const r = h[name](...args);
      return [r, H(h), other && H(other)].join(' ');
    });
  }
}
t('a long list', () => {
  const h = new Headers();
  for (let i = 0; i < 300; i++) h.append(`n${i % 97}`, String(i));
  const keys = [...h.keys()];
  return [keys.length, h.get('n5'), keys.slice(0, 12)].join(' ');
});
