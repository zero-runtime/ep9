// HONO-SET 64: hono/cookie: getCookie of one name, of all names and with a prefix; setCookie
// with all options and with prefixes; deleteCookie; generateCookie.
import { Hono } from 'hono';
import { deleteCookie, generateCookie, getCookie, setCookie } from 'hono/cookie';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/get', (c) =>
  c.json({
    a: getCookie(c, 'a') ?? null,
    all: getCookie(c),
    secure: getCookie(c, 'k', 'secure') ?? null,
    host: getCookie(c, 'k', 'host') ?? null,
    missing: getCookie(c, 'missing') === undefined,
  }),
);
app.get('/set', (c) => {
  setCookie(c, 'a', 'v 1;\u3042%');
  setCookie(c, 'b', '2', {
    path: '/p',
    domain: 'ex.example',
    maxAge: 1000.7,
    expires: new Date(Date.UTC(2020, 0, 2, 3, 4, 5)),
    httpOnly: true,
    secure: true,
    sameSite: 'lax',
    priority: 'high',
    partitioned: true,
  });
  setCookie(c, 'k', 's', { prefix: 'secure' });
  setCookie(c, 'k', 'h', { prefix: 'host', path: '/x', domain: 'd.example' });
  setCookie(c, 'zero', '', { maxAge: 0, sameSite: 'None' });
  return c.text('set');
});
app.get('/delete', (c) => {
  const first = deleteCookie(c, 'a', { path: '/q' });
  const second = deleteCookie(c, 'k', { prefix: 'secure' });
  return c.json({ first: first ?? null, second: second ?? null });
});
app.get('/generate', (c) => c.text([generateCookie('g', 'x', { maxAge: -1 }), generateCookie('g', 'y', { path: '' })].join(' | ')));

const cookie = 'a=1; b="q q"; c=%E3%81%82; a=2; bad name=1; =x; d; __Secure-k=sec; __Host-k=host; e=%zz; f=a=b; g=';
await show(app, '/get', { headers: { Cookie: cookie } });
await show(app, '/get', { headers: { Cookie: 'other=1;a=no-space;\tb = spaces ' } });
await show(app, '/get');
await show(app, '/set');
await show(app, '/delete', { headers: { Cookie: 'a=old; __Secure-k=sec' } });
await show(app, '/delete');
await show(app, '/generate');
await show(app, '/none', { headers: { Cookie: cookie } });
