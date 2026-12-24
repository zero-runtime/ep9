// HONO-SET 5: c.req.query and c.req.queries: one value, many values, encoded values, missing
// keys.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/q', (c) => c.json({
  a: c.req.query('a') ?? null,
  missing: c.req.query('missing') ?? null,
  all: c.req.query(),
}));
app.get('/qs', (c) => c.json({ tags: c.req.queries('tag') ?? null, all: c.req.queries() }));

for (const path of [
  '/q?a=1',
  '/q?a=1&b=2&a=3',
  '/q?a=hello%20world&b=x%2By',
  '/q?a=a+b&c=%E2%9C%93',
  '/q',
  '/q?empty=&a',
  '/qs?tag=x&tag=y&tag=z&other=1',
  '/qs',
]) {
  await show(app, path);
}
