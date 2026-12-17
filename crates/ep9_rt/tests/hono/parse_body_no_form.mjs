// HONO-SET 34: c.req.parseBody of a request that is not a form: it gives {} and does not read the
// body. (A form needs FormData, which ep9_rt does not have yet.)
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.post('/parse', async (c) => {
  const form = await c.req.parseBody();
  const used = c.req.raw.bodyUsed;
  return c.json({ form, keys: Object.keys(form).length, used, text: await c.req.text() });
});
app.post('/all', async (c) => c.json(await c.req.parseBody({ all: true, dot: true })));
app.post('/after', async (c) => {
  const json = await c.req.json();
  return c.json({ json, form: await c.req.parseBody() });
});

const typed = (type) => ({ method: 'POST', body: '{"a":1}', headers: { 'Content-Type': type } });
await show(app, '/parse', typed('application/json'));
await show(app, '/parse', typed('text/plain'));
await show(app, '/parse', typed('application/x-www-form-urlencoded-2; a=b'));
await show(app, '/parse', typed(''));
await show(app, '/parse', { method: 'POST', body: 'a=1&b=2' });
await show(app, '/parse', { method: 'POST' });
await show(app, '/all', typed('application/json; charset=utf-8'));
await show(app, '/after', typed('application/json'));
await show(app, '/parse', { method: 'GET' });
