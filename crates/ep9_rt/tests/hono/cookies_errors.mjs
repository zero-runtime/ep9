// HONO-SET 65: the cookies that setCookie refuses: a bad name, ";" in an option, a Max-Age or an
// Expires of more than 400 days, Partitioned with no Secure, the rules of the __Secure- and
// __Host- prefixes; and the ones at the edge that it takes.
import { Hono } from 'hono';
import { setCookie } from 'hono/cookie';
import { show } from './lib/show.mjs';

const CASES = [
  ['a b', 'v'],
  ['', 'v'],
  ['a=b', 'v'],
  ['\u3042', 'v'],
  ['a', 'v', { domain: 'x;y' }],
  ['a', 'v', { path: '/\r' }],
  ['a', 'v', { sameSite: 'lax\n' }],
  ['a', 'v', { priority: 'low;' }],
  ['a', 'v', { maxAge: 34560001 }],
  ['a', 'v', { maxAge: 34560000 }],
  ['a', 'v', { expires: new Date(Date.UTC(9999, 0)) }],
  ['a', 'v', { partitioned: true }],
  ['a', 'v', { partitioned: true, secure: true }],
  ['__Secure-a', 'v'],
  ['__secure-a', 'v', { secure: true }],
  ['__Host-a', 'v'],
  ['__Host-a', 'v', { secure: true, path: '/x' }],
  ['__Host-a', 'v', { secure: true, domain: 'd' }],
  ['__Host-a', 'v', { secure: true }],
];
const app = new Hono();
app.onError((e, c) => c.text(`${e.name}: ${e.message}`, 500));
app.get('/set/:i', (c) => {
  setCookie(c, ...CASES[Number(c.req.param('i'))]);
  return c.text('taken');
});
for (let i = 0; i < CASES.length; i++) await show(app, `/set/${i}`);
