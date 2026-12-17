// HONO-SET 4: patterned parameters: /:id{[0-9]+}, an optional /api/:v?, a wildcard /static/*.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/num/:id{[0-9]+}', (c) => c.text(`number ${c.req.param('id')}`));
app.get('/num/:name', (c) => c.text(`name ${c.req.param('name')}`));
app.get('/api/:v?', (c) => c.json({ v: c.req.param('v') ?? null }));
app.get('/static/*', (c) => c.text(`static ${c.req.path}`));
app.get('/date/:y{[0-9]{4}}/:m{[0-9]{2}}', (c) => c.json(c.req.param()));

for (const path of ['/num/123', '/num/abc', '/api', '/api/v2', '/static/a/b/c.css', '/static/', '/date/2026/12', '/date/26/12']) {
  await show(app, path);
}
