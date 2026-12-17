// HONO-SET 12: app.onError gives the response of a thrown error.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.onError((err, c) => c.json({ name: err.name, message: err.message, path: c.req.path }, 418));
app.get('/throw', () => {
  throw new Error('custom failure');
});
app.get('/reject', async () => {
  throw new SyntaxError('async custom');
});
app.get('/value', () => {
  throw 'a string';
});
app.get('/ok', (c) => c.text('ok'));

for (const path of ['/throw', '/reject', '/value', '/ok']) {
  await show(app, path);
}

const sub = new Hono();
sub.onError((err, c) => c.text(`sub ${err.message}`, 500));
sub.get('/fail', () => {
  throw new Error('in sub');
});
const parent = new Hono();
parent.onError((err, c) => c.text(`parent ${err.message}`, 503));
parent.route('/sub', sub);
parent.get('/fail', () => {
  throw new Error('in parent');
});
await show(parent, '/sub/fail');
await show(parent, '/fail');
