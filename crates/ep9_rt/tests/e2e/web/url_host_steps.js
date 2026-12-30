// stress-every: 43
// URL and URLSearchParams: subclasses, another new.target, frozen and wide objects, util.inspect at each
// depth, changed prototypes, copies and other realms.
'use strict';
const vm = require('node:vm');
const { inspect, isDeepStrictEqual } = require('node:util');

const attempt = (what, f) => {
  try {
    const v = f();
    print(what, typeof v === 'string' ? JSON.stringify(v) : inspect(v));
  } catch (e) {
    print(what, e.name, e.code, e.message);
  }
};
const parts = ['href', 'origin', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'searchParams', 'hash'];
const all = (u) => parts.map((k) => String(u[k])).join(' ');

for (const [name, C, args] of [['URL', URL, ['http://h/?c=d']], ['text', URLSearchParams, ['c=d']], ['list', URLSearchParams, [[['c', 'd']]]], ['record', URLSearchParams, [{ c: 'd' }]], ['copy', URLSearchParams, [new URLSearchParams('c=d')]], ['none', URLSearchParams, []]]) {
  const text = C.prototype.toString;
  class Sub extends C {
    #n = 5;
    extra = 1;
    get n() { return this.#n; }
  }
  attempt(`${name} subclass`, () => { const o = new Sub(...args); return [o, o.n, Object.keys(o), String(o), o instanceof C]; });
  attempt(`${name} construct`, () => { function F() {} const o = Reflect.construct(C, args, F); return [Object.getPrototypeOf(o) === F.prototype, Reflect.ownKeys(o), text.call(o)]; });
  attempt(`${name} construct with no prototype`, () => { function F() {} F.prototype = null; return Object.getPrototypeOf(Reflect.construct(C, args, F)) === Object.prototype; });
  attempt(`${name} construct order`, () => { const seen = []; try { Reflect.construct(C, [{ toString() { seen.push('input'); return 'x'; }, [Symbol.iterator]: undefined }], new Proxy(class {}, { get(t, k) { seen.push(String(k)); return t[k]; } })); } catch (e) { seen.push(e.code); } return seen; });
  attempt(`${name} frozen`, () => { const o = Object.freeze(new C(...args)); if (C === URL) o.searchParams.append('x', 1); else o.append('x', 1); return String(o); });
  attempt(`${name} wide`, () => { const o = Object.assign(new C(...args), { a: 1, b: 2 }); if (C === URL) o.hash = 'h'; else o.set('c', 'e'); return [String(o), Object.keys(o), JSON.stringify(o), { ...o }]; });
  attempt(`${name} no prototype`, () => text.call(Object.setPrototypeOf(new C(...args), null)));
  attempt(`${name} clone`, () => structuredClone(new C(...args)));
}
class Over extends URL {
  get href() { return 'mine'; }
  get host() { return 'other'; }
  toString() { return 'over'; }
}
const over = new Over('http://h:1/p?q#f');
print(all(over), String(over), JSON.stringify(over));

for (const depth of [-1, 0, 1, 2, null]) {
  for (const o of [new URL('http://u:p@h:81/p?q=1&r#f'), new URL('mailto:x'), new URLSearchParams('a=1&b=%20'), new URLSearchParams(), new URLSearchParams('a=1&b=2').entries(), new URLSearchParams('a=1&b=2').values()]) {
    print(depth, inspect(o, { depth }), inspect({ v: { o } }, { depth }), inspect(o, { depth, colors: true, breakLength: 20 }));
  }
}

// What a getter gives and what a change does after a member of the prototype was changed.
const patched = (o, key, d, f) => {
  const old = Object.getOwnPropertyDescriptor(o, key);
  Object.defineProperty(o, key, { configurable: true, ...d });
  try {
    return f();
  } finally {
    if (old) Object.defineProperty(o, key, old);
    else delete o[key];
  }
};
for (const key of parts) {
  attempt(`patched ${key}`, () => {
    const seen = [];
    return patched(URL.prototype, key, { get() { seen.push('get'); return 'P'; }, set() { seen.push('set'); } }, () => {
      const u = new URL('http://u:p@h:81/p?q=1#f');
      u.pathname = '/n';
      if (key !== 'searchParams') u.searchParams.append('z', 1);
      const before = seen.length;
      return [all(u), all(new URL('blob:http://h/x')), String(URL.parse('http://x/')), before];
    });
  });
}
for (const [key, d] of [['size', { get() { return 0; } }], ['toString', { value() { return 'PATCHED'; } }], [Symbol.iterator, { value: undefined }], [Symbol.toPrimitive, { value: () => 'PRIM' }], ['append', { value() { throw new Error('append'); } }]]) {
  attempt(`patched ${String(key)}`, () => patched(URLSearchParams.prototype, key, d, () => {
    const u = new URL('http://h/?a=1');
    u.searchParams.append('b', 2);
    const first = u.href;
    u.searchParams.delete('a');
    return [first, u.search, u.href, new URLSearchParams([['x', 'y']]).get('x'), new URLSearchParams({ x: 'y' }).get('x'), new URLSearchParams(u.searchParams).getAll('b')];
  }));
}

// The list and the URL.
const u = new URL('http://h/?a=1&b=2#f');
const s = u.searchParams;
print(u.searchParams === s, [...s].join('|'));
s.append('c', '\u20ac');
print(u.href, u.search);
u.search = '?x=y+z&w';
print(String(s), s.get('x'), s.size);
s.delete('nothing');
s.sort();
print(u.href);
for (const key of ['x', 'w']) s.delete(key);
print(u.href, u.search, s.size);
u.href = 'ftp://f/?n=1';
print(String(s), all(u));
attempt('bad href', () => { u.href = 'nope'; });
print(u.href, isDeepStrictEqual(new URL('http://a/'), new URL('http://a/')));
u.hash = { toString() { s.append('during', 1); return 'late'; } };
print(u.href, String(s));

// Another realm: the classes keep theirs, and new.target gives the prototype.
print(vm.runInNewContext(`
  const u = new URL('http://h/?a=1');
  class S extends URL {}
  function F() {}
  F.prototype = null;
  let e;
  try { new URL('x'); } catch (x) { e = x; }
  [typeof globalThis.TextDecoder, u.searchParams.get('a'), String(new URLSearchParams([['a', 'b']])), String(new URLSearchParams({ c: 1 })),
    new S('a:b').href, u instanceof Object, e instanceof TypeError, e.code, Object.getPrototypeOf(Reflect.construct(URLSearchParams, [], F)) === Object.prototype].join()`, { URL, URLSearchParams }));
