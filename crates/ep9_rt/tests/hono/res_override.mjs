// HONO-SET 38: the setter of c.res after next(): the old headers and cookies go to the new
// response; c.res = undefined stops that; c.res.headers before and after next(); a new response
// with the body of the old one.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/upper/*', async (c, next) => {
  await next();
  const old = await c.res.text();
  c.res = new Response(`${old.toUpperCase()}!`, {
    status: 202,
    headers: { 'X-New': 'n', 'X-Both': 'new', 'Content-Type': 'text/x', 'Set-Cookie': 'lost=1' },
  });
});
app.get('/upper/a', (c) => c.text('abc', 200, { 'X-Old': 'o', 'X-Both': 'old', 'Set-Cookie': ['a=1', 'b=2'] }));
app.use('/fresh/*', async (c, next) => {
  await next();
  c.res = undefined;
  c.res = new Response('fresh');
});
app.get('/fresh/a', (c) => c.text('abc', 200, { 'X-Old': 'o' }));
app.use('/headers/*', async (c, next) => {
  c.res.headers.set('X-Order', 'b');
  await next();
  c.res.headers.append('X-Order', 'c');
});
app.get('/headers/a', (c) => c.text('h'));
app.get('/headers/raw', () => new Response('raw', { status: 203, headers: { 'X-Raw': '1' } }));
app.use('/wrap/*', async (c, next) => {
  await next();
  const old = c.res;
  c.res = new Response(old.body, { status: 418, headers: { 'X-Wrap': String(old.bodyUsed) } });
});
app.get('/wrap/a', (c) => c.text('same body'));

for (const path of [
  '/upper/a',
  '/upper/none',
  '/fresh/a',
  '/headers/a',
  '/headers/raw',
  '/headers/none',
  '/wrap/a',
  '/wrap/none',
]) {
  await show(app, path);
}
