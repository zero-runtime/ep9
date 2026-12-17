// HONO-SET 18: get, post, put, delete, PATCH, options, app.all, app.on(['PURGE']), HEAD from
// GET, and an unknown method (404).
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/r', (c) => c.text('get', 200, { 'X-Get': '1' }));
app.post('/r', (c) => c.text('post'));
app.put('/r', (c) => c.text('put'));
app.delete('/r', (c) => c.text('delete'));
app.patch('/r', (c) => c.text('patch'));
app.options('/r', (c) => c.text('options'));
app.all('/any', (c) => c.text(`all ${c.req.method}`));
app.on(['PURGE', 'GET'], '/multi', (c) => c.text(`on ${c.req.method}`));
app.on('LINK', '/link', (c) => c.text('link'));

for (const method of ['GET', 'POST', 'PUT', 'DELETE', 'PATCH', 'OPTIONS', 'HEAD']) {
  await show(app, '/r', { method });
}
for (const method of ['GET', 'POST', 'PURGE', 'COPY']) await show(app, '/any', { method });
for (const method of ['GET', 'PURGE', 'POST']) await show(app, '/multi', { method });
await show(app, '/link', { method: 'LINK' });
await show(app, '/r', { method: 'UNKNOWN' });
