// HONO-SET 47: groups: basePath on an app and on its sub-apps, app.route in 3 levels, parameters
// in a base path, the helpers of hono/route, the list app.routes, notFound and onError of an app
// and of its sub-app.
import { Hono } from 'hono';
import { basePath, baseRoutePath, matchedRoutes, routePath } from 'hono/route';
import { show } from './lib/show.mjs';

const leaf = new Hono();
leaf.get('/:z', (c) =>
  c.json({
    params: c.req.param(),
    route: routePath(c),
    base: basePath(c),
    baseRoute: baseRoutePath(c),
    matched: matchedRoutes(c).map((r) => `${r.method} ${r.path}`),
  }),
);
const middle = new Hono().basePath('/two');
middle.use('*', async (c, next) => {
  await next();
  c.header('X-First', routePath(c, 0));
  c.header('X-Last', routePath(c, -1));
});
middle.route('/three', leaf);

const app = new Hono().basePath('/api/:ver');
app.route('/one', middle);
app.get('/', (c) => c.text(`root ${c.req.param('ver')}`));
const group = app.basePath('/group');
group.get('/x', (c) => c.text(`group ${c.req.param('ver')}`));
app.notFound((c) => c.text(`nothing at ${c.req.path}`, 404));

for (const path of [
  '/api/v1/one/two/three/q',
  '/api/v1',
  '/api/v1/',
  '/api/v1/group/x',
  '/api/v1/one/none',
  '/api/v1/one/two/none',
  '/one/two/three/q',
]) {
  await show(app, path);
}
for (const r of app.routes) print('route', r.method, r.path, r.basePath);

// The error and not-found handlers of a sub-app.
const inner = new Hono();
inner.onError((e, c) => c.text(`inner error ${e.message}`, 500));
inner.notFound((c) => c.text('inner 404', 404));
inner.get('/fail', () => {
  throw new Error('f');
});
const plain = new Hono();
plain.get('/fail', () => {
  throw new Error('p');
});
const outer = new Hono();
outer.onError((e, c) => c.text(`outer error ${e.message}`, 500));
outer.route('/inner', inner);
outer.route('/plain', plain);
for (const path of ['/inner/fail', '/plain/fail', '/inner/none']) await show(outer, path);
