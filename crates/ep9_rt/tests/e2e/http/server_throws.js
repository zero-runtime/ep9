// stress-every: 1000
'use strict';
// A listener that throws, in a program that goes on. A throw below the parser ends the connection with 400: also one in
// a tick behind a part of a body, where 'data' comes the first time. Other connections stay.
const http = require('node:http');
const { talk, serve, show } = require('./lib/raw.js');

const log = [];
process.on('uncaughtException', (e) => log.push(`uncaught ${e.message}`));
const places = {
  'request': () => {
    throw new Error('request');
  },
  'data': (req) => req.on('data', () => {
    throw new Error('data');
  }),
  'data later': (req) => {
    let n = 0;
    req.on('data', () => {
      if (++n === 2) throw new Error('data later');
    });
  },
  'tick': () => process.nextTick(() => {
    throw new Error('tick');
  }),
  'two ticks': () => {
    process.nextTick(() => {
      throw new Error('tick 1');
    });
    process.nextTick(() => log.push('tick 2'));
  },
  'job': () => queueMicrotask(() => {
    throw new Error('job');
  }),
  'rejection': () => {
    Promise.reject(new Error('rejection'));
  },
};
const post = (path, parts, more = '') =>
  `POST ${path} HTTP/1.1\r\nHost: a\r\n${more}Transfer-Encoding: chunked\r\n\r\n${parts.map((p) => `${p.length}\r\n${p}\r\n`).join('')}0\r\n\r\n`;
const last = 'Connection: close\r\n';
const server = http.createServer((req, res) => {
  const name = decodeURIComponent(req.url.slice(1));
  log.push(`request ${name}`);
  req.on('error', (e) => log.push(`error ${name} ${e.code}`));
  req.on('close', () => log.push(`close ${name} ${req.complete}`));
  res.on('error', () => {});
  places[name]?.(req);
  let body = '';
  req.on('data', (d) => (body += d));
  req.on('end', () => res.end(`${name} ${body}`));
});
server.on('connection', (socket) => socket.on('close', () => log.push('closed')));
serve(server, async (port) => {
  for (const name of Object.keys(places)) {
    const path = `/${encodeURIComponent(name)}`;
    // (the parser says what happened with the next bytes)
    const threw = () => log.some((line) => line.startsWith('uncaught'));
    const text = await talk(port, [post(path, ['ab', 'cd']), { when: threw }, post('/next', ['ef'], last)]);
    // (the end of the socket comes a moment after its last byte)
    while (!log.includes('closed')) await new Promise((done) => setTimeout(done, 1));
    show(name, text);
    console.log(log.splice(0).join('; '));
  }
  show('another connection', await talk(port, [post('/next', ['ef'], last)]));
});
