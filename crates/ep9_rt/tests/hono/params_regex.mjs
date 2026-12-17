// HONO-SET 26: parameters with a pattern: an alternation, digits, counts, a slash in the value,
// a pattern with a wildcard after it, an encoded value. The RegExpRouter refuses the full table,
// so the default app takes the TrieRouter; 3 smaller tables run on the RegExpRouter.
import { Hono } from 'hono';
import { LinearRouter } from 'hono/router/linear-router';
import { RegExpRouter } from 'hono/router/reg-exp-router';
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

// The RegExpRouter joins the routes of one table in one RegExp.
async function joined(routes, paths) {
  const app = new Hono({ router: new RegExpRouter() });
  for (const route of routes) app.get(route, (c) => c.json(c.req.param()));
  for (const path of paths) await show(app, path);
  print('router', app.router.name, routes.length);
}

await run(null);
await run(new TrieRouter());
await run(new LinearRouter());
await joined(
  ['/img/:type{jpg|gif}/:n{\\d+}', '/date/:d{[0-9]{4}-[0-9]{2}}/x', '/hex/:h{[0-9a-f]{2,4}}'],
  [
    '/img/gif/42',
    '/img/jpg/7',
    '/img/bmp/42',
    '/img/gif/4x',
    '/date/2026-12/x',
    '/date/26-12/x',
    '/hex/a0f',
    '/hex/a',
    '/hex/a0f1b',
  ],
);
await joined(['/img/:file{.+\\.png}'], ['/img/a/b/c.png', '/img/x.gif', '/img/%E2%9C%93.png']);
await joined(['/:lang{en|de}/*'], ['/en/start', '/de', '/fr/start']);
