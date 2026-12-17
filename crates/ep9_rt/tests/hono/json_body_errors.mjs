// HONO-SET 31: c.req.json of a bad body, an empty body, no body, a body with a BOM and one with
// bad UTF-8; the error reaches onError; a handler that catches it; a second json() of one body.
import { Hono } from 'hono';
import { HTTPException } from 'hono/http-exception';
import { show } from './lib/show.mjs';

const app = new Hono();
app.onError((e, c) => {
  if (e instanceof HTTPException) return e.getResponse();
  return c.json({ error: e.name, syntax: e instanceof SyntaxError }, 500);
});
app.post('/json', async (c) => c.json({ value: await c.req.json() }));
app.post('/catch', async (c) => {
  const value = await c.req.json().catch(() => 'default');
  return c.json({ value });
});
app.post('/throw', async (c) => {
  try {
    return c.json(await c.req.json());
  } catch (cause) {
    throw new HTTPException(400, { message: 'the body is not JSON', cause });
  }
});
app.post('/twice', async (c) => {
  const names = [];
  for (let i = 0; i < 2; i++) names.push(await c.req.json().catch((e) => e.name));
  return c.json({ names, text: await c.req.text() });
});

const bodies = ['{"a":1}', '{bad', '', undefined, '\ufeff{"a":1}', '{"a":1}x', 'null', '"text"', ' [1 , 2] '];
for (const body of bodies) {
  await show(app, '/json', { method: 'POST', body });
}
await show(app, '/json', { method: 'POST', body: new Uint8Array([0x22, 0xff, 0x41, 0x22]) });
for (const path of ['/catch', '/throw', '/twice']) {
  await show(app, path, { method: 'POST', body: '{"a":1}' });
  await show(app, path, { method: 'POST', body: '[1,' });
}
