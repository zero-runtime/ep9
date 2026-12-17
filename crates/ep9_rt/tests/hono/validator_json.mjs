// HONO-SET 69: validator('json'): a good value, a value that the function refuses with a
// response or an exception, bad JSON, the forms of the Content-Type, the body after it.
import { Hono } from 'hono';
import { HTTPException } from 'hono/http-exception';
import { validator } from 'hono/validator';
import { show } from './lib/show.mjs';

const app = new Hono();
app.post(
  '/check',
  validator('json', (value, c) => {
    if (typeof value.a !== 'number') return c.json({ bad: value }, 422);
    return { a: value.a + 1 };
  }),
  async (c) => c.json({ valid: c.req.valid('json'), raw: await c.req.json() }),
);
app.post(
  '/throw',
  validator('json', async (value) => {
    if (!Array.isArray(value)) throw new HTTPException(400, { message: 'not a list' });
    return value.length;
  }),
  (c) => c.text(`length ${c.req.valid('json')}`),
);
app.post(
  '/form',
  validator('form', (value) => value),
  (c) => c.json(c.req.valid('form')),
);

const send = (body, type = 'application/json') => ({ method: 'POST', body, headers: { 'Content-Type': type } });
for (const init of [
  send('{"a":1}'),
  send('{"b":1}'),
  send('{bad'),
  send(''),
  send('{"a":1}', 'text/plain'),
  send('{"a":1}', 'application/ld+json; charset=utf-8'),
  send('{"a":1}', 'Application/JSON'),
  send('{"a":1}', 'application/json, text/plain'),
  send('{"a":1}', 'application/json; x="a,b"'),
  send('{"a":1}', 'application/jsonx'),
  { method: 'POST' },
]) {
  await show(app, '/check', init);
}
await show(app, '/throw', send('[1,2]'));
await show(app, '/throw', send('{}'));
// A body that is not a form gives {} to the form target.
await show(app, '/form', send('{"a":1}'));
