// Each way of new Response and new Headers: the ways that src/web/fetch/class.rs has, and each one
// out of them to the steps of lib/fetch.js. ways.txt has what the steps print (as node 24.22.1, but
// for the reads that its bundle does twice).
const log = [];
const show = (v) => JSON.stringify(v);
const row = (name, f) => {
  log.length = 0;
  let out;
  try { out = f(); } catch (e) { out = `${e.name}: ${e.message}`; }
  print(name, out, log.join());
};
const noisy = (o, k, v) => Object.defineProperty(o, k, { enumerable: true, get() { log.push(`get ${String(k)}`); return v; } });
const r = (res) => `${res.status} ${show(res.statusText)} ${show([...res.headers])} ${res.bodyUsed} ${res.body === null}`;
const list = (h) => show([...h]);

// new Response: the bodies.
for (const [name, body] of [
  ['no', undefined], ['null', null], ['text', 'x'], ['empty', ''], ['lone', 'a\ud800'], ['number', 5],
  ['bytes', new Uint8Array([1, 2])], ['params', new URLSearchParams('a=1')], ['object', { toString() { log.push('ts'); return 'o'; } }],
]) {
  row(`body ${name}`, () => r(new Response(body)));
  row(`body ${name} init`, () => r(new Response(body, { status: 201, headers: { 'X-A': ' b ' } })));
  row(`body ${name} 204`, () => r(new Response(body, { status: 204 })));
}
row('no argument', () => r(new Response()));
row('handle', () => { const a = new Response('h', { headers: { a: '1' } }); const b = new Response(a.body); return r(b) + r(a) + (a.body === b.body); });
row('handle twice', () => { const a = new Response('h'); const b = new Response(a.body); b.text(); return a.bodyUsed + r(new Response(a.body)); });
row('handle null status', () => r(new Response(new Response('h').body, { status: 304 })));

// The init: which reads run, and in which order.
const init = (o) => () => r(new Response('b', o));
row('init null', init(null));
row('init number', init(1));
row('init function', init(Object.assign(() => 1, { status: 202 })));
row('init array', init([]));
row('init empty', init({}));
row('init own', init({ status: 404, statusText: 'Gone', headers: { b: '2', a: '1' }, more: 1 }));
row('init undefined values', init({ status: undefined, statusText: undefined, headers: undefined }));
row('init null headers', init({ headers: null }));
row('init getters', () => { const o = {}; for (const [k, v] of [['statusText', 'T'], ['status', 203], ['headers', { h: '1' }]]) noisy(o, k, v); return r(new Response('b', o)); });
row('init one getter', () => { const o = { headers: { h: '1' } }; noisy(o, 'status', 203); return r(new Response('b', o)); });
row('init inherited', init(Object.create({ status: 205 + 201, headers: { p: '1' } })));
row('init no prototype', init(Object.assign(Object.create(null), { status: 299 })));
row('init proxy', () => r(new Response('b', new Proxy({ status: 206 }, { get(t, k) { log.push(String(k)); return t[k]; } }))));
row('init many', init({ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9, status: 222 }));
row('init index key', init({ 0: 1, status: 223 }));
for (const status of [199, 600, 101, -1, 0, 200.9, '201', NaN, 65736, true, null, 1n]) row(`status ${typeof status} ${status}`, init({ status }));
for (const statusText of ['', 'ok \t', 'a\nb', 'é', 'Ā', 5, null, '\x7f', '\x00', '~\x80\xff', 'Not Found', ['Not ', 'Found'].join('')]) row(`statusText ${show(statusText)}`, init({ statusText }));
row('bad status after bad headers', init({ status: 1, headers: { 'a b': '1' } }));
row('bad statusText after bad headers', init({ statusText: 'a\nb', headers: { 'a b': '1' } }));
row('bad statusText after getter of headers', () => { const o = { statusText: 'a\nb', headers: noisy({}, 'a b', '1') }; return r(new Response('b', o)); });
row('statusText of parts', () => { let s = 'x'; for (let i = 0; i < 40; i++) s += i; return r(new Response('b', { status: 404, statusText: s, headers: { 'Content-Type': 'text/html' } })); });

