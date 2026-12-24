// The methods of URLSearchParams that are host functions (web/url_params/methods.rs), the record and
// sequence forms of the constructor, and the link of a URL to its list: on each way out to the steps
// in JS, and where code of the user can see the order of the steps. node gives the same text.
'use strict';
const show = (p) => `${p.size} ${JSON.stringify([...p])} ${p}`;
const t = (label, f) => {
  try { print(label, '|', f()); } catch (e) { print(label, '|', e.name, e.code, e.message); }
};
const P = URLSearchParams.prototype;
const log = [];
const take = () => { const r = log.join(',') || '-'; log.length = 0; return r; };
const o = (s) => ({ toString() { log.push(s); return s; } });

print('-- values that are no strings');
for (const v of [1, -0, 1.5, true, null, undefined, 10n]) {
  const p = new URLSearchParams();
  p.append(v, v); p.append('x', v); p.set(v, 'y');
  print(String(v), show(p), p.get(v), p.has(v), p.has('x', v), JSON.stringify(p.getAll(v)));
  p.delete('x', v);
  print(show(p));
}
t('order', () => {
  const p = new URLSearchParams();
  p.append(o('a'), o('1')); p.set(o('b'), o('2')); p.has(o('a'), o('1')); p.get(o('a')); p.getAll(o('b'));
  p.delete(o('a'), o('1'));
  return `${take()} ${show(p)}`;
});
t('an argument that changes the list', () => {
  const p = new URLSearchParams('a=1&b=2');
  const r = p.get({ toString() { p.append('c', '3'); p.delete('a'); return 'c'; } });
  return `${r} ${show(p)}`;
});
t('symbol', () => new URLSearchParams().get(Symbol('s')));
t('has(name, undefined)', () => [new URLSearchParams('a=undefined').has('a', undefined), new URLSearchParams('a=1').has('a', 'undefined')].join());
t('delete(name, undefined)', () => { const p = new URLSearchParams('a=1&a=undefined'); p.delete('a', undefined); return show(p); });
t('results', () => { const p = new URLSearchParams('a=1'); return [p.append('b', '1'), p.set('a', '2'), p.delete('b'), p.sort(), p.forEach(() => 1)].map(String).join(); });
t('extra arguments', () => { const p = new URLSearchParams('a=1'); p.append('b', '2', 'c'); return show(p); });
t('long names', () => { const s = 'n'.repeat(5000); const p = new URLSearchParams([[s, 'v'], [`${s}1`, 'w']]); return [p.get(s), p.get(`${s}1`), p.has('n'.repeat(4999))].join(); });
t('a rope as a name', () => { let s = ''; for (let i = 0; i < 40; i++) s += `k${i}`; const p = new URLSearchParams(); p.set(s, s); return [p.has(s), p.toString().length].join(); });

print('-- many pairs');
{
  const p = new URLSearchParams();
  for (let i = 0; i < 40; i++) p.append(`k${i % 7}`, `${i}`);
  p.set('k3', 'one'); p.delete('k5'); p.delete('k6', '13');
  print(show(p));
  print(JSON.stringify(p.getAll('k6')), p.has('k5'), p.has('k6', '20'), p.get('k3'));
  p.sort();
  print(show(p));
}
for (const n of [0, 1, 2, 49, 50, 51, 200]) {
  const p = new URLSearchParams();
  for (let i = 0; i < n; i++) p.append(`${(i * 37) % 11}`, `${i}`);
  const want = [...p].map((x, i) => [x, i]).sort((a, b) => (a[0][0] < b[0][0] ? -1 : a[0][0] > b[0][0] ? 1 : a[1] - b[1])).map((x) => x[0]);
  p.sort();
  print('sort', n, JSON.stringify([...p]) === JSON.stringify(want));
}
{
  const p = new URLSearchParams([['\u{1f600}', '1'], ['\uff5e', '2'], ['\u00e9', '3'], ['z', '4'], ['\u{1f600}', '0'], ['', '5']]);
  p.sort();
  print('sort by code units', JSON.stringify([...p]));
}

