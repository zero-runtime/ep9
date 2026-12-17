// HONO-SET 25: wildcards: "*" at the end and in the middle, "/a/*" against "/a", "/a/" and
// "/ab", a parameter before a wildcard, a wildcard middleware and a wildcard handler; on 3
// routers.
import { Hono } from 'hono';
import { PatternRouter } from 'hono/router/pattern-router';
import { TrieRouter } from 'hono/router/trie-router';
import { show } from './lib/show.mjs';

async function run(router) {
  const app = new Hono(router ? { router } : {});
  app.use('/a/*', async (c, next) => {
    await next();
    c.header('X-A', 'yes');
  });
  app.get('/a', (c) => c.text('a'));
  app.get('/a/b', (c) => c.text('a b'));
  app.get('/ab', (c) => c.text('ab'));
  app.get('/m/*/end', (c) => c.text(`middle ${c.req.path}`));
  app.get('/u/:id/*', (c) => c.text(`user ${c.req.param('id')}`));
  app.get('/f/*', (c) => c.json({ path: c.req.path, params: c.req.param(), star: c.req.param('*') ?? null }));
  for (const path of [
    '/a',
    '/a/',
    '/a/b',
    '/a/none',
    '/ab',
    '/m/x/end',
    '/m/x/y/end',
    '/m/end',
    '/u/5/x/y',
    '/u/5',
    '/u',
    '/f/one/two',
    '/f',
    '/g',
  ]) {
    await show(app, path);
  }
  print('router', app.router.name);
}

await run(null);
await run(new TrieRouter());
await run(new PatternRouter());
