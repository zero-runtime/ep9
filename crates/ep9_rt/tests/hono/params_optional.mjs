// HONO-SET 24: optional parameters: at the end, in the middle, 2 of them, with a pattern, with a
// base path; on 3 routers.
import { Hono } from 'hono';
import { LinearRouter } from 'hono/router/linear-router';
import { TrieRouter } from 'hono/router/trie-router';
import { show } from './lib/show.mjs';

async function run(router) {
  const app = new Hono(router ? { router } : {});
  const params = (c) => c.json({ ...c.req.param(), one: c.req.param('a') ?? null });
  app.get('/end/:a?', params);
  app.get('/num/:a{[0-9]+}?', params);
  app.get('/two/:a?/:b?', params);
  app.get('/v1/:a/x/:b?', params);
  for (const path of [
    '/end',
    '/end/1',
    '/end/',
    '/end/1/2',
    '/num',
    '/num/42',
    '/num/x',
    '/two',
    '/two/1',
    '/two/1/2',
    '/v1/q/x',
    '/v1/q/x/r',
    '/v1/x',
  ]) {
    await show(app, path);
  }
  print('router', app.router.name);
}

async function root() {
  const app = new Hono();
  app.get('/:a?', (c) => c.text(`root ${c.req.param('a') ?? 'none'}`));
  for (const path of ['/', '/x', '/x/y']) await show(app, path);
  const api = new Hono().basePath('/api');
  api.get('/:a?', (c) => c.text(`api ${c.req.param('a') ?? 'none'}`));
  for (const path of ['/api', '/api/x', '/x']) await show(api, path);
}

await run(null);
await run(new TrieRouter());
await run(new LinearRouter());
await root();
