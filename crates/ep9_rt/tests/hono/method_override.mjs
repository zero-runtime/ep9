// HONO-SET 51: hono/method-override with the header option and with the query option: the new
// method, the body and the headers that go with it, a method with no body, a GET that is not
// changed. (The form option needs FormData, which ep9_rt does not have yet.)
import { Hono } from 'hono';
import { methodOverride } from 'hono/method-override';
import { show } from './lib/show.mjs';

async function run(option) {
  const app = new Hono();
  app.use('*', methodOverride({ app, ...option }));
  for (const method of ['get', 'post', 'put', 'delete']) {
    app[method]('/r', async (c) =>
      c.json({ method, body: method === 'get' ? null : await c.req.text(), headers: c.req.header(), url: c.req.url }),
    );
  }
  print('option', JSON.stringify(option));
  await show(app, '/r', { method: 'POST', body: 'b0' });
  await show(app, '/r?_method=DELETE&x=1', {
    method: 'POST',
    body: 'b1',
    headers: { 'X-Method': 'PUT', 'X-K': '1' },
  });
  await show(app, '/r?_method=GET', {
    method: 'POST',
    body: 'b2',
    headers: { 'X-Method': 'GET', 'Content-Length': '2' },
  });
  await show(app, '/r?_method=PATCH', { method: 'PUT', body: 'b3', headers: { 'X-Method': 'PATCH' } });
  await show(app, '/r?_method=PUT', { headers: { 'X-Method': 'PUT' } });
}

await run({ header: 'X-Method' });
await run({ query: '_method' });
