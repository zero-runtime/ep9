// HONO-SET 8: c.req.text() and c.req.arrayBuffer() byte lengths, with non-ASCII bodies and a
// bytes body.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.post('/text', async (c) => {
  const text = await c.req.text();
  return c.json({ text, length: text.length, type: c.req.header('content-type') ?? null });
});
app.put('/bytes', async (c) => {
  const buf = await c.req.arrayBuffer();
  const view = new Uint8Array(buf);
  let sum = 0;
  for (const b of view) sum += b;
  return c.json({ byteLength: buf.byteLength, sum, first: view[0] ?? null });
});

await show(app, '/text', { method: 'POST', body: 'hello' });
await show(app, '/text', { method: 'POST', body: 'grüße ☃ \u{1f30d}' });
await show(app, '/text', { method: 'POST', body: '' });
await show(app, '/text', { method: 'POST', body: new URLSearchParams('a=1&b=two words') });
await show(app, '/bytes', { method: 'PUT', body: 'abc' });
await show(app, '/bytes', { method: 'PUT', body: 'é€\u{1f600}' });
await show(app, '/bytes', { method: 'PUT', body: new Uint8Array([0, 1, 2, 250, 255]) });
await show(app, '/bytes', { method: 'PUT', body: new Uint8Array([104, 105]).buffer });
