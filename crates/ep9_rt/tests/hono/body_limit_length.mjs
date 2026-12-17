// HONO-SET 63: hono/body-limit on requests with a Content-Length: under, equal to and over the
// limit, a length that is not true, an own answer, a GET and a POST with no body. (A body with
// no Content-Length is read as a stream, which ep9_rt does not have yet.)
import { Hono } from 'hono';
import { bodyLimit } from 'hono/body-limit';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/default', bodyLimit({ maxSize: 5 }));
app.use('/own', bodyLimit({ maxSize: 5, onError: (c) => c.json({ tooBig: c.req.header('Content-Length') }, 413) }));
app.use('/zero', bodyLimit({ maxSize: 0 }));
app.post('/:x', async (c) => c.text(`got ${await c.req.text()}`));
app.get('/:x', (c) => c.text('get'));

const send = (body, length) => ({ method: 'POST', body, headers: { 'Content-Length': String(length ?? body.length) } });
for (const path of ['/default', '/own', '/zero', '/free']) {
  for (const body of ['1234', '12345', '123456']) await show(app, path, send(body));
}
await show(app, '/default', send('123456', 3));
await show(app, '/default', send('1', 'x'));
await show(app, '/default', { method: 'POST', headers: { 'Content-Length': '100' } });
await show(app, '/default', { method: 'POST' });
await show(app, '/default');
