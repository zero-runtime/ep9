// HONO-SET 52: the first argument of app.request: a path, a path with no slash at the start, a
// full URL, a URL object, a Request, a Request with an init; the host and the query of each; an
// init that the Request constructor refuses.
import { Hono } from 'hono';
import { printResponse } from './lib/show.mjs';

const app = new Hono();
app.all('*', async (c) =>
  c.json({
    method: c.req.method,
    url: c.req.url,
    path: c.req.path,
    headers: c.req.header(),
    body: ['GET', 'HEAD'].includes(c.req.method) ? null : await c.req.text(),
  }),
);

const request = () => new Request('http://r.example/z?q=1', { method: 'POST', body: 'B', headers: { a: '1' } });
for (const [name, ...args] of [
  ['path', '/a/b?c=1'],
  ['no slash', 'rel/path'],
  ['empty', ''],
  ['url text', 'https://ex.example:8443/a/b?c=1#d'],
  ['default port', 'http://ex.example:80/'],
  ['url object', new URL('http://u.example/x y')],
  ['upper case', 'HTTP://u.example/x'],
  ['request', request()],
  ['request and init', request(), { method: 'PATCH', headers: { b: '2' } }],
  ['request and body', request(), { body: 'C' }],
  ['init', '/i', { method: 'delete', body: 'D' }],
]) {
  await printResponse(name, await app.request(...args));
}
for (const init of [{ method: 'GET', body: 'x' }, { method: 'bad method' }, { method: 'TRACE' }]) {
  try {
    await app.request('/', init);
    print('taken');
  } catch (e) {
    print('refused', init.method, e.name);
  }
}
// A Request whose body was read before.
const used = request();
await used.text();
const res = await app.request('http://r.example/again', { method: 'PUT', body: used.bodyUsed ? 'was used' : 'new' });
await printResponse('used', res);
try {
  await app.request(used, { method: 'PUT' });
} catch (e) {
  print('refused', 'used request', e.name);
}