print('-- iteration while the list changes');
t('forEach append', () => { const p = new URLSearchParams('a=1&b=2'); let n = 0; p.forEach((v, k, q) => { log.push(k + v + (q === p)); if (n++ < 3) p.append(`x${n}`, v); }); return take(); });
t('forEach delete', () => { const p = new URLSearchParams('a=1&b=2&c=3&d=4'); p.forEach((v, k) => { log.push(k); p.delete(k); }); return `${take()} ${show(p)}`; });
t('forEach new list', () => { const u = new URL('http://h/?a=1&b=2&c=3'); u.searchParams.forEach((v, k) => { log.push(k); if (k === 'a') u.search = '?x=1&y=2&z=3'; }); return take(); });
t('forEach this', () => { const self = {}; let r; new URLSearchParams('a').forEach(function () { r = this === self; }, self); return r; });
t('forEach no this', () => { let r; new URLSearchParams('a').forEach(function () { r = this; }); return String(r); });
t('forEach throws', () => new URLSearchParams('a=1&b=2').forEach((v, k) => { log.push(k); throw new RangeError(k); }));
take();
t('iterator', () => { const p = new URLSearchParams('a=1&b=2'); const r = []; for (const [k, v] of p) { r.push(k + v); if (r.length < 4) p.append(`n${r.length}`, v); } return r.join(); });
t('iterator new list', () => { const u = new URL('http://h/?a=1&b=2'); const it = u.searchParams.keys(); it.next(); u.search = '?x=1&y=2&z=3'; return [...it].join(); });
t('iterator kinds', () => { const p = new URLSearchParams('a=1&b=2'); return [p.keys(), p.values(), p.entries()].map((i) => JSON.stringify([i.next(), i.next(), i.next(), i.next()])).join(' '); });