// The headers of an init, and new Headers.
const forms = [
  ['record', () => ({ 'X-B': '1', a: ' 2 ' })], ['type', () => ({ 'Content-Type': 'text/html' })], ['empty value', () => ({ a: '' })],
  ['bad name', () => ({ 'a b': '1' })], ['bad value', () => ({ a: 'x\ny' })], ['wide', () => ({ a: 'Ā' })], ['number value', () => ({ a: 1 })],
  ['primitive values', () => ({ a: 1.5, b: -0, c: NaN, d: 1e21, e: true, f: null, g: undefined, h: 12n, 'Content-Length': 123 })],
  ['symbol value', () => ({ a: 1, b: Symbol('v') })], ['object value', () => ({ a: 1, b: { toString() { log.push('ts'); return ' o '; } } })],
  ['proto name', () => ({ ['__proto__']: '1', b: '2' })], ['symbol key', () => ({ [Symbol('s')]: '1' })], ['none', () => ({})],
  ['getter', () => noisy({ a: '1' }, 'b', '2')], ['inherited', () => Object.create({ a: '1' })], ['pairs', () => [['b', '1'], ['A', '2'], ['a', '3']]],
  ['bad pair', () => [['a']]], ['map', () => new Map([['m', '1']])], ['text', () => 'ab'], ['many', () => Object.fromEntries(Array.from({ length: 20 }, (_, i) => [`k${i}`, `${i}`]))],
  ['own iterator', () => ({ a: '1', *[Symbol.iterator]() { log.push('iterator'); yield ['i', '1']; } })],
  ['Headers', () => new Headers({ a: '1', b: '2' })], ['Headers empty value', () => { const h = new Headers({ a: '1' }); h.append('a', ''); return h; }],
  ['Headers own key', () => Object.assign(new Headers({ a: '1' }), { x: 1 })],
  ['Headers own iterator', () => { const h = new Headers({ a: '1' }); h[Symbol.iterator] = () => [['o', '1']][Symbol.iterator](); return h; }],
  ['Headers subclass', () => new (class Sub extends Headers {})({ s: '1' })],
  ['Headers other prototype', () => Object.setPrototypeOf(new Headers({ a: '1' }), { b: '2' })],
];
for (const [name, form] of forms) {
  row(`Headers of ${name}`, () => list(new Headers(form())));
  row(`Response headers ${name}`, () => r(new Response('b', { headers: form() })));
  row(`Response headers ${name} no body`, () => r(new Response(null, { headers: form() })));
}
row('shared lists', () => {
  const h = new Headers({ a: '1' });
  const [x, y, z] = [new Headers(h), new Response('b', { headers: h }), new Response(null, { headers: h })];
  h.set('a', 'h'); x.append('a', 'x'); y.headers.set('a', 'y'); z.headers.delete('a');
  const [e, f] = [new Headers(), new Headers()];
  e.set('e', '1');
  const [s, t] = [new Response('1'), new Response('2')];
  s.headers.set('content-type', 's'); t.headers.append('t', '1');
  return [h, x, y.headers, z.headers, e, f, s.headers, t.headers, new Response('3').headers].map(list).join(' ');
});

// A Response as the init.
const from = () => new Response('b', { status: 210, statusText: 'S', headers: { a: '1' } });
row('copy', () => { const a = from(); const b = new Response(a.body, a); b.headers.set('a', '2'); return r(a) + r(b); });
row('copy after headers', () => { const a = from(); a.headers.set('z', '1'); const b = new Response(a.body, a); a.headers.set('z', '2'); return r(a) + r(b); });
row('copy no type', () => { const a = new Response(null, { headers: { a: '1' } }); return r(new Response('t', a)) + r(a); });
row('copy empty value', () => { const a = from(); a.headers.append('a', ''); return r(new Response('t', a)); });
row('copy own key', () => { const a = from(); Object.defineProperty(a, 'status', { value: 211 }); return r(new Response('t', a)); });
row('copy subclass', () => { class Sub extends Response { get status() { log.push('sub'); return 212; } } return r(new Response('t', new Sub('b'))); });
row('copy own iterator', () => { const a = from(); a.headers[Symbol.iterator] = function* () { log.push('own'); yield ['o', '1']; }; return r(new Response('t', a)); });
row('copy own entries', () => { const a = from(); a.headers.entries = () => { log.push('own'); return [][Symbol.iterator](); }; return r(new Response('t', a)); });
row('copy other prototype', () => { const a = from(); Object.setPrototypeOf(a.headers, { *[Symbol.iterator]() { log.push('proto'); yield ['p', '1']; } }); return r(new Response('t', a)); });
row('copy no prototype', () => { const a = from(); Object.setPrototypeOf(a.headers, null).z = '9'; return r(new Response('t', a)); });
row('copy null body status', () => r(new Response('t', new Response(null, { status: 204 }))));

// new.target, and what a class is.
row('call', () => { try { Response('x'); } catch (e) { return e.name; } });
row('call Headers', () => { try { Headers(); } catch (e) { return e.name; } });
row('subclass', () => { class Sub extends Response { constructor(a, b) { super(a, b); this.k = 1; } } const s = new Sub('x', { status: 201 }); return r(s) + s.k + (s instanceof Sub) + (Object.getPrototypeOf(s) === Sub.prototype) + s.constructor.name; });
row('new.target getter', () => { const f = noisy(function () {}.bind(), 'prototype', Array.prototype); return Array.prototype === Object.getPrototypeOf(Reflect.construct(Response, ['x', noisy({}, 'status', 1)], f)); });
row('new.target getter 2', () => { const f = noisy(function () {}.bind(), 'prototype', 5); return Object.prototype === Object.getPrototypeOf(Reflect.construct(Headers, [{ a: '1' }], f)); });
for (const C of [Response, Headers]) {
  row(`text ${C.length}`, () => /^class \w+ \{[^]*\}$/.test(String(C)));
  row(`keys ${C.length}`, () => Object.getOwnPropertyNames(C).join() + show(Object.getOwnPropertyDescriptor(C, 'prototype').writable) + (C.prototype.constructor === C) + show({ ...Object.getOwnPropertyDescriptor(C.prototype, 'constructor'), value: 0 }));
  row(`prototype ${C.length}`, () => Reflect.ownKeys(C.prototype).map(String).join());
}

