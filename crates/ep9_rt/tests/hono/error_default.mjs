// HONO-SET 11: a throw in a handler gives hono's default 500 "Internal Server Error" (hono
// prints the error with console.error: stderr is not compared).
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/sync', () => {
  throw new Error('sync failure');
});
app.get('/async', async () => {
  await null;
  throw new TypeError('async failure');
});
app.use('/mw/*', async () => {
  throw new RangeError('middleware failure');
});
app.get('/mw/x', (c) => c.text('never'));
app.get('/ok', (c) => c.text('fine'));

for (const path of ['/sync', '/async', '/mw/x', '/ok']) {
  await show(app, path);
}
