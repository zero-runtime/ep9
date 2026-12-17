// HONO-SET 57: secureHeaders() with the default options: the headers that it sets, those that a
// handler set before, with poweredBy before and after it, on a 404 and on an error.
import { Hono } from 'hono';
import { poweredBy } from 'hono/powered-by';
import { secureHeaders } from 'hono/secure-headers';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/default/*', secureHeaders());
app.use('/inside/*', secureHeaders(), poweredBy());
app.use('/outside/*', poweredBy(), secureHeaders());
app.use('/powered/*', poweredBy());
app.use('/named/*', poweredBy({ serverName: 'ep9' }));
app.get('/:group/x', (c) => c.text('x'));
app.get('/:group/own', (c) => c.text('own', 200, { 'X-Frame-Options': 'DENY', 'X-Powered-By': 'handler' }));
app.get('/:group/fail', () => {
  throw new Error('f');
});
app.onError((e, c) => c.text('failed', 500));

for (const path of [
  '/default/x',
  '/default/own',
  '/default/none',
  '/default/fail',
  '/inside/x',
  '/outside/x',
  '/powered/x',
  '/powered/own',
  '/named/x',
  '/open/x',
]) {
  await show(app, path);
}
