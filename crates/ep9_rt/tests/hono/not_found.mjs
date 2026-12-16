// HONO-SET 10: the default 404 and app.notFound.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const plain = new Hono();
plain.get('/here', (c) => c.text('here'));
await show(plain, '/here');
await show(plain, '/nowhere');
await show(plain, '/here', { method: 'POST' });

const custom = new Hono();
custom.get('/here', (c) => c.text('here'));
custom.notFound((c) => c.json({ error: 'not found', path: c.req.path }, 404));
await show(custom, '/nowhere/deep?x=1');

const notFoundInHandler = new Hono();
notFoundInHandler.get('/maybe/:id', (c) => (c.req.param('id') === '1' ? c.text('one') : c.notFound()));
await show(notFoundInHandler, '/maybe/1');
await show(notFoundInHandler, '/maybe/2');
