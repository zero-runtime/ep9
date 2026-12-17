// HONO-SET 27: the decoding of a path and of a parameter: an encoded slash, "%25", a bad "%",
// good and bad sequences in one value, a route with a non-ASCII path, dot segments, "+".
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/f/:n', (c) => c.json({ n: c.req.param('n'), path: c.req.path, url: c.req.url }));
app.get('/caf\u00e9', (c) => c.text('coffee'));
app.get('/\u30c6/:x', (c) => c.json(c.req.param()));
app.get('/a/*', (c) => c.json({ path: c.req.path }));
app.get('/b', (c) => c.text('b'));

for (const path of [
  '/f/a%2Fb',
  '/f/a%5Cb',
  '/f/%25',
  '/f/%2525',
  '/f/%2541',
  '/f/100%',
  '/f/%E0%A4%A',
  '/f/%E3%81%82%zz',
  '/f/%E3%81%82%FF',
  '/f/a+b',
  '/f/a%20b',
  '/f/a/b',
  '/caf%C3%A9',
  '/caf\u00e9',
  '/caf%c3%a9/',
  '/%E3%83%86/%E3%81%82',
  '/a/../b',
  '/a/%2e%2e/b',
  '/a//c',
  '/a/x%20y?z=%',
  '/a/w#frag',
  '/%zz',
]) {
  await show(app, path);
}
