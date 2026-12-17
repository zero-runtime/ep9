// HONO-SET 21: the SmartRouter: it picks the RegExpRouter, falls back to the TrieRouter for a
// route table that the RegExpRouter refuses, takes an own router list, and refuses a route that
// is added after the first match.
import { Hono } from 'hono';
import { PatternRouter } from 'hono/router/pattern-router';
import { RegExpRouter } from 'hono/router/reg-exp-router';
import { SmartRouter } from 'hono/router/smart-router';
import { show } from './lib/show.mjs';

async function first() {
  const app = new Hono();
  app.get('/a/:x', (c) => c.json({ route: 1, ...c.req.param() }));
  app.get('/a/:x/b', (c) => c.json({ route: 2, ...c.req.param() }));
  try {
    print(app.router.activeRouter.name);
  } catch (e) {
    print('before', app.router.name, e.name, e.message);
  }
  for (const path of ['/a/1', '/a/1/b', '/a', '/a/1/c']) await show(app, path);
  print('after', app.router.name, app.router.activeRouter.name);
  try {
    app.get('/late', (c) => c.text('late'));
    print('added');
  } catch (e) {
    print('late route', e.name, e.message);
  }
  await show(app, '/late');
}

async function fallback() {
  // A static part after a parameter at the same place: the RegExpRouter refuses the table.
  const app = new Hono();
  app.get('/:z/b/:w', (c) => c.json({ route: 3, ...c.req.param() }));
  app.get('/a/:y/b', (c) => c.json({ route: 4, ...c.req.param() }));
  for (const path of ['/q/b/2', '/a/1/b', '/a/b/b', '/q']) await show(app, path);
  print('fallback', app.router.name, app.router.activeRouter.name);
}

async function ownList() {
  const router = new SmartRouter({ routers: [new RegExpRouter(), new PatternRouter()] });
  const app = new Hono({ router });
  app.get('/static/:file{.+\\.css}', (c) => c.text(`css ${c.req.param('file')}`));
  app.get('/static/:name', (c) => c.text(`name ${c.req.param('name')}`));
  for (const path of ['/static/x/y.css', '/static/z', '/static/z/1']) await show(app, path);
  print('own list', router.name);
}

async function noRouter() {
  const app = new Hono({ router: new SmartRouter({ routers: [new RegExpRouter()] }) });
  app.get('/:a', (c) => c.text('a'));
  app.get('/x', (c) => c.text('x'));
  try {
    await show(app, '/x');
  } catch (e) {
    print('no router', e.name, e.message);
  }
}

await first();
await fallback();
await ownList();
await noRouter();
