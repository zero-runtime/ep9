// ep9 code (R40 W4-4): the program of crates/ep9_rt/tests/serve_alloc.rs: HR1 of the bench app (a
// hono app, GET / gives c.text('Hi')) on Ep9.serve. It prints "listening <port>".
import { Hono } from 'hono';

const app = new Hono();
app.get('/', (c) => c.text('Hi'));
app.get('/stop', (c) => {
  server.stop();
  return c.text('stopping');
});
const server = Ep9.serve({ fetch: app.fetch, port: 0 });
print(`listening ${server.port}`);
