// The forms of a HeadersInit record, a body and a sorted view that one host call takes, next to the
// forms that the JS steps take (web/fetch/list.rs, web/fetch/body.rs): both give node's results, the
// same order of user code and the same errors.
const show = (v) => JSON.stringify(v);
const log = [];
const t = (label, f) => {
  log.length = 0;
  let r;
  try { r = f(); } catch (e) { r = `${e.name}: ${e.message}`; }
  print(label, r, log.join());
};
const all = (h) => show([...h]);
const H = (init) => all(new Headers(init));
const R = (body, init) => { const r = new Response(body, init); return `${r.status} ${all(r.headers)}`; };

// Records of string data properties.
t('names', () => H({ 'X-Id': '1', accept: ' a ', 'Content-Type': 'text/html' }));
t('2 forms of a name', () => H({ B: '1', b: '2', a: '3' }));
t('set-cookie', () => H({ 'Set-Cookie': 'b=1', 'set-cookie': 'a=2', cookie: 'x', Cookie: 'y' }));
t('empty record', () => H({}));
t('null prototype', () => H({ __proto__: null, a: '1' }));
t('inherited', () => H({ __proto__: { b: '2' }, a: '1' }));
t('not enumerable', () => H(Object.defineProperty({ a: '1' }, 'b', { value: '2' })));
t('frozen', () => H(Object.freeze({ a: '1' })));
t('deleted', () => { const o = { a: '1', b: '2', c: '3' }; delete o.b; return H(o); });
t('index keys', () => H({ b: '1', 2: 'two', 1: 'one' }));
t('__proto__', () => H(JSON.parse('{"a":"1","__proto__":"2"}')));
t('empty value', () => H({ a: '', b: '  ', c: '1' }));
t('Latin-1 value', () => H({ a: '\u00e9' }));
class Private { #a = 1; b = '2'; get a() { return this.#a; } }
t('private name', () => H(new Private()));
for (const n of [15, 16, 17, 40]) {
  const o = {};
  for (let i = n; i > 0; i--) o[`N${i}`] = `v${i}`;
  t(`${n} fields`, () => H(o));
  t(`${n} fields and a type`, () => R('x', { headers: o }));
}
// Records that the JS steps take.
t('getter', () => H({ a: '1', get b() { log.push('get b'); return '2'; }, c: '3' }));
t('getter and a bad name', () => H({ 'a b': '1', get b() { log.push('get b'); return '2'; } }));
t('getter and a bad value', () => H({ a: '1\n2', get b() { log.push('get b'); return '2'; } }));
t('symbol key', () => H({ a: '1', [Symbol('s')]: '2' }));
t('symbol value', () => H({ a: Symbol('s') }));
t('other values', () => H({ a: 1, b: null, c: undefined, d: true, e: { toString() { log.push('toString'); return 'e'; } } }));
t('wide name', () => H({ '\u0100': '1' }));
t('wide value', () => H({ a: 'x\u0100' }));
t('bad name', () => H({ 'a b': '1' }));
t('empty name', () => H({ '': '1' }));
t('bad value', () => H({ a: '1\0' }));
t('proxy', () => H(new Proxy({ a: '1' }, {})));
t('function', () => H(Object.assign(() => 1, { a: '1' })).replace(/\["(length|name)",[^\]]*\],?/g, ''));

// The content type of a body.
t('no init', () => R('x'));
t('empty string', () => R(''));
t('type given', () => R('x', { headers: { 'Content-Type': 'a/b' } }));
t('type not given', () => R('x', { headers: { 'X-Id': '1' } }));
t('no headers', () => R('x', { status: 201 }));
t('undefined headers', () => R('x', { headers: undefined }));
t('null body', () => R(null, { headers: { a: '1' } }));
t('bytes', () => R(new Uint8Array(2), { headers: { a: '1' } }));
t('URLSearchParams', () => R(new URLSearchParams('a=1')));
t('URLSearchParams and a record', () => R(new URLSearchParams('a=1'), { headers: { a: '1' } }));
t('URLSearchParams and a type', () => R(new URLSearchParams('a=1'), { headers: { 'content-type': 'a/b' } }));
t('an object body', () => R({ toString() { log.push('toString'); return 'x'; } }, { get headers() { log.push('headers'); return { a: '1' }; } }));
t('Headers', () => R('x', { headers: new Headers({ a: '1' }) }));
t('json', () => { const r = Response.json({ a: 1 }); return `${r.status} ${all(r.headers)}`; });
t('json and a record', () => { const r = Response.json([1], { status: 201, headers: { a: '1' } }); return `${r.status} ${all(r.headers)}`; });
t('json and a type', () => all(Response.json(1, { headers: { 'content-type': 'a/b' } }).headers));
t('json in a getter of json', () => {
  let inner;
  const r = Response.json('outer', { get status() { inner = Response.json('inner'); return 202; } });
  r.text().then((a) => inner.text().then((b) => print('json texts', a, b)));
  return `${r.status} ${inner.status}`;
});
t('Headers in a getter', () => R('x', {
  get headers() { return { get [Symbol.iterator]() { new Headers({ 'content-type': 'q' }); return undefined; }, a: '1' }; },
}));

