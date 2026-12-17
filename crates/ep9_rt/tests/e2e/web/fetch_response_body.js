// The body readers of Response (R40 W2-1): text, json, arrayBuffer and bytes on each body kind;
// the BOM and lone surrogates; the copy at construction; the errors of a used body; the body
// handle (res.body) shared by new Response(res.body, res); clone. The output does not depend on
// how many jobs a read takes (each step awaits its own read).
const show = (v) => JSON.stringify(v);
const err = (e) => [e.name, e.code, show(e.message)].join(' ');
const bytesOf = (v) => show(Array.from(new Uint8Array(v)));
async function read(label, make, how) {
  const r = make();
  try {
    const v = await r[how]();
    let out;
    if (how === 'arrayBuffer') out = `${Object.prototype.toString.call(v)} ${bytesOf(v)}`;
    else if (how === 'bytes') out = `${Object.prototype.toString.call(v)} ${v.byteLength === v.buffer.byteLength} ${bytesOf(v)}`;
    else out = show(v);
    print(label, how, out, r.bodyUsed);
  } catch (e) {
    print(label, how, how === 'json' ? e.name : err(e), r.bodyUsed);
  }
}
(async () => {
  const kinds = [
    ['string', () => new Response('héllo €')],
    ['empty', () => new Response('')],
    ['null', () => new Response(null)],
    ['u8', () => new Response(new Uint8Array([104, 105, 0xc3, 0xa9]))],
    ['u16', () => new Response(new Uint16Array([0x6968]))],
    ['sub view', () => new Response(new Uint8Array([1, 104, 105, 2]).subarray(1, 3))],
    ['array buffer', () => new Response(new Uint8Array([0x7b, 0x7d]).buffer)],
    ['data view', () => new Response(new DataView(new Uint8Array([9, 0x5b, 0x5d, 9]).buffer, 1, 2))],
    ['search params', () => new Response(new URLSearchParams({ a: 'b c', 'é': '&' }))],
    ['json text', () => new Response('{"a":[1,"é"]}')],
    ['bad json', () => new Response('{')],
    ['number', () => new Response(12)],
  ];
  for (const [label, make] of kinds) {
    for (const how of ['text', 'json', 'arrayBuffer', 'bytes']) await read(label, make, how);
  }
  // The BOM (undici strips 2: its own step, then the decoder's) and lone surrogates.
  for (const s of ['\ufeffabc', '\ufeff\ufeffabc', '\ufeff\ufeff\ufeffabc', 'a\ufeffb', 'a\ud800b', '\udc00', '😀']) {
    const t = await new Response(s).text();
    const b = await new Response(new TextEncoder().encode(s)).text();
    print('text of', show(s), show(t), show(b), (await new Response(s).bytes()).length);
  }
  print('bad bytes', show(await new Response(new Uint8Array([0xef, 0xbb])).text()), show(await new Response(new Uint8Array([0xff, 0x41, 0xc3])).text()));
  print('json BOM', show(await new Response('\ufeff\ufeff[1]').json()));
  // Bytes are copied at construction.
  const src = new Uint8Array([97, 98]);
  const r1 = new Response(src);
  src[0] = 122;
  print('copy', await r1.text());
  const ab = new ArrayBuffer(2);
  const r2 = new Response(ab);
  new Uint8Array(ab)[1] = 120;
  print('copy of a buffer', show(await r2.text()));
  // The readers give new objects each time.
  const rb = new Response(new Uint8Array([1, 2]));
  const c = rb.clone();
  const x1 = await rb.bytes();
  const x2 = await c.bytes();
  x1[0] = 9;
  print('own bytes', bytesOf(x1), bytesOf(x2));
  // A used body.
  const u = new Response('once');
  print('first', await u.text(), u.bodyUsed);
  for (const how of ['text', 'json', 'arrayBuffer', 'bytes']) {
    try {
      await u[how]();
    } catch (e) {
      print('again', how, err(e));
    }
  }
  try {
    u.clone();
  } catch (e) {
    print('clone used', err(e));
  }
  const nb = new Response(null);
  print('null twice', show(await nb.text()), show(await nb.text()), nb.bodyUsed);
  // The handle: one object per body, shared by new Response(r.body, r).
  const r = new Response('hi', { status: 201, headers: { 'X-A': '1' } });
  const b = r.body;
  print('handle', Object.prototype.toString.call(b), b === r.body, b.locked, r.bodyUsed);
  const r3 = new Response(b, r);
  print('shared', r3.status, show([...r3.headers]), r3.body === b, r.bodyUsed, r3.bodyUsed);
  print('read the copy', await r3.text(), r.bodyUsed, r3.bodyUsed, b.locked);
  try {
    await r.text();
  } catch (e) {
    print('first one', err(e));
  }
  try {
    new Response(b);
  } catch (e) {
    print('used handle', err(e));
  }
  const r4 = new Response('x');
  await r4.text();
  try {
    new Response(r4.body);
  } catch (e) {
    print('used body handle', err(e), r4.body.locked);
  }
  print('null handle', new Response(null).body, new Response().body);
  // clone: both read the same bytes; a clone after a read of res.body gives a new handle.
  const c1 = new Response('abc');
  const h1 = c1.body;
  const c2 = c1.clone();
  print('clone', await c1.text(), await c2.text(), c1.body === h1, c2.body === h1);
  const c3 = new Response('def');
  const c4 = c3.clone();
  print('clone read', await c4.text(), c3.bodyUsed, await c3.text());
  // Wrong receivers: a rejected promise, not a throw.
  const p = Response.prototype.text.call({});
  print('wrong receiver', p instanceof Promise);
  try {
    await p;
  } catch (e) {
    print('wrong receiver', err(e));
  }
})();
