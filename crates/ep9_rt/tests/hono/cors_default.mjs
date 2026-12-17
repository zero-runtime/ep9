// HONO-SET 55: cors() with the default options: a GET, an OPTIONS preflight with and without
// the request headers, no Origin header, a 404 and an error under it.
import { Hono } from 'hono';
import { cors } from 'hono/cors';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/api/*', cors());
app.get('/api/x', (c) => c.text('x', 200, { Vary: 'Accept' }));
app.post('/api/x', (c) => c.json({ posted: true }, 201));
app.get('/api/fail', () => {
  throw new Error('f');
});
app.onError((e, c) => c.text('failed', 500));
app.get('/open', (c) => c.text('no cors'));

const origin = { Origin: 'http://a.example' };
await show(app, '/api/x', { headers: origin });
await show(app, '/api/x');
await show(app, '/api/x', { method: 'POST', headers: origin });
await show(app, '/api/none', { headers: origin });
await show(app, '/api/fail', { headers: origin });
await show(app, '/open', { headers: origin });
await show(app, '/api/x', { method: 'OPTIONS', headers: origin });
await show(app, '/api/x', {
  method: 'OPTIONS',
  headers: { ...origin, 'Access-Control-Request-Method': 'PUT', 'Access-Control-Request-Headers': 'x-q, x-r' },
});
await show(app, '/api/none', { method: 'OPTIONS' });
await show(app, '/open', { method: 'OPTIONS', headers: origin });
const res = await app.request('/api/x', { method: 'OPTIONS' });
print('preflight', res.statusText, res.body);
