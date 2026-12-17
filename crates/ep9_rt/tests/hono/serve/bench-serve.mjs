// ep9 code (R40 W4-4): the bench app (bench-app.mjs, a byte copy of tools/bench/http/app.mjs) on
// Ep9.serve, with one more route that stops the server.
import app from './bench-app.mjs';

const server = Ep9.serve({
  fetch(req) {
    if (req.method === 'DELETE' && req.url.endsWith('/stop')) {
      server.stop();
      return new Response('stopping');
    }
    return app.fetch(req);
  },
  port: 0,
});
process.stdout.write(`listening ${server.port}\n`);
