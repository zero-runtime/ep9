// HONO-SET 20: c.status(201), c.body(null, 204), c.redirect 302 and 301 with Location, and
// c.notFound().
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/created', (c) => {
  c.status(201);
  return c.text('made');
});
app.get('/empty', (c) => c.body(null, 204));
app.get('/body', (c) => c.body('raw', 200, { 'Content-Type': 'text/x-raw' }));
app.get('/go', (c) => c.redirect('/x'));
app.get('/moved', (c) => c.redirect('/new/place?y=1', 301));
app.get('/away', (c) => c.redirect('https://example.com/a b'));
app.get('/gone', (c) => c.notFound());
app.get('/teapot', (c) => {
  c.status(418);
  c.header('X-Tea', 'earl grey');
  return c.json({ tea: true });
});

for (const path of ['/created', '/empty', '/body', '/go', '/moved', '/away', '/gone', '/teapot']) {
  await show(app, path);
}
