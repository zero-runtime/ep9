// HONO-SET 37: c.redirect with 301, 303, 307 and 308, a URL object, a location that is not
// ASCII or not Latin-1, from a middleware, with other headers and cookies, with c.status.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/private/*', async (c, next) => {
  if (!c.req.query('ok')) return c.redirect(`/login?from=${encodeURIComponent(c.req.path)}`, 303);
  await next();
});
app.get('/private/page', (c) => c.text('in'));
app.get('/url', (c) => c.redirect(new URL('https://example.com/a?b#c'), 308));
app.get('/wide', (c) => c.redirect('/\u3042?q=\u3044&r=%20', 307));
app.get('/latin', (c) => c.redirect('/caf\u00e9'));
app.get('/space', (c) => c.redirect('/a b'));
app.get('/empty', (c) => c.redirect(''));
app.get('/headers', (c) => {
  c.header('X-R', '1');
  c.header('Set-Cookie', 'a=1', { append: true });
  c.header('Set-Cookie', 'b=2', { append: true });
  return c.redirect('/t', 301);
});
app.get('/status', (c) => {
  c.status(404);
  return c.redirect('/wins');
});
app.get('/bad', (c) => {
  try {
    return c.redirect('/a\nb');
  } catch (e) {
    return c.text(`refused ${e.name}`);
  }
});

for (const path of [
  '/private/page',
  '/private/page?ok=1',
  '/url',
  '/wide',
  '/latin',
  '/space',
  '/empty',
  '/headers',
  '/status',
  '/bad',
  '/none',
]) {
  await show(app, path);
}
