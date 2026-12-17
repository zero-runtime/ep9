// HONO-SET 40: c.newResponse and c.body with a status, an init object, headers, or an init and
// headers; a plain Response, a URLSearchParams body and a Response.json from a handler; a new
// Response made of another one.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/status', (c) => c.newResponse('nr', 201, { 'X-N': '1' }));
app.get('/init', (c) => c.newResponse('nr', { status: 202, statusText: 'S', headers: { a: 'b' } }, { c: 'd' }));
app.get('/only-headers', (c) => c.newResponse('nr', undefined, { 'Content-Type': 'text/x-own' }));
app.get('/null', (c) => c.newResponse(null));
app.get('/body', (c) => c.body('b'));
app.get('/body-list', (c) => c.body('b', 200, { 'X-L': ['1', '2'], 'X-S': 's' }));
app.get('/after-header', (c) => {
  c.header('X-Set', '1');
  c.status(203);
  return c.newResponse('nr', undefined, { 'X-Set': '2', 'X-More': '3' });
});
app.get('/plain', () => new Response('plain', { status: 206, statusText: 'Part', headers: { 'X-P': 'p' } }));
app.get('/params', () => new Response(new URLSearchParams({ a: '1', b: 'x y' })));
app.get('/async', async () => new Response('async'));
app.get('/json', () => Response.json({ a: [1] }, { status: 201 }));
app.get('/copy', (c) => {
  const first = c.text('first', 200, { 'X-1': '1' });
  return new Response(first.body, first);
});

for (const path of [
  '/status',
  '/init',
  '/only-headers',
  '/null',
  '/body',
  '/body-list',
  '/after-header',
  '/plain',
  '/params',
  '/async',
  '/json',
  '/copy',
  '/none',
]) {
  await show(app, path);
}
for (const path of ['/init', '/plain']) {
  const res = await app.request(path);
  print('statusText', path, JSON.stringify(res.statusText));
}
