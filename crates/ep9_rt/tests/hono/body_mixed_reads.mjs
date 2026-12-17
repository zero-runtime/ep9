// HONO-SET 32: one request body read in different forms and orders: text, json, bytes and
// arrayBuffer of c.req share a cache; c.req.raw.clone(); a body that the raw request read; the
// text of a body that is not UTF-8 text.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.onError((e, c) => c.json({ error: e.name }, 500));

const forms = {
  text: (c) => c.req.text(),
  json: (c) => c.req.json(),
  bytes: async (c) => Array.from(await c.req.bytes()),
  buffer: async (c) => (await c.req.arrayBuffer()).byteLength,
};
app.post('/order/:list', async (c) => {
  const out = [];
  for (const name of c.req.param('list').split('-')) out.push(await forms[name](c));
  return c.json({ out, used: c.req.raw.bodyUsed });
});
app.post('/together', async (c) => {
  const [text, json, bytes] = await Promise.all([c.req.text(), c.req.json(), c.req.bytes()]);
  return c.json({ text, json, length: bytes.length });
});
app.post('/clone', async (c) => {
  const copy = c.req.raw.clone();
  const before = c.req.raw.bodyUsed;
  const text = await c.req.text();
  return c.json({ before, text, copy: await copy.text(), used: [c.req.raw.bodyUsed, copy.bodyUsed] });
});
app.post('/raw', async (c) => {
  const raw = await c.req.raw.text();
  const again = await c.req.text().catch((e) => e.name);
  return c.json({ raw, again });
});
app.post('/own', async (c) => {
  // The bytes of 2 calls are 2 views of one buffer.
  const first = await c.req.bytes();
  first[0] = 0x5b;
  const second = await c.req.bytes();
  return c.json({ same: first.buffer === second.buffer, first: second[0] });
});

const json = { method: 'POST', body: '[1,"\u00e9"]', headers: { 'Content-Type': 'application/json' } };
for (const list of ['text-json-bytes-buffer', 'buffer-text-json', 'json-bytes-text', 'bytes-buffer-json']) {
  await show(app, `/order/${list}`, json);
  await show(app, `/order/${list}`, { method: 'POST', body: '[2]' });
}
await show(app, '/order/text-json', { method: 'POST', body: 'no json' });
await show(app, '/together', json);
await show(app, '/clone', { method: 'POST', body: 'clone me' });
await show(app, '/raw', { method: 'POST', body: 'raw first' });
await show(app, '/own', { method: 'POST', body: '{1]' });

const latin1 = new Uint8Array([0xe9, 0x41]);
for (const type of ['text/plain', 'text/plain; charset=iso-8859-1', 'application/octet-stream']) {
  await show(app, '/order/text-buffer', { method: 'POST', body: latin1, headers: { 'Content-Type': type } });
}
const bom = new Uint8Array([0xef, 0xbb, 0xbf, 0x41]);
for (const type of ['text/plain', 'application/octet-stream']) {
  await show(app, '/order/text-bytes', { method: 'POST', body: bom, headers: { 'Content-Type': type } });
}
