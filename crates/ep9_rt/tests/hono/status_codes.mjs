// HONO-SET 36: the status of a response: the null body status codes 204, 205 and 304 with and
// without a body, the ends of the range (599, 600, 199, 99), c.status with json, text and html,
// and an argument that wins over c.status.
import { Hono } from 'hono';
import { show } from './lib/show.mjs';

const app = new Hono();
app.onError((e, c) => c.json({ error: e.name }, 500));
app.get('/null/:n', (c) => c.body(null, Number(c.req.param('n'))));
app.get('/body/:n', (c) => c.body('x', Number(c.req.param('n'))));
app.get('/json/:n', (c) => {
  c.status(Number(c.req.param('n')));
  return c.json({ status: 'json' });
});
app.get('/html/:n', (c) => {
  c.status(Number(c.req.param('n')));
  return c.html('<p>status</p>');
});
app.get('/text/:n', (c) => {
  c.status(Number(c.req.param('n')));
  return c.text('argument', 201);
});
app.get('/twice', (c) => {
  c.status(400);
  c.status(402);
  return c.text('last one');
});

for (const path of [
  '/null/204',
  '/null/205',
  '/null/304',
  '/null/200',
  '/body/204',
  '/body/205',
  '/body/304',
  '/body/599',
  '/body/600',
  '/body/200',
  '/body/199',
  '/body/x',
  '/json/202',
  '/json/99',
  '/json/204',
  '/html/404',
  '/html/500',
  '/text/404',
  '/twice',
]) {
  await show(app, path);
}
const res = new Response('x', { status: 299, statusText: 'Custom' });
print('direct', res.status, res.statusText, res.ok, new Response(null, { status: 300 }).ok);
