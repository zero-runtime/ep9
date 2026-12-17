// HONO-SET 43: errors in a chain: a throw before and after next(), c.error after next(), a value
// that is not an Error, next() called 2 times, a handler with no result, a middleware that does
// not call next(), try and catch around next(), an onError that throws.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const log = [];
const app = new Hono();
app.onError((e, c) => {
  if (c.req.path === '/rethrow') throw new RangeError('from onError');
  return c.json({ name: e.name, message: e.message, cause: String(e.cause ?? '') }, 500);
});
app.use('/e/*', async (c, next) => {
  await next();
  log.push(`${c.req.path} ${c.error ? c.error.message : 'none'} ${c.res.status}`);
});
app.get('/e/throw', () => {
  throw new Error('sync');
});
app.get('/e/reject', async () => {
  throw new TypeError('async');
});
app.get('/e/ok', (c) => c.text('ok'));
app.get('/e/object', () => {
  throw { toString: () => 'an object' };
});
app.get('/e/string', () => {
  throw 'a string';
});
app.use('/twice', async (c, next) => {
  await next();
  await next();
});
app.get('/twice', (c) => c.text('x'));
app.get('/nothing', () => {});
app.use('/stuck', async () => {});
app.get('/stuck', (c) => c.text('never'));
app.get(
  '/after',
  async (c, next) => {
    await next();
    throw new Error('after next');
  },
  (c) => c.text('b'),
);
app.get(
  '/catch',
  async (c, next) => {
    try {
      await next();
    } catch {
      return c.text('caught');
    }
    c.header('X-Seen', c.error.message);
  },
  () => {
    throw new Error('inner');
  },
);
app.get('/rethrow', () => {
  throw new Error('first');
});

for (const path of [
  '/e/throw',
  '/e/reject',
  '/e/ok',
  '/e/object',
  '/e/string',
  '/e/none',
  '/twice',
  '/nothing',
  '/stuck',
  '/after',
  '/catch',
]) {
  await show(app, path);
}
try {
  await show(app, '/rethrow');
} catch (e) {
  print('request rejects', e.name, e.message);
}
print('log', log.join('; '));
