// HONO-SET 56: the options of cors: the origin as a text, a list and an async function; the
// methods as a list and a function; credentials, maxAge, exposeHeaders, allowHeaders; Vary.
import { Hono } from 'hono';
import { cors } from 'hono/cors';
import { show } from './lib/show.mjs';

const app = new Hono();
app.use('/one/*', cors({ origin: 'http://one.example' }));
app.use(
  '/list/*',
  cors({
    origin: ['http://a.example', 'http://b.example'],
    allowHeaders: ['X-A', 'X-B'],
    allowMethods: ['POST', 'GET'],
    exposeHeaders: ['X-E', 'X-F'],
    maxAge: 600,
    credentials: true,
  }),
);
app.use(
  '/function/*',
  cors({
    origin: async (origin, c) => (origin.endsWith('.ok') || c.req.query('open') ? origin : null),
    allowMethods: async (origin) => (origin === 'http://x.ok' ? ['PUT'] : []),
    maxAge: 0,
  }),
);
app.all('*', (c) => c.text('body', 200, { Vary: 'Accept' }));

const run = async (path, origins) => {
  for (const Origin of origins) {
    const headers = { 'Access-Control-Request-Headers': 'x-q,x-r' };
    if (Origin) headers.Origin = Origin;
    print('origin', Origin);
    await show(app, path, { headers });
    await show(app, path, { method: 'OPTIONS', headers });
  }
};
await run('/one/x', ['http://one.example', 'http://two.example', undefined]);
await run('/list/x', ['http://b.example', 'http://c.example']);
await run('/function/x', ['http://x.ok', 'http://y.ok', 'http://no.example']);
await run('/function/x?open=1', ['http://no.example']);
