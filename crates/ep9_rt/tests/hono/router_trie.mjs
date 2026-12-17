// HONO-SET 15: new Hono({ router: new TrieRouter() }): params, wildcards, the order of 2 handlers
// on one path, and a route that the RegExpRouter would refuse (2 param names at one place).
import { Hono } from 'hono';
import { TrieRouter } from 'hono/router/trie-router';
import { show } from './lib/show.mjs';

const app = new Hono({ router: new TrieRouter() });
print('router', app.router.name);
app.get('/a/:x', (c) => c.text(`a x=${c.req.param('x')}`));
app.get('/b/:x/c', (c) => c.text(`b-c x=${c.req.param('x')}`));
app.get('/b/:y/d', (c) => c.text(`b-d y=${c.req.param('y')}`));
app.get('/w/*', async (c, next) => {
  c.header('X-Wild', '1');
  await next();
});
app.get('/w/deep/:leaf', (c) => c.text(`leaf ${c.req.param('leaf')}`));
app.get('/opt/:a?', (c) => c.json({ a: c.req.param('a') ?? null }));

for (const path of ['/a/1', '/b/2/c', '/b/3/d', '/w/deep/x', '/w/other', '/opt', '/opt/z', '/b/4/e']) {
  await show(app, path);
}
