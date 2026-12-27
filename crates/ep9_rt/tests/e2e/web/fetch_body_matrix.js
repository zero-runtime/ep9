// stress-every: 7
// Each kind of body through each reader, its content type, and the states of a body: read, cloned,
// locked, cancelled, given on. (The texts of a JSON syntax error are not in here: node has the ones of
// its engine.)
const show = (v) => {
  if (typeof v === 'symbol' || typeof v === 'string') return String(v);
  if (v instanceof Uint8Array) return `Uint8Array ${v}`;
  if (v instanceof ArrayBuffer) return `ArrayBuffer ${new Uint8Array(v)}`;
  return `${typeof v} ${JSON.stringify(v)}`;
};
const err = (e) => (e.name === 'SyntaxError' ? e.name : `${e.name}: ${e.message}`);
const t = async (name, f) => {
  try {
    const v = f();
    print(name, v instanceof Promise ? 'promise' : 'value', show(await v));
  } catch (e) { print(name, err(e)); }
};
const H = (h) => JSON.stringify([...h]);
const u8 = (...a) => new Uint8Array(a);
const post = (init) => new Request('http://a/', { method: 'POST', ...init });
const half = (init) => post({ duplex: 'half', body: new Response('q').body, ...init });
const moved = () => { const b = new ArrayBuffer(4); structuredClone(b, { transfer: [b] }); return b; };
const bodies = {
  undefined: () => undefined, null: () => null, text: () => 'a\u00e9\u{1F600}', 'empty text': () => '',
  'lone surrogates': () => 'a\ud800b\udc00', 'byte order mark': () => '\ufeffx', '2 marks': () => '\ufeff\ufeffx', 'Latin-1': () => '\u00ff',
  number: () => 5, object: () => ({ a: 1 }), bigint: () => 5n, false: () => false, array: () => [1, 2], function: () => function () {}, symbol: () => Symbol('b'),
  toPrimitive: () => ({ [Symbol.toPrimitive]: (hint) => hint }), URLSearchParams: () => new URLSearchParams('a=1&b=\u00e9'),
  bytes: () => u8(1, 2, 255), 'bytes with a mark': () => u8(0xef, 0xbb, 0xbf, 0x61), 'bytes with 2 marks': () => u8(0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf, 0x61),
  ArrayBuffer: () => u8(65, 66).buffer, DataView: () => new DataView(u8(65, 66, 67, 68).buffer, 1, 2), subarray: () => u8(65, 66, 67, 68).subarray(1, 3),
  Float64Array: () => new Float64Array([1]), 'shared bytes': () => u8(1), JSON: () => '{"a":[1,2]}', 'detached buffer': moved,
};
(async () => {
  for (const [name, make] of Object.entries(bodies)) {
    for (const reader of ['text', 'json', 'arrayBuffer', 'bytes']) await t(`${name}, ${reader}`, () => new Response(make())[reader]());
    await t(`${name}, type`, () => H(new Response(make()).headers));
    await t(`${name}, own type`, () => H(new Response(make(), { headers: { 'Content-Type': 'x/y' } }).headers));
    await t(`${name}, other header`, () => H(new Response(make(), { headers: [['a', 'b']] }).headers));
    await t(`${name}, Request`, async () => { const r = post({ body: make() }); return H(r.headers) + (await r.text()) + r.bodyUsed; });
    await t(`${name}, GET`, () => new Request('http://a/', { body: make() }).method);
  }
  await t('the type list is no shared state', () => {
    const [a, b] = [new Response('x'), new Response('y')];
    a.headers.append('q', '1');
    return H(a.headers) + H(b.headers) + H(new Response('z').headers);
  });
  await t('2 reads', async () => {
    const r = new Response('a');
    const out = [r.bodyUsed];
    await r.text();
    out.push(r.bodyUsed);
    for (const f of [() => r.json(), () => r.clone(), () => new Response(r.body)]) try { await f(); out.push('ok'); } catch (e) { out.push(err(e)); }
    return out;
  });
  await t('2 reads, no body', async () => { const r = new Response(); await r.text(); await r.text(); return [r.bodyUsed, await r.text(), r.body]; });
  await t('2 reads, Request', async () => {
    const r = post({ body: 'a' });
    await r.text();
    const out = [];
    for (const f of [() => r.json(), () => r.clone(), () => new Request(r), () => new Request(r, { body: 'new' }).method]) {
      try { out.push(await f()); } catch (e) { out.push(err(e)); }
    }
    return out;
  });
  await t('clone', async () => {
    const r = new Response('a', { status: 201, statusText: 's', headers: { q: '1' } });
    const c = r.clone();
    c.headers.set('q', '2');
    r.headers.append('z', '3');
    return [c.status, c.statusText, H(c.headers), H(r.headers), await c.text(), await r.text(), r.bodyUsed, c.bodyUsed];
  });
  await t('clone after headers', () => {
    const r = new Response('a', { headers: { q: '1' } });
    const h = r.headers;
    const c = r.clone();
    h.set('q', '9');
    c.headers.append('w', '1');
    return [H(h), H(c.headers), h === r.headers];
  });
  await t('clone after body', () => {
    const r = new Response('a');
    const b = r.body;
    const c = r.clone();
    return [b.locked, r.body === b, r.body.locked, c.body.locked, r.bodyUsed];
  });
  await t('body', () => { const r = new Response('a'); return [r.body === r.body, r.body.locked, new Response().body]; });
  await t('body after a read', async () => { const r = new Response('a'); await r.text(); return [r.body.locked, r.bodyUsed]; });
  await t('body, then a read', async () => { const r = new Response('a'); const b = r.body; const p = r.text(); return [b.locked, r.bodyUsed, await p]; });
  await t('cancel', async () => {
    const r = new Response('a');
    const out = [await r.body.cancel('x'), r.bodyUsed, r.body.locked];
    try { await r.text(); } catch (e) { out.push(err(e)); }
    return out;
  });
  await t('cancel, locked', async () => { const r = new Response('a'); const b = r.body; await r.text(); return b.cancel(); });
  await t('a stream as the body', async () => {
    const r = new Response('ab');
    const s = new Response(r.body, { status: 203 });
    return [s.body === r.body, H(s.headers), r.bodyUsed, await s.text(), r.bodyUsed];
  });
  await t('a locked stream', async () => { const r = new Response('ab'); const b = r.body; await r.text(); return new Response(b); });
  await t('a stream, no duplex', () => post({ body: new Response('q').body }));
  await t('a stream, duplex', () => half().text());
  await t('a stream, keepalive', () => half({ keepalive: true }));
  await t('a stream, no-cors', () => half({ mode: 'no-cors' }));
  await t('a stream, clone', async () => { const a = half(); const b = a.clone(); return [await a.text(), await b.text()]; });
  const all = { method: 'POST', body: 'q', headers: { x: '1' }, mode: 'same-origin', cache: 'reload', credentials: 'omit', redirect: 'error', referrer: 'http://r/', referrerPolicy: 'origin', integrity: 'i', keepalive: true };
  const members = ['url', 'method', 'mode', 'cache', 'credentials', 'redirect', 'referrer', 'referrerPolicy', 'integrity', 'keepalive', 'bodyUsed'];
  await t('a Request of a Request', async () => {
    const a = new Request('http://a/', all);
    const b = new Request(a);
    return [a.bodyUsed, ...members.map((k) => b[k]), H(b.headers), await b.text()];
  });
  await t('a Request of a Request and an init', async () => {
    const a = post({ body: 'q', headers: { x: '1' } });
    const b = new Request(a, { method: 'PUT', headers: { y: '2' }, body: 'w' });
    return [a.bodyUsed, b.method, H(b.headers), await b.text(), await a.text()];
  });
  await t('a Request with a body as GET', () => new Request(post({ body: 'q' }), { method: 'GET' }));
  await t('a Request as the init', () => { const b = new Request('http://b/', post({ body: 'q', headers: { x: '1' } })); return [b.url, b.method, H(b.headers)]; });
  await t('a Response as the init', () => {
    const a = new Response('q', { status: 201, statusText: 'S', headers: { x: '1', e: '' } });
    const b = new Response('w', a);
    b.headers.set('x', '2');
    return [b.status, b.statusText, H(b.headers), H(a.headers)];
  });
  await t('the clone of a subclass', () => { class R extends Response {} const c = new R('a').clone(); return [c instanceof R, c instanceof Response]; });
  await t('a subclass', async () => {
    class R extends Response { #n = 1; extra = 2; text() { return super.text().then((s) => `${s}${this.#n}${this.extra}`); } }
    const r = new R('a', { status: 201, headers: { b: '1' } });
    return [r.status, r.ok, H(r.headers), r.body.locked, await r.text(), r.bodyUsed, Object.keys(r)];
  });
  await t('a subclass of Request', async () => {
    class Q extends Request { constructor(u) { super(u, all); this.n = 1; } }
    const q = Object.freeze(new Q('http://a/'));
    const out = members.map((k) => q[k]);
    return [...out, H(q.headers), q.headers === q.headers, await q.text(), q.bodyUsed, H(new Request('http://b/', new Q('http://a/')).headers)];
  });
  const values = [['mode', 'navigate'], ['mode', 'x'], ['mode', 5], ['cache', 'only-if-cached'], ['cache', 'x'], ['credentials', 'x'], ['redirect', 'x'], ['referrer', 'no url'], ['referrer', ''], ['referrer', 'http://u:p@h/'], ['referrer', 'about:client'], ['referrerPolicy', 'x'], ['duplex', 'full'], ['priority', 'x'], ['priority', null], ['window', {}], ['window', null], ['integrity', Symbol('i')], ['keepalive', 0], ['keepalive', 'a'], ['signal', null], ['mode', null], ['mode', 'no-cors']];
  for (const [k, v] of values) await t(`${k} ${String(v)}`, () => { const r = new Request('http://a/', { [k]: v }); return members.map((k) => r[k]); });
  await t('only-if-cached', () => new Request('http://a/', { cache: 'only-if-cached', mode: 'same-origin' }).cache);
  await t('no-cors PUT', () => new Request('http://a/', { method: 'PUT', mode: 'no-cors' }));
  for (const args of [[], [undefined], [null], [{ a: 1 }], ['s'], [{ a: 1 }, { status: 201, headers: { 'content-type': 'q' } }], [{ a: 1 }, { status: 204 }], [{ toJSON() { return 5; } }], [Symbol('a')], [() => 1], [{ a: 1 }, null], [{ a: 1 }, { headers: { b: '1' } }], [{ a: 1 }, 5]]) {
    await t('Response.json', async () => { const r = Response.json(...args); return [r.status, H(r.headers), await r.text()]; });
  }
  for (const C of [Response, Request]) {
    for (const m of ['text', 'json', 'arrayBuffer', 'bytes', 'clone']) await t(`${C.name} ${m}, wrong this`, () => C.prototype[m].call({}));
    for (const [m, { get }] of Object.entries(Object.getOwnPropertyDescriptors(C.prototype))) {
      if (get && m !== 'signal') await t(`${C.name} ${m}, wrong this`, () => get.call({}));
    }
  }
  await t('a thenable from JSON', async () => Object.keys(await new Response('{"then":1}').json()));
  await t('a body that throws', () => new Response({ toString() { throw new RangeError('t'); } }));
  await t('a large body', async () => { const s = `${'x'.repeat(1e5)}\u00e9`; const r = new Response(s); return (await r.clone().bytes()).length + (await r.text()).length; });
})();
