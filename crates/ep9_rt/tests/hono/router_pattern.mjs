// HONO-SET 16: hono/tiny (the PatternRouter).
import { Hono } from 'hono/tiny';
import { show } from './lib/show.mjs';

const app = new Hono();
print('router', app.router.name);
app.get('/', (c) => c.text('tiny root'));
app.get('/item/:id', (c) => c.json({ id: c.req.param('id') }));
app.get('/item/:id/:part{[a-z]+}', (c) => c.json(c.req.param()));
app.get('/assets/*', (c) => c.text(`asset ${c.req.path}`));
app.put('/item/:id', async (c) => c.json({ put: c.req.param('id'), body: await c.req.text() }));

for (const path of ['/', '/item/5', '/item/5/abc', '/item/5/123', '/assets/x/y.png', '/none']) {
  await show(app, path);
}
await show(app, '/item/9', { method: 'PUT', body: 'new value' });
