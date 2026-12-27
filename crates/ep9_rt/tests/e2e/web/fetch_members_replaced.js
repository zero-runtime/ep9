// stress-every: 3
// Members that a program replaces: which of them undici reads at each call, and which it does not.
const calls = [];
const counted = (o, key, f) => {
  const d = Object.getOwnPropertyDescriptor(o, key);
  const old = d.value;
  Object.defineProperty(o, key, { ...d, value: function (...a) { calls.push(String(key)); return Reflect.apply(old, this, a); } });
  const back = () => Object.defineProperty(o, key, d);
  let r;
  try { r = f(); } catch (e) { back(); throw e; }
  if (r instanceof Promise) return r.finally(back);
  back();
  return r;
};
const t = async (name, f) => {
  calls.length = 0;
  let r;
  try { r = await f(); } catch (e) { r = `${e.name}: ${e.message}`; }
  print(name, JSON.stringify(r), calls.join());
};
const H = (h) => [...h].join(';');
const ArrayIterator = Object.getPrototypeOf([][Symbol.iterator]());
(async () => {
  await new Response('{}').json(); // node loads a part of its library here, with JSON.parse
  await t('JSON.parse', () => counted(JSON, 'parse', () => new Response('{"a":1}').json()));
  await t('JSON.parse of a Request', () => counted(JSON, 'parse', () => new Request('http://a/', { method: 'POST', body: '[1]' }).json()));
  await t('JSON.stringify', () => counted(JSON, 'stringify', () => Response.json({ a: 1 })).text());
  await t('JSON.stringify gives no string', async () => {
    const old = JSON.stringify;
    JSON.stringify = () => undefined;
    try { return Response.json({}) && 1; } catch (e) { return e.name + e.message; } finally { JSON.stringify = old; }
  });
  await t('JSON.stringify gives a value that is no string', () => {
    const old = JSON.stringify;
    const codes = [];
    try {
      for (const v of [5, null, true, {}, new Uint8Array(1)]) {
        JSON.stringify = () => v;
        try { Response.json({}); codes.push('made'); } catch (e) { codes.push(e.code); }
      }
    } finally { JSON.stringify = old; }
    return codes;
  });
  await t('JSON deleted', async () => {
    const d = Object.getOwnPropertyDescriptor(globalThis, 'JSON');
    const texts = [];
    delete globalThis.JSON;
    try {
      for (const f of [() => new Response('1').json(), () => Response.json({})]) {
        try { await f(); texts.push('made'); } catch (e) { texts.push(`${e.name}: ${e.message}`); }
      }
    } finally { Object.defineProperty(globalThis, 'JSON', d); }
    return texts;
  });
  await t('entries', () => H(counted(Headers.prototype, 'entries', () => new Headers(new Headers({ a: '1' })))));
  await t('entries, record', () => H(counted(Headers.prototype, 'entries', () => new Headers({ a: '1' }))));
  await t('entries, array', () => H(counted(Headers.prototype, 'entries', () => new Headers([['a', '1']]))));
  await t('@@iterator', () => H(counted(Headers.prototype, Symbol.iterator, () => new Headers(new Headers({ a: '1' })))));
  await t('own @@iterator', () => { const h = new Headers({ a: '1' }); h[Symbol.iterator] = function* () { yield ['z', '9']; }; return H(new Headers(h)); });
  await t('own entries', () => { const h = new Headers({ a: '1' }); h.entries = () => { calls.push('own'); return new Map([['z', '9']]).entries(); }; return H(new Headers(h)); });
  await t('Array @@iterator', () => H(counted(Array.prototype, Symbol.iterator, () => new Headers([['a', '1'], ['b', '2']]))));
  await t('Array iterator next', () => H(counted(ArrayIterator, 'next', () => new Headers([['a', '1'], ['b', '2']]))));
  // The getter puts the iteration of the engine back: it ran all the same.
  const once = (a, f) => Object.defineProperty(a, Symbol.iterator, { configurable: true, get() { delete a[Symbol.iterator]; return f(); } });
  await t('@@iterator getter of an array, once', () => H(new Headers(once([['a', '1']], () => function* () { yield ['z', '9']; }))));
  await t('@@iterator getter that changes the init', () => {
    const init = { status: 201, headers: [['a', '1']] };
    once(init.headers, () => { init.status = 202; return Array.prototype[Symbol.iterator]; });
    return new Response(null, init).status;
  });
  await t('pair @@iterator', () => { const p = ['a', '1']; p[Symbol.iterator] = function* () { yield 'x'; yield 'y'; }; return H(new Headers([p])); });
  await t('get', () => counted(Headers.prototype, 'get', () => new Response('a', { headers: { 'content-type': 'x' } }).headers.has('content-type')));
  await t('append', () => counted(Headers.prototype, 'append', () => H(new Headers({ a: '1' }))));
  await t('status of an init', () => {
    const d = Object.getOwnPropertyDescriptor(Response.prototype, 'status');
    Object.defineProperty(Response.prototype, 'status', { ...d, get() { calls.push('status'); return 222; } });
    try { return new Response(null, new Response()) && calls.length; } finally { Object.defineProperty(Response.prototype, 'status', d); }
  });
  await t('headers of an init with an own @@iterator', () => {
    const init = new Response('a', { status: 201, headers: { a: '1' } });
    init.headers[Symbol.iterator] = function* () { calls.push('own'); yield ['z', '9']; };
    const r = new Response(null, init);
    return `${r.status} ${H(r.headers)}`;
  });
  await t('headers of an init with a member', () => {
    const init = new Response('a', { status: 201, headers: { a: '1' } });
    init.headers.extra = 1;
    const r = new Response(null, init);
    r.headers.set('a', '2');
    return `${H(r.headers)} ${H(init.headers)}`;
  });
  await t('headers of an init after a change', () => {
    const init = new Response('a', { headers: { a: '1' } });
    const h = init.headers;
    const r = new Response(null, init);
    h.set('a', '2');
    r.headers.append('b', '3');
    return [H(r.headers), H(h), H(new Response(null, init).headers), H(init.clone().headers)];
  });
  await t('toString of a URLSearchParams', () => { const u = new URLSearchParams('a=1'); u.toString = () => 'zz'; return new Response(u).text(); });
  await t('Object.prototype.status', () => {
    Object.prototype.status = 209;
    try { return [new Response(null, {}).status, new Response(null).status, new Response(null, { statusText: 'a' }).status]; } finally { delete Object.prototype.status; }
  });
  await t('Promise.resolve', () => counted(Promise, 'resolve', () => new Response('a').text()));
})();
