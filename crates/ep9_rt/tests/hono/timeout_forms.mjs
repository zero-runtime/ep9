// HONO-SET 62: hono/timeout: a handler that never settles gets the default answer, an own
// exception or the one of a function; a handler that is in time, one that throws. A long
// timeout that does not fire is cleared, so the process ends at once.
import { Hono } from 'hono';
import { HTTPException } from 'hono/http-exception';
import { timeout } from 'hono/timeout';
import { show } from './lib/show.mjs';

const LONG = 2000000;
const never = () => new Promise(() => {});
const app = new Hono();
app.use('/default', timeout(5));
app.get('/default', never);
app.use('/own', timeout(5, new HTTPException(408, { message: 'too late' })));
app.get('/own', never);
app.use(
  '/function',
  timeout(5, (c) => new HTTPException(503, { message: `slow ${c.req.path}` })),
);
app.get('/function', never);
app.use('/fast', timeout(LONG));
app.get('/fast', async (c) => {
  await null;
  return c.text('fast');
});
app.get('/timer', timeout(LONG), async (c) => {
  await new Promise((resolve) => setTimeout(resolve, 1));
  return c.text('after a timer');
});
app.get('/sync', timeout(LONG), (c) => c.text('sync'));
app.use('/throws', timeout(LONG));
app.get('/throws', () => {
  throw new Error('x');
});
app.onError((e, c) => (e instanceof HTTPException ? e.getResponse() : c.text(`error ${e.message}`, 500)));

for (const path of ['/default', '/own', '/function', '/fast', '/timer', '/sync', '/throws', '/none']) {
  await show(app, path);
}
