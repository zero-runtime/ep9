// HONO-SET 44: several handlers on one route: they run in order, hand values on with c.set, one
// can answer early, and the context of each keeps its own parameters; app.all and app.on with
// several handlers.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
const trace = [];
const load = async (c, next) => {
  trace.push('load');
  c.set('item', { id: c.req.param('id'), tags: [] });
  await next();
  trace.push('load end');
};
const guard = async (c, next) => {
  trace.push('guard');
  if (c.get('item').id === '0') return c.json({ error: 'no item 0' }, 403);
  c.get('item').tags.push('seen');
  await next();
};
app.get('/item/:id', load, guard, (c) => {
  trace.push('handler');
  return c.json(c.get('item'));
});
app.get('/item/:id', (c) => c.text('not reached'));
app.post('/item/:id', load, (c) => c.json({ posted: c.get('item').id }, 201));
app.all(
  '/any',
  async (c, next) => {
    c.header('X-Method', c.req.method);
    await next();
  },
  (c) => c.text('any'),
);
app.on(
  ['PUT', 'PATCH'],
  ['/on/a', '/on/b'],
  async (c, next) => {
    c.set('from', c.req.path);
    await next();
  },
  (c) => c.text(`${c.req.method} ${c.get('from')}`),
);
app.get(
  '/params/:a/:b',
  async (c, next) => {
    c.set('first', c.req.param());
    await next();
  },
  (c) => c.json({ first: c.get('first'), second: c.req.param('b') }),
);

const run = async (path, init) => {
  await show(app, path, init);
  print('trace', trace.join(','));
  trace.length = 0;
};
await run('/item/7');
await run('/item/0');
await run('/item/7', { method: 'POST' });
await run('/item/7', { method: 'DELETE' });
await show(app, '/any', { method: 'PUT' });
await show(app, '/any');
await show(app, '/on/a', { method: 'PUT' });
await show(app, '/on/b', { method: 'PATCH' });
await show(app, '/on/b', { method: 'POST' });
await show(app, '/params/1/2');
