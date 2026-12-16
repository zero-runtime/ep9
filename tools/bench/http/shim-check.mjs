#!/usr/bin/env node
// ep9 code (R40 W4-0): the shim check. It runs a fixed list of operations of the R40 3.3 API on
// Headers, Request and Response and prints one line per operation: "<n> <what>: <result>".
//
//   <engine> shim-check.mjs native    the engine's own classes (node: the expected text)
//   <engine> shim-check.mjs shim      the classes of shim.mjs
//
// `node shim-check.mjs native` is the expected text; node + shim and ep9rt + shim must print the
// same text (scripts/http-bench-check.sh). Only operations where WHATWG and the shim agree are in
// the list (the shim's url and lazy headers are F6 and F1 forms: every url here is normal).
// Exit: 0 ok, 2 usage, 3 no native Request.
const mode = process.argv[2];
if (mode !== 'native' && mode !== 'shim') {
  process.stderr.write('usage: shim-check.mjs <native|shim>\n');
  process.exitCode = 2;
} else if (mode === 'native' && typeof globalThis.Request !== 'function') {
  process.stderr.write('shim-check: no native Request\n');
  process.exitCode = 3;
} else {
  if (mode === 'shim') (await import('./shim.mjs')).install(globalThis);
  await run();
}

function show(v) {
  if (v === null) return 'null';
  if (v === undefined) return 'undefined';
  if (typeof v === 'string') return JSON.stringify(v);
  if (v instanceof ArrayBuffer) return `ArrayBuffer(${v.byteLength}) [${[...new Uint8Array(v)].join(',')}]`;
  if (Array.isArray(v)) return `[${v.map(show).join(', ')}]`;
  if (typeof v === 'object') return JSON.stringify(v);
  return String(v);
}

