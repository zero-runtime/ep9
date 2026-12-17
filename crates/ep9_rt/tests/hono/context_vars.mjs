// HONO-SET 46: c.set, c.get and c.var; c.env; c.executionCtx when it is there and when it is
// not; c.event; the values of one request are not in the next one.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
const waited = [];
app.use(async (c, next) => {
  if (!c.req.query('skip')) {
    c.set('n', 1);
    c.set('o', { a: 1 });
  }
  await next();
});
app.get('/vars', (c) => {
  const before = c.get('n') ?? null;
  c.set('n', 2);
  const vars = c.var;
  vars.n = 3;
  return c.json({ before, now: c.get('n'), vars: c.var, missing: c.get('x') === undefined, same: c.var.o === c.get('o') });
});
app.get('/env', (c) => c.json({ env: c.env ?? null, key: c.env?.KEY ?? null }));
app.get('/wait', (c) => {
  c.executionCtx.waitUntil(Promise.resolve('job'));
  c.executionCtx.passThroughOnException();
  return c.text('waiting');
});
app.get('/without', (c) => {
  const out = [];
  for (const key of ['executionCtx', 'event']) {
    try {
      out.push(typeof c[key]);
    } catch (e) {
      out.push(`${e.name}: ${e.message}`);
    }
  }
  return c.json(out);
});

const env = { KEY: 'value', n: 2 };
const ctx = {
  waitUntil: (promise) => waited.push(promise),
  passThroughOnException: () => waited.push('pass'),
};
await show(app, '/vars');
await show(app, '/vars?skip=1');
await show(app, '/env');
await show(app, '/env', {}, env);
await show(app, '/wait', {}, env, ctx);
print('waited', (await Promise.all(waited)).join());
await show(app, '/without');
await show(app, '/without', {}, env, ctx);
await show(app, '/without', {}, env, { respondWith() {} });
const res = await app.fetch(new Request('http://h.example/env'), { z: 1 });
print('fetch', await res.text());
