// HONO-SET 54: app.query (the method QUERY with a body), app.on with lists of methods and
// paths, an own method name, app.options, the return value of the route methods.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.query('/search', async (c) => c.text(`query ${await c.req.text()}`));
app.on(['PUT', 'DELETE'], ['/x', '/y/:id'], (c) => c.text(`${c.req.method} ${c.req.param('id') ?? '-'}`));
app.on('PURGE', '/cache', (c) => c.text('purged'));
app.on('get', '/lower', (c) => c.text('lower'));
app.options('/x', (c) => c.body(null, 204, { Allow: 'PUT, DELETE' }));
const same = app
  .get('/chain', (c) => c.text('get'))
  .post((c) => c.text('post'))
  .put('/chain2', (c) => c.text('put'))
  .patch((c) => c.text('patch'));
print('chain', same === app, app.routes.map((r) => `${r.method} ${r.path}`).join(', '));

for (const [method, path, body] of [
  ['QUERY', '/search', 'select a'],
  ['GET', '/search'],
  ['PUT', '/x'],
  ['DELETE', '/y/7'],
  ['POST', '/x'],
  ['PURGE', '/cache'],
  ['GET', '/cache'],
  ['GET', '/lower'],
  ['OPTIONS', '/x'],
  ['GET', '/chain'],
  ['POST', '/chain'],
  ['PUT', '/chain2'],
  ['PATCH', '/chain2'],
  ['PATCH', '/chain'],
]) {
  await show(app, path, { method, body });
}
