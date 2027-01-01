// The example of hono: routes, a middleware, parameters, JSON, HTML, errors. Requests go into app.fetch: no port.
import { Hono } from 'hono';
import { html } from 'hono/html';
import { etag } from 'hono/etag';

const app = new Hono();
app.use('*', async (c, next) => { await next(); c.header('x-count', String(++served)); });
let served = 0;
app.get('/', (c) => c.text('Hello Hono!'));
app.get('/posts/:id{[0-9]+}', (c) => c.json({ id: Number(c.req.param('id')), page: c.req.query('page') ?? null }));
app.post('/posts', async (c) => c.json({ created: await c.req.json() }, 201));
app.get('/page', (c) => c.html(html`<h1>${'<b>'}</h1>${[1, 2].map((i) => html`<li>${i}</li>`)}`));
app.get('/tagged', etag(), (c) => c.text('tagged'));
app.get('/fail', () => { throw new Error('broken'); });
app.onError((e, c) => c.text('error: ' + e.message, 500));
app.notFound((c) => c.text('nothing at ' + c.req.path, 404));
const users = new Hono().get('/', (c) => c.text('users')).get('/:name', (c) => c.text('user ' + c.req.param('name')));
app.route('/users', users);

const ask = async (path, init) => {
  const r = await app.fetch(new Request('http://localhost' + path, init));
  return [path, r.status, r.headers.get('content-type'), r.headers.get('x-count'), await r.text()].join(' | ');
};
for (const path of ['/', '/posts/7?page=2', '/posts/x', '/page', '/users', '/users/ann%20b', '/fail', '/none']) console.log(await ask(path));
console.log(await ask('/posts', { method: 'POST', body: '{"title":"t"}', headers: { 'content-type': 'application/json' } }));
let sum = 0;
for (let i = 0; i < 2000; i++) sum += (await ask('/posts/' + i)).length;
console.log('sum', sum);
