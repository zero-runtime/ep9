// HONO-SET 42: 3 requests in flight in one app: each waits at its own gate, and the gates open
// in another order; each request keeps its own context. Timers and immediates in a middleware.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const turn = () => new Promise((resolve) => setTimeout(resolve, 0));

async function gates() {
  const app = new Hono();
  const log = [];
  const open = {};
  app.use('*', async (c, next) => {
    const key = c.req.path.slice(1);
    c.set('key', key);
    log.push(`in ${key}`);
    await next();
    log.push(`out ${key}`);
    c.header('X-Key', c.get('key'));
  });
  app.get('/:key', async (c) => {
    const key = c.req.param('key');
    await new Promise((resolve) => {
      open[key] = resolve;
    });
    log.push(`handler ${key}`);
    return c.text(`${key} ${c.get('key')}`);
  });
  const results = ['a', 'b', 'd'].map((key) => app.request(`/${key}`));
  await turn();
  print('waiting', log.join(', '));
  for (const key of ['d', 'a', 'b']) {
    open[key]();
    await turn();
  }
  for (const res of await Promise.all(results)) {
    print(res.status, res.headers.get('x-key'), await res.text());
  }
  print('log', log.join(', '));
}

async function timers() {
  const app = new Hono();
  app.use(async (c, next) => {
    await new Promise((resolve) => setTimeout(resolve, 1));
    await next();
    await null;
    c.res.headers.set('X-After', 'timer');
  });
  app.get('/', async (c) => {
    await new Promise((resolve) => setImmediate(resolve));
    return c.text('immediate');
  });
  for (const path of ['/', '/none']) await show(app, path);
}

await gates();
await timers();