// The order of user code and of the checks.
const steps = (over) => ({
  get headers() { log.push('headers'); return over.headers; },
  get status() { log.push('status'); return over.status; },
  get statusText() { log.push('statusText'); return over.statusText; },
});
t('order', () => R('x', steps({ headers: { a: '1' }, status: 201, statusText: 'q' })));
t('bad header, bad status', () => R('x', steps({ headers: { 'a b': '1' }, status: 99 })));
t('bad header, bad text', () => R('x', steps({ headers: { 'a b': '1' }, statusText: 'a\nb' })));
t('bad header, null-body status', () => R('x', steps({ headers: { 'a b': '1' }, status: 204 })));
t('null-body status', () => R('x', steps({ headers: { a: '1' }, status: 204 })));
t('null-body status, no body', () => R(null, steps({ status: 204 })));
t('init is a number', () => R('x', 1));
t('init is a symbol', () => { try { return R('x', Symbol('s')); } catch (e) { return e.name; } });
t('init is null', () => R('x', null));
t('init is a function', () => R('x', () => 1));
t('init is a Response', () => R('x', new Response(null, { status: 404, headers: { b: '1' } })));
String.prototype[Symbol.asyncIterator] = undefined;
t('asyncIterator undefined', () => R('x'));
delete String.prototype[Symbol.asyncIterator];

// The sorted view.
const pairs = [];
for (let i = 0; i < 40; i++) pairs.push([`n${(i * 7) % 20}`, `${i}`]);
t('sort 5', () => H(pairs.slice(0, 5)));
t('sort 32', () => H(pairs.slice(0, 32)));
t('sort 33', () => H(pairs.slice(0, 33)));
t('sort 40', () => H(pairs));
t('sort of cookies', () => H([['set-cookie', 'b'], ['x', '1'], ['cookie', '1'], ['set-cookie', 'a'], ['cookie', '2'], ['a', ''], ['a', '']]));
t('keys and values', () => { const h = new Headers([['b', '1'], ['a', '2'], ['b', '3']]); return show([[...h.keys()], [...h.values()], [...h.entries()]]); });
t('a change in a loop', () => {
  const h = new Headers([['b', '1'], ['d', '2']]);
  const seen = [];
  for (const [k, v] of h) {
    seen.push(k + v);
    if (k === 'b') h.append('c', '3');
    if (k === 'c') h.delete('b');
  }
  return show(seen);
});
t('a change in forEach', () => {
  const h = new Headers([['b', '1'], ['d', '2']]);
  const seen = [];
  h.forEach((v, k, self) => { seen.push(k + v + (self === h)); if (k === 'b') h.set('a', '0'); });
  return show(seen);
});
t('pairs are new arrays', () => {
  const h = new Headers({ a: '1' });
  for (const p of h) p[1] = 'changed';
  return all(h);
});
t('many sets', () => {
  const h = new Headers();
  for (let i = 0; i < 50; i++) h.set(`K${i % 20}`, `${i}`);
  h.append('k3', 'more');
  const copy = new Headers(h);
  h.set('K3', 'one');
  h.delete('k4');
  copy.append('z', '1');
  return `${all(h)} ${all(copy)}`;
});

// The text and the bytes of a body.
(async () => {
  const sab = new Uint8Array(new SharedArrayBuffer(2));
  const text = async (label, make) => {
    const out = [];
    for (const how of ['text', 'arrayBuffer']) {
      try {
        const v = await make()[how]();
        out.push(typeof v === 'string' ? show(v) : show([...new Uint8Array(v)]));
      } catch (e) {
        out.push(`${e.name}: ${e.message}`);
      }
    }
    print('text of', label, ...out);
  };
  await text('BOM', () => new Response('\ufeffa'));
  await text('2 BOM', () => new Response('\ufeff\ufeffa'));
  await text('3 BOM', () => new Response('\ufeff\ufeff\ufeffa'));
  await text('BOM inside', () => new Response('a\ufeff'));
  await text('a lone surrogate', () => new Response('a\ud800b'));
  await text('a pair', () => new Response('\ud83d\ude00'));
  await text('Latin-1', () => new Response('\u00e9\u00ff'));
  await text('a rope', () => new Response('x'.repeat(20) + show(pairs).slice(0, 20)));
  await text('BOM bytes', () => new Response(new Uint8Array([239, 187, 191, 239, 187, 191, 97])));
  await text('bad bytes', () => new Response(new Uint8Array([97, 255, 226, 130, 98])));
  await text('no bytes', () => new Response(new Uint8Array(0)));
  await text('a buffer', () => new Response(new Uint8Array([97, 98]).buffer));
  await text('a view of 2 bytes', () => new Response(new Uint16Array([0x6261, 0x6463]).subarray(1)));
  await text('a DataView', () => new Response(new DataView(new Uint8Array([97, 98, 99]).buffer, 1, 1)));
  await text('an empty DataView', () => new Response(new DataView(new ArrayBuffer(4), 2, 0)));
  await text('shared bytes', () => new Response(sab));
  await text('a string object', () => new Response(new String('s')));
  const u = new Uint8Array([97, 98, 99]);
  const r = new Response(u, { get status() { u[0] = 120; return 200; } });
  u[1] = 121;
  print('the copy is made after the init', await r.text());
  const gone = new Uint8Array([1, 2]);
  structuredClone(gone.buffer, { transfer: [gone.buffer] });
  await text('a detached view', () => new Response(gone));
  await text('a detached buffer', () => new Response(gone.buffer));
  print('decode of a detached view', show(new TextDecoder().decode(gone)), show(new TextDecoder().decode(gone.buffer)));
  const req = new Request('http://h/', { method: 'POST', body: '{"a":"\u20ac"}' });
  print('request json', show(await req.json()), req.headers.get('content-type'));
})();
