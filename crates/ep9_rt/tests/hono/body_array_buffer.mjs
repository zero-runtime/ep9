// HONO-SET 33: binary bodies: c.body of an ArrayBuffer and of a view with an offset, an echo of
// the request bytes, all byte values, a BOM that stays, an empty buffer, a change of the source
// after the response is made.
import { Hono } from 'hono';
import { show, showBytes } from './lib/show.mjs';

const app = new Hono();
const all = Uint8Array.from({ length: 256 }, (_, i) => i);
const OCTET = { 'Content-Type': 'application/octet-stream' };
app.get('/buffer', (c) => c.body(all.buffer));
app.get('/view', (c) => c.body(all.subarray(3, 20), 200, OCTET));
app.get('/words', (c) => c.body(new Uint16Array([0x0201, 0x0403]), 200, OCTET));
app.get('/data', (c) => c.body(new DataView(all.buffer, 250, 4)));
app.get('/empty', (c) => c.body(new ArrayBuffer(0), 200, OCTET));
app.get('/bom', (c) => c.body(new Uint8Array([0xef, 0xbb, 0xbf, 0x61])));
app.get('/late', (c) => {
  const bytes = new Uint8Array([1, 2, 3]);
  const res = c.body(bytes);
  bytes[0] = 9;
  return res;
});
app.post('/echo', async (c) => c.body(await c.req.arrayBuffer(), 200, { 'X-Type': c.req.header('Content-Type') ?? 'none' }));
app.post('/reverse', async (c) => c.body((await c.req.bytes()).reverse()));

for (const path of ['/buffer', '/view', '/words', '/data', '/empty', '/bom', '/late', '/none']) {
  await showBytes(app, path);
}
await show(app, '/bom');
const post = (body, headers) => ({ method: 'POST', body, headers });
await showBytes(app, '/echo', post(all));
await showBytes(app, '/echo', post(all.buffer, OCTET));
await showBytes(app, '/echo', post(all.subarray(200)));
await showBytes(app, '/echo', post('text \u20ac'));
await showBytes(app, '/echo', post(new URLSearchParams({ a: 'b c' })));
await showBytes(app, '/echo', post());
await showBytes(app, '/reverse', post(new Uint8Array([1, 2, 3, 255])));