print('-- an index accessor on a prototype');
for (const [name, proto] of [['Array.prototype', Array.prototype], ['Object.prototype', Object.prototype]]) {
  for (const key of ['1', '2']) {
    let sets = 0;
    let row = '';
    const add = (label, f) => { let r; try { r = f(); } catch (e) { r = `${e.name} ${e.message}`; } row += `${label}:${r};`; };
    Object.defineProperty(proto, key, { get() { return 'G'; }, set(v) { sets++; }, configurable: true });
    try {
      add('record', () => { const p = new URLSearchParams({ a: 'b', c: 'd' }); return `${p.size} ${p}`; });
      add('pairs', () => { const p = new URLSearchParams([['a', 'b'], ['c', 'd']]); return `${p.size} ${p}`; });
      add('append', () => { const p = new URLSearchParams('a=b'); p.append('c', 'd'); return `${p.size} ${p} ${p.get('c')} ${p.has('a')} ${p.has('G')}`; });
      add('set', () => { const p = new URLSearchParams('a=b'); p.set('c', 'd'); p.set('a', 'x'); return `${p.size} ${p}`; });
      add('delete', () => { const p = new URLSearchParams('a=b&c=d&e=f'); p.delete('c'); return `${p.size} ${p}`; });
      add('sort', () => { const p = new URLSearchParams('c=d&a=b'); p.sort(); return `${p.size} ${p}`; });
      add('forEach', () => { let r = ''; new URLSearchParams('a=b&c=d').forEach((v, k) => { r += `${k}${v}`; }); return r; });
      add('getAll', () => new URLSearchParams('a=1&a=2&a=3').getAll('a').length);
      add('link', () => { const u = new URL('http://h/?a=b&c=d#x'); u.searchParams.append('e', 'f'); return u.href; });
    } finally {
      delete proto[key];
      // The accessor made Array.prototype longer; the forms below are taken with length 0 only.
      Array.prototype.length = 0;
    }
    print(name, key, sets, row);
  }
}
t('accessor in the callback', () => {
  const p = new URLSearchParams('a=1&b=2&c=3');
  try {
    p.forEach((v, k) => {
      log.push(k + v);
      if (k === 'a') { Object.defineProperty(Array.prototype, '6', { get() { return 'G'; }, set() {}, configurable: true }); p.append('d', '4'); }
    });
  } finally { delete Array.prototype[6]; Array.prototype.length = 0; }
  return take();
});
// Runs f with an accessor at the index key of proto, whose setter is set.
const withSetter = (proto, key, set, f) => {
  Object.defineProperty(proto, key, { get() { return 'G'; }, set, configurable: true });
  try { return f(); } finally { delete proto[key]; Array.prototype.length = 0; }
};
for (const [name, proto] of [['Array.prototype', Array.prototype], ['Object.prototype', Object.prototype]]) {
  // The setter runs inside append and set, and makes the text of the list again.
  for (const change of ['append', 'set']) {
    for (const key of [2, 3]) {
      t(`${change} with a setter at ${key} of ${name} that reads the text`, () => {
        const u = new URL('http://h/?a=1#x');
        const p = new URLSearchParams('a=1');
        const read = () => { log.push(`${p} ${u.searchParams}`); };
        return withSetter(proto, key, read, () => { p[change]('b', '2'); u.searchParams[change]('b', '2'); return `${take()} ${p.size} ${p} ${u.searchParams} ${u.href}`; });
      });
    }
  }
  // The setter runs inside getAll, and changes the list that getAll reads.
  for (const [change, f] of Object.entries({
    delete: (p) => p.delete('a'), append: (p) => p.append('a', '4'), set: (p) => p.set('a', 'x'), sort: (p) => p.sort(),
    'delete and append': (p) => { p.delete('b'); p.append('a', '4'); },
  })) {
    t(`getAll with a setter of ${name} that calls ${change}`, () => {
      const p = new URLSearchParams('a=1&b=0&a=2&a=3');
      let sets = 0;
      const once = () => { if (sets++ === 0) f(p); };
      const r = withSetter(proto, 0, once, () => { const all = p.getAll('a'); return [sets, all.length, all[1], all[2], all[3]].join(); });
      return `${r} ${show(p)}`;
    });
  }
}
// sort reads the hole that a setter left, and writes what it read: the list can have no hole then, but
// a value that is no string. Its text throws at the change, not at the next read of the href.
for (const value of ['undefined', 'getter']) {
  t(`sort of a list with a hole, ${value}`, () => {
    const u = new URL('http://h/?b=1&c=2#x');
    const p = u.searchParams;
    const odd = { get length() { log.push('length'); return 0; } };
    withSetter(Array.prototype, 5, () => {}, () => { p.append('a', '3'); });
    let r;
    const sort = () => { try { p.sort(); r = 'no error'; } catch (e) { r = `${e.name} ${e.message}`; } };
    if (value === 'undefined') sort();
    else { Object.defineProperty(Array.prototype, 5, { get: () => odd, set() {}, configurable: true }); try { sort(); } finally { delete Array.prototype[5]; Array.prototype.length = 0; } }
    return `${r} ${take()} ${p.size} ${typeof p.get('a')} ${u.href} ${take()} ${u.search}`;
  });
}

