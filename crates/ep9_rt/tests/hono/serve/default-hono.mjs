// ep9 code (R40 W4-4): the default-export rule (ep9rt --port) with a hono app.
import { Hono } from 'hono';

const app = new Hono();
app.get('/', (c) => c.text('from hono'));
app.get('/stop', (c) => {
  setImmediate(() => process.exit(0));
  return c.text('stopping');
});

export default app;
