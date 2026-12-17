// HONO-SET 1: c.text and a plain Response (hono's text/plain; charset=UTF-8 against the
// Response default text/plain;charset=UTF-8).
import { Hono } from 'hono';
import { show, showFetch } from './lib/show.mjs';

const app = new Hono();
app.get('/', (c) => c.text('Hi'));
app.get('/raw', () => new Response('raw body'));
app.get('/empty', (c) => c.text(''));
app.get('/unicode', (c) => c.text('héllo wörld ✓ \u{1f600}'));
app.get('/status', (c) => c.text('made', 201));
app.get('/headers', (c) => c.text('with headers', 200, { 'X-One': '1', 'x-two': 'two' }));
app.get('/req', (c) => c.text(`q=${c.req.query('q')} x-req=${c.req.header('x-req')}`));

for (const path of ['/', '/raw', '/empty', '/unicode', '/status', '/headers']) {
  await show(app, path);
}
// app.fetch with a Request of the program's own.
await showFetch(app, new Request('http://localhost/req?q=1', { headers: { 'X-Req': 'r' } }));
