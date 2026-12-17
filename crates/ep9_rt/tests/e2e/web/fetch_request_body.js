// The bodies of Request (R40 W2-1): POST bodies of each kind, the default content types, the
// readers, the used-body errors, new Request(request) moves the body, clone.
const show = (v) => JSON.stringify(v);
const err = (e) => [e.name, e.code, show(e.message)].join(' ');
const post = (body, more) => new Request('http://a/p', { method: 'POST', body, ...more });
(async () => {
  for (const [label, body] of [
    ['string', 'a=1'],
    ['json', '{"k":[1,2]}'],
    ['bytes', new Uint8Array([0x7b, 0x7d])],
    ['buffer', new Uint8Array([0x5b, 0x5d]).buffer],
    ['search params', new URLSearchParams('x=1&y=%20')],
    ['number', 7],
    ['empty', ''],
  ]) {
    const q = post(body);
    print(label, show(q.headers.get('content-type')), q.body === null, show(await q.clone().text()), show(await q.clone().bytes().then((b) => b.length)));
    try {
      print(label, 'json', show(await q.json()), q.bodyUsed);
    } catch (e) {
      print(label, 'json', e.name, q.bodyUsed);
    }
  }
  const typed = post('x', { headers: { 'Content-Type': 'application/json' } });
  print('own type', show([...typed.headers]));
  const nul = post(null);
  print('null body', nul.body, show(await nul.text()), nul.bodyUsed);
  const und = new Request('http://a/', { method: 'PUT' });
  print('no body', und.body, show(await und.arrayBuffer().then((b) => b.byteLength)));
  // Used bodies.
  const q = post('once');
  print('first', await q.text(), q.bodyUsed);
  try {
    await q.text();
  } catch (e) {
    print('again', err(e));
  }
  try {
    q.clone();
  } catch (e) {
    print('clone used', err(e));
  }
  try {
    new Request(q);
  } catch (e) {
    print('copy used', err(e));
  }
  print('copy used with a new body', await new Request(q, { body: 'new' }).text());
  // new Request(request) moves the body.
  const a = post('moved', { headers: { 'X-M': '1' } });
  const b = new Request(a);
  print('move', a.bodyUsed, b.bodyUsed, b.method, show([...b.headers]));
  print('moved text', await b.text());
  try {
    await a.text();
  } catch (e) {
    print('source after move', err(e));
  }
  const g = post('g');
  try {
    new Request(g, { method: 'GET' });
  } catch (e) {
    print('to GET', err(e), g.bodyUsed);
  }
  // clone: both read the same text.
  const c = post('both');
  const c2 = c.clone();
  print('clone', await c.text(), await c2.text());
  // A Request as the init of a new Request: its method, headers and body come along.
  const src = post('x', { headers: { 'X-A': '1' } });
  try {
    const r = new Request('http://b.test/', src);
    print('init is a request', r.method, r.url, show([...r.headers]), src.bodyUsed, r.bodyUsed);
    print('init is a request text', await r.text(), src.bodyUsed, r.bodyUsed);
  } catch (e) {
    print('init is a request', err(e));
  }
  try {
    const r = new Request('http://b.test/', new Request('http://a.test/', { cache: 'no-store', mode: 'same-origin' }));
    print('init is a GET request', r.method, r.url, r.cache, r.mode, r.body === null);
  } catch (e) {
    print('init is a GET request', err(e));
  }
  // A Response body handle as a request body: undici needs duplex.
  const h = new Response('from a response').body;
  try {
    post(h);
  } catch (e) {
    print('handle no duplex', err(e));
  }
  print('handle with duplex', await post(h, { duplex: 'half' }).text());
  // Wrong receivers.
  try {
    await Request.prototype.json.call(new Response('1'));
  } catch (e) {
    print('wrong receiver', err(e));
  }
})();
