#!/usr/bin/env node
// ep9 code (R40 W4-1): the node side of N0. It serves the app of app.mjs with @hono/node-server
// 2.1.13 and its default options (MD-3): only fetch, port and hostname are given. Run it with
// NODE_ENV=production (n0.mjs --env).
//   node serve-node.mjs <port>       (0 = any free port)
// When it listens it prints "listening <port>" to stdout. It ends on SIGTERM (node's default).
import { serve } from '@hono/node-server';
import app from './app.mjs';

const arg = process.argv[2];
if (process.argv.length !== 3 || !/^[0-9]+$/.test(arg) || Number(arg) > 65535) {
  process.stderr.write('usage: node serve-node.mjs <port>\n');
  process.exit(2);
}
serve({ fetch: app.fetch, port: Number(arg), hostname: '127.0.0.1' }, (info) => {
  process.stdout.write(`listening ${info.port}\n`);
});
