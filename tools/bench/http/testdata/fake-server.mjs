#!/usr/bin/env node
// ep9 code (R40 W4-1): a fake server for n0.test.mjs. n0.mjs runs it as a server command:
//   node fake-server.mjs [--rps=<n>] [--non2xx=<n>] [--socket=<n>] [--deadline=<n>] [--body=<word>]
//                        [--header=<name>] [--no-health] [--oha-hang] <port>
// GET /health -> 200 "ok" (503 with --no-health); GET /__fake -> the JSON of the options (fake-oha
// reads it, so each server sets the numbers that the fake oha reports for it); any other path ->
// 200 text/plain "<word> <path>" (word "fake", or --body; with --header, one more header
// "<name>: 1"). It ends on SIGTERM.
import http from 'node:http';

const opts = {};
const rest = [];
for (const a of process.argv.slice(2)) {
  const m = /^--([a-z0-9-]+)(?:=(.*))?$/.exec(a);
  if (m) opts[m[1]] = m[2] ?? true;
  else rest.push(a);
}
const cfg = {
  rps: Number(opts.rps ?? 1000),
  non2xx: Number(opts.non2xx ?? 0),
  socket: Number(opts.socket ?? 0),
  deadline: Number(opts.deadline ?? 0),
  hang: Boolean(opts['oha-hang']),
};
const server = http.createServer((req, res) => {
  const chunks = [];
  req.on('data', (d) => chunks.push(d));
  req.on('end', () => {
    if (req.url === '/health') return res.writeHead(opts['no-health'] ? 503 : 200, { 'content-type': 'text/plain' }).end('ok');
    if (req.url === '/__fake') return res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(cfg));
    const head = { 'content-type': 'text/plain' };
    if (opts.header) head[opts.header] = '1';
    res.writeHead(200, head).end(`${opts.body ?? 'fake'} ${req.url}`);
  });
});
server.listen(Number(rest[0]), '127.0.0.1');
