// HONO-SET 6: request headers (c.req.header(name), c.req.header()), response headers (c.header
// set and append), 2 Set-Cookie values and getSetCookie.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/echo', (c) => c.json({
  agent: c.req.header('User-Agent') ?? null,
  lower: c.req.header('x-custom') ?? null,
  missing: c.req.header('x-missing') ?? null,
  all: c.req.header(),
}));
app.get('/set', (c) => {
  c.header('X-A', '1');
  c.header('X-A', '2');
  c.header('X-B', 'b1');
  c.header('X-B', 'b2', { append: true });
  c.header('Set-Cookie', 'a=1; Path=/', { append: true });
  c.header('Set-Cookie', 'b=2; Path=/', { append: true });
  return c.text('set');
});
app.get('/unset', (c) => {
  c.header('X-Gone', 'here');
  c.header('X-Gone', undefined);
  return c.text('unset');
});

await show(app, '/echo', { headers: { 'User-Agent': 'ep9-test', 'X-Custom': 'Value  ', Accept: 'text/plain' } });
await show(app, '/set');
await show(app, '/unset');
const res = await app.request('/set');
print('cookies', JSON.stringify(res.headers.getSetCookie()), res.headers.get('x-b'));
