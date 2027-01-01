// stress-every: 15
'use strict';
// The ticks behind each list of headers. The first list that goes to the server before its head is complete (32 headers,
// or a trailer) changes the way of all later heads of that connection: the ticks run before the request is handed out.
// So the requests before an invalid one get their answers.
const http = require('node:http');
const { talk, serve } = require('./lib/raw.js');

const lines = (count) => Array.from({ length: count }, (_, i) => `X${i}: ${i}\r\n`).join('');
const get = (path, count = 0) => `GET ${path} HTTP/1.1\r\nHost: a\r\n${lines(count)}\r\n`;
const post = (path, trailer = '') =>
  `POST ${path} HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n0\r\n${trailer}\r\n`;
const invalid = 'GET /bad HTTP/1.1\r\nHost : a\r\n\r\n';

const reads = {
  'few headers': get('/1') + get('/2') + get('/3') + invalid,
  'many in the first': get('/1', 40) + get('/2') + get('/3') + invalid,
  'many in the second': get('/1') + get('/2', 31) + get('/3') + get('/4') + invalid,
  'a trailer': post('/1', 'T: v\r\n') + get('/2') + get('/3') + invalid,
  'a body': post('/1') + get('/2') + get('/3') + invalid,
  'no invalid one': get('/1', 40) + get('/2') + post('/3') + get('/4'),
  'an upgrade': get('/1', 40) + get('/2') + 'GET /up HTTP/1.1\r\nHost: a\r\nConnection: upgrade\r\nUpgrade: x\r\n\r\nrest',
};

const run = async (name, act) => {
  const seen = [];
  const server = http.createServer((req, res) => {
    seen.push(req.url);
    process.nextTick(() => seen.push(`tick ${req.url}`));
    req.resume();
    req.on('end', () => {
      seen.push(`end ${req.url}`);
      res.end(`ok ${req.url}`);
      act?.(req);
    });
    // (which ticks still run behind one that throws is another question)
    if (!act) res.on('close', () => seen.push(`close ${req.url}`));
  });
  server.on('upgrade', (req, socket, head) => (seen.push(`upgrade ${head}`), socket.end('up')));
  server.on('clientError', (e, socket) => (seen.push(e.code), socket.destroy()));
  const want = act ? 'ok /1' : { 'no invalid one': 'ok /4' }[name];
  const text = await serve(server, (port) => talk(port, [reads[name]], want && ((got) => got.includes(want))));
  console.log(name, act ? 'with a throw' : '', '=>', text.match(/HTTP\/1.1 \d+|ok \/\d|\[\w+\]/g)?.join(' '), '|', seen.join(', '));
};

(async () => {
  for (const name of Object.keys(reads)) await run(name);
  process.on('uncaughtException', (e) => console.log('uncaught', e.message));
  for (const name of ['many in the first', 'a trailer', 'no invalid one']) {
    await run(name, (req) => {
      if (req.url === '/1') throw new Error('mine');
    });
  }
})();
