// HONO-SET 30: the request headers through c.req.header: a Headers object, a list of pairs and a
// record as the init; a name that comes twice, the join of Cookie, a Latin-1 value, white space
// around a value, a name that is absent.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.all('/h', (c) =>
  c.json({
    all: c.req.header(),
    cookie: c.req.header('cookie') ?? null,
    multi: c.req.header('X-MULTI') ?? null,
    raw: c.req.raw.headers.has('x-multi'),
  }),
);
app.get('/names', (c) => {
  const all = c.req.header();
  return c.json({ names: Object.keys(all), proto: Object.getPrototypeOf(all) === null });
});

await show(app, '/h');
await show(app, '/h', { headers: new Headers({ b: '2', a: '1', 'X-Multi': 'm' }) });
await show(app, '/h', {
  headers: [
    ['x-multi', '1'],
    ['X-Multi', '2'],
    ['cookie', 'a=1'],
    ['Cookie', 'b=2'],
  ],
});
await show(app, '/h', { headers: { 'X-Multi': ' \t padded value\t ', Empty: '' } });
await show(app, '/h', {
  method: 'POST',
  body: 'x',
  headers: { 'Content-Length': '1', 'Accept-Language': 'de', z: '\u00e9' },
});
await show(app, '/names', { headers: { c: '3', A: '1', 'b-b': '2', __proto__: null, constructor: 'k' } });
for (const headers of [{ 'bad name': 'x' }, { a: 'b\nc' }, { a: '\u3042' }, [['a']]]) {
  try {
    await show(app, '/h', { headers });
  } catch (e) {
    print('refused', e.name);
  }
}
