// HONO-SET 9: the onion order of app.use, await next(), a header set after next, and
// c.set/c.get.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
const trace = [];
app.use('*', async (c, next) => {
  trace.push('a1');
  c.set('user', 'ann');
  await next();
  trace.push('a2');
  c.header('X-After', 'outer');
});
app.use('/api/*', async (c, next) => {
  trace.push('b1');
  c.set('scope', 'api');
  await next();
  trace.push('b2');
  c.res.headers.set('X-Api', 'yes');
});
app.get('/api/hello', (c) => {
  trace.push('handler');
  return c.json({ user: c.get('user'), scope: c.get('scope'), vars: c.var.user });
});
app.get('/plain', (c) => {
  trace.push('plain');
  return c.text(`user ${c.get('user')} scope ${c.get('scope') ?? 'none'}`);
});

await show(app, '/api/hello');
print('trace', trace.join(','));
trace.length = 0;
await show(app, '/plain');
print('trace', trace.join(','));
trace.length = 0;
await show(app, '/api/missing');
print('trace', trace.join(','));
