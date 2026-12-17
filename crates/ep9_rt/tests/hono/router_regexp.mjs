// HONO-SET 14: the default Hono (SmartRouter of RegExpRouter and TrieRouter) and new Hono({
// router: new RegExpRouter() }) give the same routes.
import { Hono } from 'hono';
import { RegExpRouter } from 'hono/router/reg-exp-router';
import { show } from './lib/show.mjs';

function build(app) {
  app.get('/', (c) => c.text('root'));
  app.get('/users', (c) => c.text('list'));
  app.get('/users/:id', (c) => c.text(`user ${c.req.param('id')}`));
  app.get('/users/:id/posts/:post', (c) => c.json(c.req.param()));
  app.get('/files/*', (c) => c.text(`files ${c.req.path}`));
  app.get('/v/:n{[0-9]+}', (c) => c.text(`version ${c.req.param('n')}`));
  app.post('/users', (c) => c.text('create', 201));
  return app;
}

const paths = ['/', '/users', '/users/7', '/users/7/posts/hello', '/files/a/b.txt', '/v/3', '/v/x', '/nope'];
for (const [label, app] of [['smart', build(new Hono())], ['regexp', build(new Hono({ router: new RegExpRouter() }))]]) {
  print('router', label, app.router.name);
  for (const path of paths) await show(app, path);
  await show(app, '/users', { method: 'POST' });
}
