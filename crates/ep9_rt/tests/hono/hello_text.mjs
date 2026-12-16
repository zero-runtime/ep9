// HONO-SET 1: c.text and a plain Response (hono's text/plain; charset=UTF-8 against the
// Response default text/plain;charset=UTF-8).
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/', (c) => c.text('Hi'));
app.get('/raw', () => new Response('raw body'));
app.get('/empty', (c) => c.text(''));
app.get('/unicode', (c) => c.text('héllo wörld ✓ \u{1f600}'));
app.get('/status', (c) => c.text('made', 201));
app.get('/headers', (c) => c.text('with headers', 200, { 'X-One': '1', 'x-two': 'two' }));

for (const path of ['/', '/raw', '/empty', '/unicode', '/status', '/headers']) {
  await show(app, path);
}
