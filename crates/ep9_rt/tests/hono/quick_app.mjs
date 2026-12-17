// HONO-SET 72: a small app on hono/quick (the LinearRouter, then the TrieRouter): a counter
// with a sub-app, values from a middleware, optional parameters, a route table that moves the
// app to the TrieRouter; the router of each of the 3 presets.
import { Hono as Full } from 'hono';
import { Hono } from 'hono/quick';
import { Hono as Tiny } from 'hono/tiny';
import { show } from './lib/show.mjs';

function counters() {
  const counts = new Map();
  const api = new Hono();
  api.use('/:name/*', async (c, next) => {
    c.set('name', c.req.param('name').toLowerCase());
    await next();
  });
  api.get('/:name', (c) => c.json({ name: c.get('name'), count: counts.get(c.get('name')) ?? 0 }));
  api.post('/:name/add/:n?', (c) => {
    const n = Number(c.req.param('n') ?? 1);
    if (!Number.isInteger(n)) return c.text('n is not a number', 400);
    counts.set(c.get('name'), (counts.get(c.get('name')) ?? 0) + n);
    return c.json({ count: counts.get(c.get('name')) }, 201);
  });
  api.delete('/:name', (c) => c.json({ gone: counts.delete(c.get('name')) }));
  const app = new Hono();
  app.route('/count', api);
  app.get('/', (c) => c.text([...counts.keys()].join() || 'empty'));
  return app;
}

const app = counters();
const POST = { method: 'POST' };
await show(app, '/');
await show(app, '/count/A');
await show(app, '/count/A/add', POST);
await show(app, '/count/a/add/5', POST);
await show(app, '/count/b/add/x', POST);
await show(app, '/count/a');
await show(app, '/count/b/add/-2', POST);
await show(app, '/');
await show(app, '/count/b', { method: 'DELETE' });
await show(app, '/count/b', { method: 'DELETE' });
await show(app, '/count');
await show(app, '/count/a/b/c');
print('router', app.router.name);

// "*" before a parameter: the LinearRouter refuses this path.
const moved = new Hono();
moved.get('/files/*/:name', (c) => c.text(`file ${c.req.param('name')}`));
await show(moved, '/files/a/b');
await show(moved, '/files/a');
print('router', moved.router.name);

for (const Preset of [Tiny, Hono, Full]) {
  const one = new Preset();
  one.get('/same/:x', (c) => c.text(c.req.param('x')));
  const res = await one.request('/same/value');
  print('preset', one.router.name, res.status, await res.text());
}
