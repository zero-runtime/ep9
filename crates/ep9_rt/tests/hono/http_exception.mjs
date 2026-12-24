// HONO-SET 13: HTTPException with a status, a message and a res; getResponse.
import { Hono } from 'hono';
import { HTTPException } from 'hono/http-exception';
import { show } from './lib/show.mjs';

const app = new Hono();
app.get('/401', () => {
  throw new HTTPException(401, { message: 'no token' });
});
app.get('/403', () => {
  throw new HTTPException(403);
});
app.get('/res', () => {
  const res = new Response('custom body', { status: 409, headers: { 'X-Reason': 'conflict' } });
  throw new HTTPException(409, { res });
});
app.get('/cause', () => {
  throw new HTTPException(400, { message: 'bad input', cause: new Error('root') });
});

for (const path of ['/401', '/403', '/res', '/cause']) {
  await show(app, path);
}

const e = new HTTPException(422, { message: 'unprocessable' });
const res = e.getResponse();
print('direct', e.status, e.message, e instanceof Error, res.status, JSON.stringify(await res.text()));
