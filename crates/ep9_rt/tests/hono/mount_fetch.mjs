// HONO-SET 48: hono/mount: a hono app and a plain function under a path, parameters in the mount
// path, replaceRequest, the option handler, the default options (env and the execution
// context), a handler with no result; a path and the mount paths that mount refuses.
import { Hono } from 'hono';
import { mount } from 'hono/mount';
import { show } from './lib/show.mjs';

const inner = new Hono();
inner.get('/', (c) => c.text('inner root'));
inner.get('/p/:id', (c) => c.json({ id: c.req.param('id'), url: c.req.url, q: c.req.query('q') ?? null }));
inner.post('/echo', async (c) => c.text(`echo ${await c.req.text()} ${c.req.header('X-H')}`));

const app = new Hono();
app.use('*', async (c, next) => {
  await next();
  c.header('X-Outer', '1');
});
app.all('/in/*', mount(inner.fetch));
const pathOf = (request) => new Response(`${request.method} ${new URL(request.url).pathname}`);
app.all('/v/:t/*', mount(pathOf));
app.all('/raw/*', mount((request) => new Response(request.url), { replaceRequest: false }));
app.all(
  '/own/*',
  mount(pathOf, { replaceRequest: (request) => new Request(new URL('/replaced', request.url), request) }),
);
const list = (request, ...rest) => new Response(JSON.stringify(rest));
app.all(
  '/opt/*',
  mount(list, (c) => [c.req.path, { e: 1 }]),
);
app.all(
  '/one/*',
  mount(list, (c) => c.req.method),
);
app.all('/default/*', mount(list));
app.all(
  '/none/*',
  mount(() => undefined),
);
app.get('/none/x', (c) => c.text('next'));

for (const path of [
  '/in',
  '/in/',
  '/in/p/7?q=1',
  '/in/p/a%20b',
  '/in/p/a%2Fb',
  '/in/none',
  '/inside',
  '/v/a/b/c',
  '/v/a',
  '/raw/a?b',
  '/own/a/b',
  '/opt/q',
  '/one/q',
  '/none/x',
  '/none/y',
  '/in/p/%zz',
  '/in/%252e%252e/x',
  '/in//',
]) {
  await show(app, path);
}
await show(app, '/in/echo', { method: 'POST', body: 'body', headers: { 'X-H': 'h' } });
await show(app, '/default/x', {}, { KEY: 'v' }, { kind: 'ctx' });
await show(app, '/default/x');

const strict = new Hono({ strict: false });
strict.onError((e, c) => c.text(`${e.name}: ${e.message}`, e.status ?? 500));
strict.all('/in/*', mount(inner.fetch));
strict.all('/star*', mount(inner.fetch));
strict.all('/twice/:a/:a/*', mount(inner.fetch));
for (const path of ['/in/p/1/', '/in/p/1//', '/star/x', '/twice/1/2/3']) await show(strict, path);