async function run() {
  let n = 0;
  const out = [];
  const line = (what, v) => out.push(`${++n} ${what}: ${v}`);
  const op = async (what, fn) => {
    try {
      line(what, show(await fn()));
    } catch (e) {
      line(what, `throws ${e?.constructor?.name}`);
    }
  };
  const pairs = (h) => [...h].map(([k, v]) => `${k}=${v}`);

  // Headers
  await op('Headers() pairs', () => pairs(new Headers()));
  await op('Headers(record) pairs', () => pairs(new Headers({ B: '2', a: ' 1 ', 'X-Y': 'z' })));
  await op('Headers(pairs) pairs', () => pairs(new Headers([['b', '2'], ['A', '1'], ['a', '3']])));
  await op('Headers(Headers) pairs', () => pairs(new Headers(new Headers({ q: '1' }))));
  await op('Headers(bad pair)', () => new Headers([['a']]));
  await op('Headers(bad name)', () => new Headers({ 'a b': '1' }));
  await op('Headers(bad value)', () => new Headers({ a: 'x\ny' }));
  await op('Headers(null)', () => new Headers(null));
  await op('append and get', () => {
    const h = new Headers();
    h.append('Accept', 'a');
    h.append('accept', 'b');
    return h.get('ACCEPT');
  });
  await op('get missing', () => new Headers().get('x'));
  await op('set replaces', () => {
    const h = new Headers({ a: '1' });
    h.set('A', '2');
    return pairs(h);
  });
  await op('has, delete', () => {
    const h = new Headers({ a: '1', b: '2' });
    h.delete('A');
    return [h.has('a'), h.has('B'), pairs(h)];
  });
  await op('set-cookie list', () => {
    const h = new Headers();
    h.append('Set-Cookie', 'a=1');
    h.append('set-cookie', 'b=2');
    h.append('x', '1');
    return [pairs(h), h.get('set-cookie'), h.getSetCookie()];
  });
  await op('set-cookie set and delete', () => {
    const h = new Headers();
    h.append('set-cookie', 'a=1');
    h.set('set-cookie', 'c=3');
    const one = h.getSetCookie();
    h.delete('Set-Cookie');
    return [one, h.getSetCookie(), h.has('set-cookie')];
  });
  await op('keys, values, entries', () => {
    const h = new Headers({ b: '2', a: '1' });
    return [[...h.keys()], [...h.values()], [...h.entries()].map((p) => p.join('='))];
  });
  await op('forEach', () => {
    const h = new Headers({ b: '2', a: '1' });
    const seen = [];
    h.forEach(function (v, k, o) {
      seen.push(`${k}=${v} ${o === h} ${this.t}`);
    }, { t: 'T' });
    return seen;
  });

  // Response
  await op('Response() status ok statusText body', () => {
    const r = new Response();
    return [r.status, r.ok, r.statusText, r.body === null, r.bodyUsed, pairs(r.headers)];
  });
  await op('Response(string) text', async () => {
    const r = new Response('Hi');
    return [pairs(r.headers), r.body === null, await r.text(), r.bodyUsed];
  });
  await op('Response(string, content-type) headers', () => pairs(new Response('x', { headers: { 'Content-Type': 'text/html' } }).headers));
  await op('Response(json string) json', async () => new Response('{"a":[1,2]}', { status: 201 }).json());
  await op('Response(bad json) json', async () => new Response('{').json());
  await op('Response(ArrayBuffer) arrayBuffer', async () => {
    const r = new Response(new Uint8Array([104, 105]).buffer);
    return [pairs(r.headers), await r.arrayBuffer()];
  });
  await op('Response(Uint8Array view) text', async () => new Response(new Uint8Array([0, 104, 105, 0]).subarray(1, 3)).text());
  await op('Response(string) arrayBuffer', async () => new Response('hé').arrayBuffer());
  await op('Response(null, init) fields', () => {
    const r = new Response(null, { status: 404, statusText: 'Not Found', headers: { a: '1' } });
    return [r.status, r.ok, r.statusText, pairs(r.headers)];
  });
  await op('Response status undefined', () => new Response(null, { status: undefined }).status);
  await op('Response status 600', () => new Response(null, { status: 600 }));
  await op('Response status 199', () => new Response(null, { status: 199 }));
  await op('Response(string, 204)', () => new Response('x', { status: 204 }));
  await op('Response(null, 204)', () => new Response(null, { status: 204 }).status);
  await op('Response read twice', async () => {
    const r = new Response('a');
    await r.text();
    return r.text();
  });
  await op('Response(other.body, other)', async () => {
    const a = new Response('body', { status: 201, statusText: 'C', headers: { x: '1' } });
    const b = new Response(a.body, a);
    b.headers.set('y', '2');
    return [b.status, b.statusText, pairs(a.headers), pairs(b.headers), await b.text(), a.bodyUsed, b.bodyUsed];
  });
  await op('Response(used body)', async () => {
    const a = new Response('x');
    await a.text();
    return new Response(a.body);
  });
  await op('Response headers is a copy', () => {
    const h = new Headers({ a: '1' });
    const r = new Response(null, { headers: h });
    h.set('b', '2');
    return [pairs(r.headers), r.headers === h];
  });

  // Request
  await op('Request(url) fields', () => {
    const r = new Request('http://localhost/a?b=1');
    return [r.method, r.url, pairs(r.headers), r.body === null, r.bodyUsed];
  });
  await op('Request method names', () => ['get', 'Post', 'delete', 'patch', 'OPTIONS', 'Head', 'put'].map((m) => new Request('http://localhost/', { method: m }).method));
  await op('Request CONNECT', () => new Request('http://localhost/', { method: 'CONNECT' }));
  await op('Request GET with body', () => new Request('http://localhost/', { method: 'GET', body: 'x' }));
  await op('Request POST json', async () => {
    const r = new Request('http://localhost/json', { method: 'POST', body: '{"hello":"world"}', headers: { 'content-type': 'application/json' } });
    return [pairs(r.headers), r.headers.get('Content-Type'), await r.json(), r.bodyUsed];
  });
  await op('Request POST text default type', async () => {
    const r = new Request('http://localhost/', { method: 'POST', body: 'abc' });
    return [pairs(r.headers), await r.text()];
  });
  await op('Request arrayBuffer', async () => new Request('http://localhost/', { method: 'PUT', body: new Uint8Array([1, 2, 3]) }).arrayBuffer());
  await op('Request clone', async () => {
    const r = new Request('http://localhost/c', { method: 'POST', body: 'x', headers: { a: '1' } });
    const c = r.clone();
    return [c.method, c.url, pairs(c.headers), await c.text(), await r.text(), r.bodyUsed];
  });
  await op('Request clone of used', async () => {
    const r = new Request('http://localhost/', { method: 'POST', body: 'x' });
    await r.text();
    return r.clone();
  });
  await op('Request(Request, init)', () => {
    const a = new Request('http://localhost/r', { headers: { a: '1' } });
    const b = new Request(a, { method: 'DELETE' });
    return [b.method, b.url, pairs(b.headers)];
  });

  process.stdout.write(out.join('\n') + '\n');
}
