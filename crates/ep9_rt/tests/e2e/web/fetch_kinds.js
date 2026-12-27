// stress-every: 13
// A member that a program puts back as another kind of property (the same function as a getter, or as a
// value), and values that a member of the program gives where undici does not convert them.
const swap = async (o, key, d, f) => {
  const old = Object.getOwnPropertyDescriptor(o, key);
  Object.defineProperty(o, key, { configurable: true, ...d });
  try { return await f(); } finally { Object.defineProperty(o, key, old); }
};
const t = async (name, f) => {
  let r;
  try { r = JSON.stringify(await f()); } catch (e) { r = `${e.name}: ${e.message}`; }
  print(name, r);
};
const H = (h) => [...h].join(';');
const { entries } = Headers.prototype;
const getter = (key) => Object.getOwnPropertyDescriptor(Response.prototype, key).get;
const made = new Headers({ a: '1' });
const inits = {
  array: () => new Headers([['a', '1']]),
  headers: () => new Headers(made),
  record: () => new Headers({ a: '1' }),
  'init of a Response': () => new Response(null, { headers: [['a', '1']] }).headers,
  'Response as the init': () => new Response(null, new Response(null, { headers: { a: '1' } })).headers,
  'Response with headers as the init': () => { const r = new Response(null, { headers: { a: '1' } }); r.headers; return new Response(null, r).headers; },
  'init of a Request': () => new Request('http://a/', { headers: [['a', '1']] }).headers,
};
(async () => {
  for (const [name, f] of Object.entries(inits)) {
    await t(`entries as a getter, ${name}`, async () => H(await swap(Headers.prototype, 'entries', { get: entries }, f)));
    await t(`entries as a value again, ${name}`, async () => H(await swap(Headers.prototype, 'entries', { value: entries }, f)));
    await t(`@@iterator as a getter, ${name}`, async () => H(await swap(Headers.prototype, Symbol.iterator, { get: entries }, f)));
  }
  for (const key of ['headers', 'status', 'statusText']) {
    const get = getter(key);
    const init = new Response('a', { status: 201, statusText: 'S', headers: { a: '1' } });
    const read = (r) => [r.status, r.statusText, H(r.headers)];
    if (key === 'statusText') {
      // (the text of the getter is a statusText in one runtime and none in another)
      const given = (make) => async () => {
        try { return (await swap(Response.prototype, key, { value: get }, make)).statusText === 'S'; } catch { return false; }
      };
      await t('is statusText still S when its getter is a value, new Response', given(() => new Response(null, init)));
      await t('is statusText still S when its getter is a value, Response.json', given(() => Response.json(1, init)));
      await t('statusText as a getter again', () => swap(Response.prototype, key, { get }, () => read(new Response(null, init))));
      continue;
    }
    // (the getter that is a value now would be a member of `r` too)
    const show = (r) => swap(Response.prototype, key, { get }, () => read(r));
    await t(`${key} as a value, new Response`, () => swap(Response.prototype, key, { value: get }, () => show(new Response(null, init))));
    await t(`${key} as a value, Response.json`, () => swap(Response.prototype, key, { value: get }, () => show(Response.json(1, init))));
    await t(`${key} as a getter again`, () => swap(Response.prototype, key, { get }, () => show(new Response(null, init))));
  }

  // JSON.parse gives a promise: the promise of json() is a new one.
  const parsed = async (make) => {
    const old = JSON.parse;
    let given;
    JSON.parse = () => (given = make());
    let p;
    try { p = new Response('1').json(); } catch (e) { JSON.parse = old; return ['thrown at once', String(e)]; }
    const r = await p.then((v) => [p === given, 'ok', v], (e) => [p === given, 'no', String(e)]);
    JSON.parse = old;
    return r;
  };
  await t('json, a promise', () => parsed(() => Promise.resolve(5)));
  await t('json, a rejected promise', () => parsed(() => Promise.reject(new Error('x'))));
  await t('json, a promise with a constructor that throws', () => parsed(() => Object.defineProperty(Promise.resolve(5), 'constructor', { get() { throw new Error('constructor'); } })));
  await t('json, a promise with a then that throws', () => parsed(() => Object.defineProperty(Promise.resolve(5), 'then', { get() { throw new Error('then'); } })));
  await t('json, a promise with its own then', () => parsed(() => Object.assign(Promise.resolve(5), { then: (f) => f(6) })));
  await t('json, a promise of a subclass', () => parsed(() => (class P extends Promise {}).resolve(7)));
  await t('json, a thenable', () => parsed(() => ({ then: (f) => f(8) })));
  await t('json, how often constructor is read', async () => {
    let reads = 0;
    const r = await parsed(() => Object.defineProperty(Promise.resolve(5), 'constructor', { get() { reads++; return Promise; } }));
    return [reads, r];
  });

  // What toString() of a URLSearchParams gives is the source, with no conversion.
  const usp = (v) => { const u = new URLSearchParams('q=1'); u.toString = () => v; return u; };
  const never = Symbol('never');
  const settled = (p) => Promise.race([p, new Promise((resolve) => setTimeout(resolve, 20, never))]).then((v) => (v === never ? 'not settled' : v));
  const bytes = new Uint8Array([9, 65, 66, 9]).subarray(1, 3);
  const values = {
    text: 'a=\u20ac', empty: '', surrogate: 'a\ud800', bytes, Buffer: Buffer.from('AB'), 'no bytes': new Uint8Array(0),
    shared: new Uint8Array(new SharedArrayBuffer(2)).fill(67), clamped: new Uint8ClampedArray([65]), number: 5,
    ArrayBuffer: new ArrayBuffer(2), 'null': null, 'undefined': undefined, String: new String('a'),
    object: { toString() { print('converted'); return 'x'; } }, symbol: Symbol('s'),
  };
  for (const [name, v] of Object.entries(values)) {
    await t(`toString gives ${name}`, async () => {
      const r = new Response(usp(v));
      const c = r.clone();
      const used = r.bodyUsed;
      const text = await settled(r.text());
      return [text, used, r.bodyUsed, r.headers.get('content-type'), await settled(c.bytes()).then((b) => (typeof b === 'string' ? b : [...b]))];
    });
  }
  await t('bytes are read at once', async () => {
    const b = new Uint8Array([65, 66]);
    const r = new Request('http://a/', { method: 'POST', body: usp(b) });
    b[0] = 90;
    return r.text();
  });
  await t('a body with no end is used', async () => {
    const r = new Response(usp(5));
    r.text();
    return r.text();
  });

  // More names than undici sorts by itself, in 3 orders; names with a long common start.
  const names = Array.from({ length: 70 }, (_, i) => `${'n'.repeat(i % 3 === 0 ? 300 : 3)}-${(i * 37) % 70}`);
  for (const [order, list] of Object.entries({ mixed: names, sorted: [...names].sort(), back: [...names].sort().reverse() })) {
    await t(`70 names, ${order}`, () => {
      const h = new Headers(list.map((n, i) => [n, String(i)]));
      for (const n of list.slice(0, 40)) h.append(n.toUpperCase(), 'again');
      h.append('set-cookie', 'b'); h.append('set-cookie', 'a');
      const keys = [...h.keys()];
      return [keys.length, keys.join() === [...new Set([...list].sort())].concat('set-cookie', 'set-cookie').sort().join(), H(h).length, h.get(list[1]), H(new Headers(h)) === H(h)];
    });
  }
})();