print('-- the record form');
const rec = (label, make) => t(label, () => show(new URLSearchParams(make())));
rec('empty', () => ({}));
rec('plain', () => ({ a: 1, 'b c': 'd&e', f: null, g: undefined, h: false }));
rec('index keys first', () => ({ b: 1, 2: 'x', 1: 'y', a: 2 }));
rec('not enumerable', () => Object.defineProperty({ a: 1, b: 2 }, 'c', { value: 3, enumerable: false }));
rec('getter', () => ({ get a() { log.push('a'); return 1; }, b: 2 }));
rec('inherited', () => Object.create({ a: 1 }, { b: { value: 2, enumerable: true } }));
rec('null prototype', () => Object.assign(Object.create(null), { a: 1 }));
rec('class', () => new (class { a = 1; #b = 2; get c() { return 3; } })());
rec('function', () => Object.assign(() => {}, { a: 1 }));
rec('same USVString', () => ({ '\ud800': '1', a: '2', '\udfff': '3', '\ufffd': '4' }));
rec('70 fields', () => { const r = {}; for (let i = 0; i < 70; i++) r[`k${i}`] = i; return r; });
rec('symbol key', () => ({ a: 1, [Symbol('s')]: 2 }));
rec('symbol key, not enumerable', () => Object.defineProperty({ a: 1 }, Symbol('s'), { value: 2 }));
rec('symbol value', () => ({ a: 1, b: Symbol('s') }));
rec('iterator null', () => ({ a: 1, [Symbol.iterator]: null }));
t('order', () => { const p = new URLSearchParams({ a: o('1'), get b() { log.push('get b'); return o('2'); }, c: o('3') }); return `${take()} ${show(p)}`; });
t('a value that changes the record', () => { const r = { a: { toString() { delete r.b; r.c = 'new'; r.d = 'late'; return '1'; } }, b: 2, c: 3 }; return show(new URLSearchParams(r)); });
t('proxy', () => {
  const p = new URLSearchParams(new Proxy({ a: 1, b: 2 }, {
    get(x, k) { log.push(`get ${String(k)}`); return x[k]; },
    ownKeys(x) { log.push('ownKeys'); return Reflect.ownKeys(x); },
    getOwnPropertyDescriptor(x, k) { log.push(`gopd ${k}`); return Reflect.getOwnPropertyDescriptor(x, k); },
  }));
  return `${take()} ${show(p)}`;
});

print('-- the sequence form');
rec('empty', () => []);
rec('entries', () => Object.entries({ a: 1, b: 'x y' }));
rec('Map', () => new Map([['a', 1], ['b', 2]]));
rec('numbers', () => [[1, 2], [3.5, 4]]);
rec('nested', () => [['a', [1, 2]], [['b', 'c'], null]]);
rec('mixed', () => [['a', 'b'], new Set(['c', 'd'])]);
rec('hole', () => [['a', 'b'], , ['c', 'd']]);
rec('hole in a pair', () => [['a', , ]]);
rec('3 items', () => [['a', 'b'], ['a', 'b', 'c']]);
rec('a string', () => [['a', 'b'], 'cd']);
rec('typed array', () => [new Uint8Array([1, 2])]);
rec('subclass', () => new (class extends Array {})(['a', 'b'], ['c', 'd']));
rec('own iterator', () => Object.assign([['a', 'b']], { *[Symbol.iterator]() { yield ['x', 'y']; } }));
t('own iterator getter', () => {
  const a = [['a', 'b']];
  Object.defineProperty(a, Symbol.iterator, { get() { log.push('get'); return Array.prototype.values; } });
  const p = new URLSearchParams(a);
  return `${take()} ${show(p)}`;
});
t('patched next', () => {
  const I = Object.getPrototypeOf([][Symbol.iterator]());
  const next = I.next;
  let calls = 0;
  let p;
  I.next = function () { calls++; return Reflect.apply(next, this, []); };
  try { p = new URLSearchParams([['a', 'b'], ['c', 'd']]); } finally { I.next = next; }
  return `${calls} ${p}`;
});
t('patched values', () => {
  const old = Array.prototype[Symbol.iterator];
  let p;
  Array.prototype[Symbol.iterator] = function () { log.push('values'); return Reflect.apply(old, this, []); };
  try { p = new URLSearchParams([['a', 'b'], ['c', 'd']]); } finally { Array.prototype[Symbol.iterator] = old; }
  const calls = take();
  return `${calls} ${p}`;
});
t('a pair that changes the list', () => { const a = [[{ toString() { a.push(['late', '1']); a[1] = ['new', '2']; return 'k'; } }, 'v'], ['c', 'd']]; return show(new URLSearchParams(a)); });
t('a subclass that fills itself first', () => {
  class Sub extends URLSearchParams { get [Symbol.iterator]() { this.append('early', '1'); return undefined; } }
  const rows = [{ a: 1 }, [['b', 2]]].map((init) => { const s = new Sub(init); return `${s.size} ${s}`; });
  return rows.join(' ');
});
t('a new.target with a proxy as its prototype', () => {
  const F = function () {};
  F.prototype = new Proxy({}, new Proxy({}, { get: (x, trap) => (...a) => { log.push(`${trap} ${typeof a[1] === 'object' ? '' : String(a[1])}`); return Reflect[trap](...a); } }));
  return [undefined, 'a=1', { a: 1 }, [['a', 1]], new URLSearchParams('a=1')].map((init) => `${P.toString.call(Reflect.construct(URLSearchParams, [init], F))} ${take()}`).join('; ');
});
t('a new.target with a trap that throws', () => {
  const F = function () {};
  F.prototype = new Proxy({}, { getOwnPropertyDescriptor() { throw new RangeError('trap'); } });
  return P.toString.call(Reflect.construct(URLSearchParams, [{ a: 1 }], F));
});
t('a new.target with an iterator of its own', () => {
  const F = function () {};
  F.prototype = { [Symbol.iterator]: P[Symbol.iterator] };
  return [{ a: 1 }, [['a', 1]], new URLSearchParams('a=1')].map((init) => P.toString.call(Reflect.construct(URLSearchParams, [init], F))).join();
});

print('-- a copy');
t('copy', () => { const p = new URLSearchParams('a=1&b=2'); String(p); const q = new URLSearchParams(p); q.append('c', '3'); return `${p} ${q}`; });
for (const k of [0, 1, 32, 33, 80]) t(`copy of ${k} pairs`, () => { const p = new URLSearchParams(); for (let i = 0; i < k; i++) p.append(`k${i}`, i); const q = new URLSearchParams(p); p.append('late', '1'); return [q.size, q.toString().length, q.get(`k${k - 1}`), q.has('late')].join(); });
t('copy to and from a subclass', () => { class Sub extends URLSearchParams { get [Symbol.iterator]() { log.push('it'); return super.entries; } } const s = new Sub('a=1&b=2'); take(); const r = [new URLSearchParams(s), new Sub(new URLSearchParams('c=3')), new Sub(s), new Sub({ d: 4 })].map(String); return `${take()} ${r}`; });
t('copy with a species', () => { const old = Object.getOwnPropertyDescriptor(Array, Symbol.species); Object.defineProperty(Array, Symbol.species, { get() { log.push('species'); return Array; }, configurable: true }); let q; try { q = new URLSearchParams(new URLSearchParams('a=1')); } finally { Object.defineProperty(Array, Symbol.species, old); } return `${take()} ${q}`; });
t('copy with a constructor', () => { const old = Array.prototype.constructor; let q; Array.prototype.constructor = undefined; try { q = new URLSearchParams(new URLSearchParams('a=1')); } finally { Array.prototype.constructor = old; } return `${q}`; });
t('an object with the prototype', () => show(new URLSearchParams(Object.create(P))));
t('an iterator of Object.prototype', () => { Object.defineProperty(Object.prototype, Symbol.iterator, { value: function* () { yield ['from', 'object']; }, configurable: true }); try { return [new URLSearchParams({ a: 1 }), new URLSearchParams([['a', 1]])].join(); } finally { delete Object.prototype[Symbol.iterator]; } });
t('an iterator getter of the class', () => { const d = Object.getOwnPropertyDescriptor(P, Symbol.iterator); Object.defineProperty(P, Symbol.iterator, { get() { log.push('get'); return d.value; }, configurable: true }); let r; try { r = [new URLSearchParams({ a: 1 }), new URLSearchParams([['b', 1]]), new URLSearchParams(new URLSearchParams('c=1'))].join(); } finally { Object.defineProperty(P, Symbol.iterator, d); } return `${take()} ${r}`; });
t('copy of a changed iterator', () => { const p = new URLSearchParams('a=1'); p[Symbol.iterator] = function* () { yield ['x', 'y']; }; return new URLSearchParams(p).toString(); });

print('-- the link to the URL');
const state = (u) => [u.href, u.search, u.pathname, u.hash, u.host, u.searchParams.size].join(' ');
for (const s of ['http://h/p?a=1#x', 'http://h/p', 'http://h/p?', 'http://h/p?#x', 'data:x  ?a=1#h', 'data:x  ?a=1', 'data:x  ', 'mailto:x@y?a=1', 'web+demo:/.//p?a=1', 'file:///C:/p?a=1', "http://h/?a='\"<>#y"]) {
  for (const [name, f] of Object.entries({
    append: (p) => p.append('b', '3 4'), set: (p) => p.set('a', '2'), delete: (p) => p.delete('a'), sort: (p) => p.sort(),
    'delete all, append': (p) => { p.delete('a'); p.append('c', '1'); }, twice: (p) => { p.append('b', '1'); p.append('b', '2'); },
    'append, delete all': (p) => { p.append('b', '1'); p.delete('a'); p.delete('b'); }, 'no match': (p) => p.delete('zz'),
  })) {
    const u = new URL(s);
    f(u.searchParams);
    const before = [u.pathname, u.hash, u.host, u.protocol, u.port, u.username].join(' ');
    print(s, name, '|', before, '|', state(u));
  }
}
const setters = { protocol: 'https', username: 'me', password: 'pw', host: 'g:81', hostname: 'g2', port: '99', pathname: '/z y', search: '?n=1', hash: '#new', href: 'http://i/?m=1' };
for (const [k, v] of Object.entries(setters)) {
  for (const change of ['append', 'delete']) {
    const u = new URL('http://h:80/p?a=1#x');
    u.searchParams[change]('a', '1');
    u[k] = v;
    const one = state(u);
    u.searchParams.append('t', '1');
    u[k] = { toString() { u.searchParams.append('in', k); return v; } };
    print(k, change, '|', one, '|', state(u), '|', [...u.searchParams].join(';'));
  }
}
t('refused values', () => { const u = new URL('http://h/?a=1'); u.searchParams.append('b', '2'); u.port = 'x'; u.host = ''; u.protocol = '1'; try { u.href = 'bad'; } catch { log.push('bad'); } return `${take()} ${state(u)}`; });
t('toJSON', () => { const u = new URL('http://h/?a=1'); u.searchParams.append('b', '2'); return JSON.stringify([u]); });
t('toString', () => { const u = new URL('http://h/?a=1'); u.searchParams.append('b', '2'); return `${u}`; });
t('new URL(u)', () => { const u = new URL('http://h/?a=1'); u.searchParams.append('b', '2'); return new URL(u).href + new URL('?q', u).href; });
t('inspect', () => { const u = new URL('http://h/?a=1'); u.searchParams.append('b', '2'); return require('util').inspect(u, { showHidden: true }); });
t('inspect the list', () => { const u = new URL('http://h/?a=1'); u.searchParams.append('b', '2'); return require('util').inspect([u.searchParams, u.searchParams.keys(), u.searchParams.entries()]); });

print('-- patches of size and toString');
const sizeD = Object.getOwnPropertyDescriptor(P, 'size');
const toStr = P.toString;
const patched = (label, on, off) => t(label, () => {
  const u = new URL('http://h/p?a=1#x');
  const p = u.searchParams;
  p.append('before', '1');
  on(p, u);
  let r;
  try {
    p.append('b', '2'); r = `change ${take()} `;
    p.append('c', '3'); r += `change ${take()} `;
    r += `${u.href} ${take()} ${u.search} ${take()}`;
    p.append('d', '4'); take();
  } finally { off(p, u); }
  return `${r} after ${u.href}`;
});
patched('size', () => Object.defineProperty(P, 'size', { ...sizeD, get() { log.push('size'); return 1; } }), () => Object.defineProperty(P, 'size', sizeD));
patched('size 0', () => Object.defineProperty(P, 'size', { ...sizeD, get() { return 0; } }), () => Object.defineProperty(P, 'size', sizeD));
patched('toString', () => { P.toString = function () { log.push('toString'); return `p${toStr.call(this)}`; }; }, () => { P.toString = toStr; });
patched('own toString', (p) => { p.toString = () => { log.push('own'); return 'own=1'; }; }, (p) => { delete p.toString; });
patched('own size', (p) => { Object.defineProperty(p, 'size', { value: 0, configurable: true }); }, (p) => { delete p.size; });
patched('toPrimitive', () => { P[Symbol.toPrimitive] = (hint) => { log.push(hint); return 'prim=1'; }; }, () => { delete P[Symbol.toPrimitive]; });
patched('toPrimitive of Object', () => { Object.prototype[Symbol.toPrimitive] = (hint) => 'oprim=1'; }, () => { delete Object.prototype[Symbol.toPrimitive]; });
patched('other prototype', (p) => Object.setPrototypeOf(p, { __proto__: P, toString() { return 'proto=1'; } }), (p) => Object.setPrototypeOf(p, P));
patched('reads the URL', (p, u) => { P.toString = function () { log.push(`[${u.href}]`); return toStr.call(this); }; }, () => { P.toString = toStr; });
t('toString throws', () => {
  const u = new URL('http://h/p?a=1#x');
  P.toString = () => { throw new RangeError('no'); };
  let r;
  try { u.searchParams.append('b', '2'); } catch (e) { r = e.message; } finally { P.toString = toStr; }
  return `${r} ${state(u)}`;
});
t('a patch between the change and the read', () => {
  const u = new URL('http://h/p?a=1#x');
  const w = new URL('http://h/p#x');
  u.searchParams.append('b', '2');
  w.searchParams.append('b', '2');
  P.toString = () => 'patched=1';
  try { return `${u.href} ${w.href}`; } finally { P.toString = toStr; }
});
// node reads the href, then runs size and toString: their own change of the URL is lost.
for (const s of ['http://h/p?a=1#x', 'http://h/p#x']) {
  for (const [name, change] of Object.entries({
    hash: (u) => { u.hash = 'in'; }, pathname: (u) => { u.pathname = '/in'; }, search: (u) => { u.search = '?in=1'; }, href: (u) => { u.href = 'http://in/'; },
    append: (u) => { u.searchParams.append('in', '1'); },
  })) {
    for (const where of ['own toString', 'own size', 'toString of the class']) {
      t(`${s}, ${where} changes ${name}`, () => {
        const u = new URL(s);
        const p = u.searchParams;
        let first = true;
        const once = () => { if (first) { first = false; change(u); } };
        if (where === 'own toString') p.toString = () => { once(); return 'a=2'; };
        else if (where === 'own size') Object.defineProperty(p, 'size', { get() { once(); return 1; } });
        else P.toString = function () { once(); return toStr.call(this); };
        try { p.append('b', '2'); return `${u.href} ${toStr.call(p)} ${u.href}`; } finally { P.toString = toStr; }
      });
    }
  }
}

print('-- the functions');
for (const k of ['append', 'delete', 'get', 'getAll', 'has', 'set', 'sort', 'forEach']) {
  const f = P[k];
  let ctor = true;
  try { new f(); } catch (e) { ctor = e.constructor.name; }
  print(k, f.name, f.length, Object.getOwnPropertyNames(f).join(), ctor, Object.getPrototypeOf(f) === Function.prototype);
}
t('a proxy as this', () => P.get.call(new Proxy(new URLSearchParams('a=1'), {}), 'a'));
t('an instance with another prototype', () => P.get.call(Object.setPrototypeOf(new URLSearchParams('a=1'), null), 'a'));
