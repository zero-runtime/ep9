// HONO-SET 66: hono/csrf: the Origin and the Sec-Fetch-Site header with the default options, a
// text, a list and functions; safe methods; content types that are not a form.
import { Hono } from 'hono';
import { csrf } from 'hono/csrf';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/default', csrf());
app.use('/text', csrf({ origin: 'http://ok.example' }));
app.use('/list', csrf({ origin: ['http://ok.example', 'http://a.ok'], secFetchSite: 'same-site' }));
app.use(
  '/function',
  csrf({
    origin: async (origin, c) => origin.endsWith('.ok') && c.req.path === '/function',
    secFetchSite: ['same-origin', 'none'],
  }),
);
app.all('/:x', (c) => c.text(`pass ${c.req.method}`));

const form = { 'Content-Type': 'application/x-www-form-urlencoded' };
for (const path of ['/default', '/text', '/list', '/function']) {
  for (const headers of [
    { ...form, Origin: 'http://localhost' },
    { ...form, Origin: 'http://ok.example' },
    { ...form, Origin: 'http://a.ok' },
    form,
    { ...form, 'Sec-Fetch-Site': 'same-origin' },
    { ...form, 'Sec-Fetch-Site': 'none', Origin: 'http://bad.example' },
    { ...form, 'Sec-Fetch-Site': 'same-site' },
  ]) {
    const name = [headers.Origin ?? '-', headers['Sec-Fetch-Site'] ?? '-'].join(' ');
    const res = await app.request(path, { method: 'POST', headers });
    print(path, name, res.status, await res.text());
  }
}
for (const [method, type] of [
  ['POST', 'application/json'],
  ['POST', 'multipart/form-data; boundary=x'],
  ['POST', 'TEXT/PLAIN'],
  ['POST', undefined],
  ['DELETE', undefined],
  ['GET', 'text/plain'],
  ['HEAD', undefined],
  ['OPTIONS', undefined],
]) {
  await show(app, '/default', { method, headers: type ? { 'Content-Type': type } : {} });
}
