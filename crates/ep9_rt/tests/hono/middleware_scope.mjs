// HONO-SET 45: which requests a middleware sees: app.use('/a/*'), app.use(path, m1, m2), the
// exact path, a middleware of a sub-app, a middleware that is added after the route, a method
// check inside of it, and the not-found answer.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const tag = (name) => async (c, next) => {
  await next();
  c.header('X-Tag', name, { append: true });
};

const app = new Hono();
app.use(tag('all'));
app.use('/a/*', tag('a'));
app.use('/a/b/*', tag('ab1'), tag('ab2'));
app.use('/exact', tag('exact'));
app.use('/:section/edit', async (c, next) => {
  c.header('X-Section', c.req.param('section'));
  await next();
});
app.get('/a', (c) => c.text('a'));
app.get('/a/b', (c) => c.text('a b'));
app.get('/a/b/c', (c) => c.text('a b c'));
app.get('/exact', (c) => c.text('exact'));
app.get('/exact/more', (c) => c.text('more'));
app.get('/news/edit', (c) => c.text('edit'));
app.use('/exact', tag('too late'));

const sub = new Hono();
sub.use('*', tag('sub'));
sub.use('/in/*', tag('sub in'));
sub.get('/', (c) => c.text('sub root'));
sub.get('/in/x', (c) => c.text('sub x'));
app.route('/sub', sub);
app.use('/write', async (c, next) => {
  if (c.req.method !== 'GET') return c.text('read only', 403);
  await next();
});
app.all('/write', (c) => c.text('read'));

for (const path of [
  '/',
  '/a',
  '/a/b',
  '/a/b/c',
  '/a/none',
  '/exact',
  '/exact/more',
  '/news/edit',
  '/news/none/edit',
  '/sub',
  '/sub/in/x',
  '/sub/none',
  '/subway',
  '/write',
]) {
  await show(app, path);
}
await show(app, '/write', { method: 'PUT' });
