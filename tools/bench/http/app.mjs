// ep9 code (R40 W4-0/W4-1): the one hono app of the HTTP bench kit. B0 (b0.mjs) calls its fetch
// in-process; N0 serves it: node through @hono/node-server (serve-node.mjs), ep9 by the default
// export (MD-8). Only the serve line differs between the sides.
//
//   GET  /health         "ok" (the start check of n0.mjs)
//   20 more routes       "ok" each (the 12 routes of the hono router bench + 8 of the same shape),
//                        so that the router has work
//   HR1  GET  /             c.text('Hi')
//   HR2  GET  /json         c.json({ message: 'Hello, World!' })
//   HR3  GET  /id/:id       param + query + 1 set header
//   HR4  POST /json         c.json(await c.req.json())
//   HR5  GET  /mw/user/:id  3 middlewares with await next(), cors(), secureHeaders() (no nonce), c.json
//
// The routes and their outputs are fixed: B0 and N0 check every answer against node's.
import { Hono } from 'hono';
import { cors } from 'hono/cors';
import { secureHeaders } from 'hono/secure-headers';

const app = new Hono();
const ok = (c) => c.text('ok');

app.get('/health', ok);

app.get('/user', ok);
app.get('/user/comments', ok);
app.get('/user/avatar', ok);
app.get('/user/lookup/username/:username', ok);
app.get('/user/lookup/email/:address', ok);
app.get('/event/:id', ok);
app.get('/event/:id/comments', ok);
app.post('/event/:id/comment', ok);
app.get('/map/:location/events', ok);
app.get('/status', ok);
app.get('/very/deeply/nested/route/hello/there', ok);
app.get('/static/*', ok);
app.get('/posts', ok);
app.get('/posts/:id', ok);
app.put('/posts/:id', ok);
app.delete('/posts/:id', ok);
app.get('/posts/:id/comments', ok);
app.post('/posts/:id/comments', ok);
app.get('/api/v1/items/:itemId', ok);
app.get('/api/v1/search', ok);

// HR1
app.get('/', (c) => c.text('Hi'));
// HR2
app.get('/json', (c) => c.json({ message: 'Hello, World!' }));
// HR3
app.get('/id/:id', (c) => {
  c.header('x-powered-by', 'benchmark');
  return c.text(`${c.req.param('id')} ${c.req.query('name')}`);
});
// HR4
app.post('/json', async (c) => c.json(await c.req.json()));
// HR5
app.use('/mw/*', async (_c, next) => {
  await next();
});
app.use('/mw/*', async (c, next) => {
  c.set('t', 1);
  await next();
});
app.use('/mw/*', async (c, next) => {
  await next();
  c.header('x-mw', '3');
});
app.use('/mw/*', cors());
app.use('/mw/*', secureHeaders());
app.get('/mw/user/:id', (c) => c.json({ id: c.req.param('id') }));

export default app;
