// ep9 code (R40 W4-4): the ep9 side of the HTTP bench kit, the twin of serve-node.mjs. It serves the
// app of app.mjs with Ep9.serve and its default options: only fetch, port and hostname are given.
//   ep9rt serve-ep9.mjs <port>       (0 = any free port)
// When it listens it prints "listening <port>" to stdout. It ends on SIGTERM (the OS default).
import app from './app.mjs';

const arg = process.argv[2];
if (process.argv.length !== 3 || !/^[0-9]+$/.test(arg) || Number(arg) > 65535) {
  process.stderr.write('usage: ep9rt serve-ep9.mjs <port>\n');
  process.exit(2);
}
const server = Ep9.serve({ fetch: app.fetch, port: Number(arg), hostname: '127.0.0.1' });
process.stdout.write(`listening ${server.port}\n`);
