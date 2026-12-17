// HONO-SET 7: c.req.json() echo, and a second read of the body (hono's body cache).
import { Hono } from 'hono';
import { show, showFetch } from './lib/show.mjs';

const app = new Hono();
app.post('/echo', async (c) => {
  const body = await c.req.json();
  return c.json({ got: body, type: c.req.header('content-type') ?? null });
});
app.post('/twice', async (c) => {
  const first = await c.req.json();
  const again = await c.req.json();
  const text = await c.req.text();
  return c.json({ same: JSON.stringify(first) === JSON.stringify(again), text, used: c.req.raw.bodyUsed });
});
app.post('/bad', async (c) => {
  try {
    await c.req.json();
    return c.text('parsed');
  } catch (e) {
    return c.text(`error ${e.name}`, 400);
  }
});

const json = (v) => ({ method: 'POST', body: JSON.stringify(v), headers: { 'Content-Type': 'application/json' } });
await show(app, '/echo', json({ a: 1, list: [1, 2, 3], nested: { s: 'xé' } }));
await show(app, '/echo', json([true, null, 'str']));
await show(app, '/echo', { method: 'POST', body: '"plain string"' });
await show(app, '/twice', json({ k: 'v' }));
await show(app, '/bad', { method: 'POST', body: '{not json' });
// app.fetch with a Request of the program's own.
await showFetch(app, new Request('http://localhost/echo', json({ via: 'fetch' })));
