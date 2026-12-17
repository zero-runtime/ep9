// HONO-SET 50: hono/method-not-allowed: 405 with Allow for a path that has other methods, 404
// for a path that has none, an own answer, in a sub-app, with a 404 that a handler gives.
import { Hono } from 'hono';
import { methodNotAllowed } from 'hono/method-not-allowed';
import { show } from './lib/show.mjs';

async function plain() {
  const app = new Hono();
  app.use(methodNotAllowed({ app }));
  app.get('/a', (c) => c.text('a'));
  app.post('/a', (c) => c.text('posted'));
  app.get('/b/:id', (c) => (c.req.param('id') === '0' ? c.notFound() : c.text('b')));
  app.all('/all', (c) => c.text('all'));
  app.delete('/only', (c) => c.body(null, 204));
  for (const [method, path] of [
    ['GET', '/a'],
    ['PUT', '/a'],
    ['DELETE', '/b/1'],
    ['GET', '/b/0'],
    ['HEAD', '/a'],
    ['PATCH', '/all'],
    ['GET', '/only'],
    ['DELETE', '/only'],
    ['OPTIONS', '/a'],
    ['GET', '/none'],
  ]) {
    await show(app, path, { method });
  }
}

async function group() {
  const sub = new Hono();
  sub.use(
    methodNotAllowed({
      app: sub,
      onMethodNotAllowed: (c, methods) => c.json({ methods, path: c.req.path }, 405, { Allow: methods.join() }),
    }),
  );
  sub.put('/s', (c) => c.text('s'));
  sub.get('/s/:x', (c) => c.text('s x'));
  const app = new Hono();
  app.route('/sub', sub);
  app.get('/top', (c) => c.text('top'));
  for (const [method, path] of [
    ['GET', '/sub/s'],
    ['PUT', '/sub/s'],
    ['POST', '/sub/s/1'],
    ['POST', '/top'],
    ['GET', '/sub/none'],
  ]) {
    await show(app, path, { method });
  }
}

await plain();
await group();
