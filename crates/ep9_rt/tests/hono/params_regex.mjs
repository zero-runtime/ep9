// HONO-SET 26: parameters with a pattern: an alternation, digits, counts, a slash in the value,
// a pattern with a wildcard after it, an encoded value; on 3 routers.
import { Hono } from 'hono';
import { LinearRouter } from 'hono/router/linear-router';
import { TrieRouter } from 'hono/router/trie-router';
import { show } from './lib/show.mjs';

async function run(router) {
  const app = new Hono(router ? { router } : {});
  app.get('/img/:file{.+\\.png}', (c) => c.text(`png ${c.req.param('file')}`));
  app.get('/img/:type{jpg|gif}/:n{\\d+}', (c) => c.json(c.req.param()));
  app.get('/date/:d{[0-9]{4}-[0-9]{2}}/x', (c) => c.json(c.req.param()));
  app.get('/hex/:h{[0-9a-f]{2,4}}', (c) => c.json(c.req.param()));
  app.get('/:lang{en|de}/*', (c) => c.text(`lang ${c.req.param('lang')}`));
  for (const path of [
    '/img/a/b/c.png',
    '/img/x.gif',
    '/img/gif/42',
    '/img/bmp/42',
    '/img/gif/4x',
    '/date/2026-12/x',
    '/date/26-12/x',
    '/hex/a0f',
    '/hex/a',
    '/hex/a0f1b',
    '/en/start',
    '/de',
    '/fr/start',
    '/img/%E2%9C%93.png',
  ]) {
    await show(app, path);
  }
  print('router', app.router.name);
}

await run(null);
await run(new TrieRouter());
await run(new LinearRouter());
