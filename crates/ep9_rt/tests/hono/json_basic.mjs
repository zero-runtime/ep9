// HONO-SET 2: c.json with objects, arrays, nesting, non-ASCII text and the status form.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/object', (c) => c.json({ ok: true, n: 1.5, s: 'x', none: null }));
app.get('/array', (c) => c.json([1, 'two', [3, [4]], { five: 5 }]));
app.get('/nested', (c) => c.json({ a: { b: { c: { d: [{ e: 'deep' }] } } } }));
app.get('/text', (c) => c.json({ greeting: 'grüß dich', emoji: '\u{1f680}', quote: 'say "hi"\n' }));
app.get('/created', (c) => c.json({ id: 7 }, 201));
app.get('/headers', (c) => c.json({ v: 1 }, 202, { 'X-Json': 'yes' }));
app.get('/string', (c) => c.json('just a string'));

for (const path of ['/object', '/array', '/nested', '/text', '/created', '/headers', '/string']) {
  await show(app, path);
}
const res = await app.request('/nested');
print('parsed', JSON.stringify((await res.json()).a.b.c.d[0]));