// The iterator.
row('iterator', () => { const it = new Headers({ b: '1', a: '2' }).entries(); return show([it.next(), it.next(), it.next(), it.next()]) + Reflect.ownKeys(Object.getPrototypeOf(it)).map(String).join() + (it[Symbol.iterator]() === it); });
row('iterator change', () => { const h = new Headers({ b: '1', c: '2' }); const it = h.keys(); const out = [it.next().value]; h.append('a', '0'); out.push(it.next().value, it.next().value); h.delete('c'); out.push(it.next().done); h.append('z', '1'); h.append('y', '1'); out.push(it.next().value); return out.join(); });
row('iterator this', () => { try { new Headers().values().next.call(new Headers()); } catch (e) { return `${e.name}: ${e.message}`; } });

// Changed built-ins: the steps see them.
const swap = (o, k, d, f) => { const old = Object.getOwnPropertyDescriptor(o, k); Object.defineProperty(o, k, { configurable: true, ...d }); try { return f(); } finally { if (old) Object.defineProperty(o, k, old); else delete o[k]; } };
row('Object.prototype.status', () => swap(Object.prototype, 'status', { get() { log.push('proto status'); return 230; } }, init({ headers: { a: '1' } })));
row('Object.prototype iterator', () => swap(Object.prototype, Symbol.iterator, { get() { log.push('proto iterator'); return undefined; } }, () => list(new Headers({ a: '1' }))));
row('String.prototype asyncIterator', () => swap(String.prototype, Symbol.asyncIterator, { get() { log.push('async iterator'); return undefined; } }, () => r(new Response('x', { status: 201 }))));
row('Object.prototype asyncIterator', () => swap(Object.prototype, Symbol.asyncIterator, { get() { log.push('async iterator'); return undefined; } }, () => r(new Response('x'))));
row('Headers.prototype iterator', () => swap(Headers.prototype, Symbol.iterator, { value() { log.push('patched'); return [['p', '1']][Symbol.iterator](); } }, () => new Headers(new Headers({ a: '1' })).get('p')));
const touch = (a) => { a.headers; return a; };
for (const [name, form] of [['', (a) => a], [' after headers', touch]]) {
  row(`Headers.prototype iterator, copy${name}`, () => { const a = form(from()); return swap(Headers.prototype, Symbol.iterator, { *value() { log.push('patched'); for (const p of this.entries()) if (p[0] !== 'a') yield p; } }, () => new Response('t', a).headers.get('a')); });
  row(`Headers.prototype entries, copy${name}`, () => { const a = form(from()); return swap(Headers.prototype, 'entries', { value: 1 }, () => new Response('t', a).headers.get('a')); });
}
row('Headers.prototype entries getter', () => {
  const { entries } = Headers.prototype;
  const reads = (f) => { log.length = 0; f(); return log.length > 0; };
  const [h, a, b] = [new Headers({ a: '1' }), from(), touch(from())];
  const out = swap(Headers.prototype, 'entries', { get() { log.push('entries'); return entries; } }, () => [
    () => new Headers(h), () => new Headers({ a: '1' }), () => new Headers([['a', '1']]), () => new Headers(),
    () => new Response('t', { headers: { a: '1' } }), () => new Response('t', { headers: h }), () => new Response('t', { status: 201 }),
    () => new Response('t', a), () => new Response('t', b),
  ].map(reads).join());
  log.length = 0;
  return out;
});
row('Headers.prototype entries', () => swap(Headers.prototype, 'entries', { value: 1 }, () => new Headers(new Headers({ a: '1' })).get('a')));
row('Response.prototype status', () => swap(Response.prototype, 'status', { get() { log.push('patched'); return 231; } }, () => { const b = new Response('t', from()); log.push('done'); return b.statusText; }));
row('Response.prototype headers', () => swap(Response.prototype, 'headers', { get() { log.push('patched'); return { q: '1' }; } }, () => { new Response('t', from()); return ''; }));
row('Array.prototype setter', () => swap(Array.prototype, 0, { get() { return undefined; }, set() {} }, () => { const h = new Headers({ a: '1' }); h.set('b', '2'); const a = new Response('x', { headers: h }); const b = new Response(a.body, a); return `${b.headers.get('a')} ${b.headers.get('content-type')} ${h.has('b')}`; }));
