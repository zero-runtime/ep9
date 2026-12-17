// HONO-SET 53: HEAD runs the GET route and gives no body: text, json, a status, the headers of
// a middleware, a 404, an error; app.on('HEAD') is not used; c.req.method is HEAD.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.onError((e, c) => c.text(`error ${e.message}`, 500, { 'X-Error': e.name }));
app.use('*', async (c, next) => {
  await next();
  c.header('X-Method', c.req.method);
});
app.get('/text', (c) => c.text('body'));
app.get('/json', (c) => c.json({ a: 1 }, 201, { 'X-J': 'j', 'Content-Length': '7' }));
app.get('/empty', (c) => c.body(null, 204));
app.get('/go', (c) => c.redirect('/text'));
app.get('/fail', () => {
  throw new TypeError('in GET');
});
app.post('/post', (c) => c.text('post'));
app.all('/all', (c) => c.text('all', 200, { 'X-All': '1' }));
app.on('HEAD', '/own', (c) => c.text('own', 200, { 'X-Own': '1' }));

for (const path of ['/text', '/json', '/empty', '/go', '/fail', '/post', '/all', '/own', '/none']) {
  await show(app, path, { method: 'HEAD' });
}
await show(app, '/text');
const res = await app.request('/text', { method: 'HEAD' });
print('body', res.body, res.status, res.ok);
