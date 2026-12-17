// HONO-SET 70: validator() for query, param, header and cookie; 2 validators on one route; a
// value that the function changes; a target with no validator; an error in the function.
import { Hono } from 'hono';
import { validator } from 'hono/validator';
import { show } from './lib/show.mjs';

const same = (value) => value;
const app = new Hono();
app.onError((e, c) => c.text(`${e.name} ${e.message}`, 500));
app.get('/query', validator('query', same), (c) => c.json(c.req.valid('query')));
app.get(
  '/param/:id/:name?',
  validator('param', (value, c) => {
    const id = Number(value.id);
    return Number.isInteger(id) ? { id, name: value.name ?? null } : c.text('id is not a number', 400);
  }),
  (c) => c.json(c.req.valid('param')),
);
app.get(
  '/header',
  validator('header', (value) => ({ key: value['x-key'], count: Object.keys(value).length })),
  (c) => c.json(c.req.valid('header')),
);
app.get('/cookie', validator('cookie', same), (c) => c.json(c.req.valid('cookie')));
app.post('/two', validator('query', same), validator('json', same), async (c) =>
  c.json([c.req.valid('query'), c.req.valid('json'), c.req.valid('cookie') ?? null, await c.req.text()]),
);
app.get(
  '/throw',
  validator('query', (value) => {
    if (!value.q) throw new RangeError('no q');
    return value;
  }),
  (c) => c.text(`q ${c.req.valid('query').q}`),
);

await show(app, '/query?a=1&b=2&b=3&c=&d=%41+b');
await show(app, '/query');
await show(app, '/param/12');
await show(app, '/param/12/n%20n');
await show(app, '/param/x');
await show(app, '/header', { headers: { 'X-Key': 'q', Accept: 'a' } });
await show(app, '/header');
await show(app, '/cookie', { headers: { Cookie: 'k=v; l=%20' } });
await show(app, '/cookie');
const json = { 'Content-Type': 'application/json' };
await show(app, '/two?x=1', { method: 'POST', body: '{"y":2}', headers: json });
await show(app, '/two?x=1', { method: 'POST', body: '{"y":', headers: json });
await show(app, '/throw');
await show(app, '/throw?q=1');
await show(app, '/two');
