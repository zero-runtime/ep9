// stress-every: 20
'use strict';
// Names that a program cut out of a text with a character above U+00FF: such a string has two bytes for each character,
// and it is the same name.
const http = require('node:http');
const net = require('node:net');
const { talk, serve, show } = require('./lib/raw.js');

const cut = (s) => `\u20ac${s}\u20ac`.slice(1, -1);
const LENGTH = cut('Content-Length');
const CODING = cut('Transfer-Encoding');
const DISPOSITION = cut('Content-Disposition');

const answers = {
  '/set-length': (res) => res.setHeader(LENGTH, 5),
  '/set-coding': (res) => res.setHeader(CODING, 'chunked'),
  '/set-both': (res) => (res.setHeader(LENGTH, 5), res.setHeader(CODING, 'chunked')),
  '/head-object': (res) => res.writeHead(200, { [LENGTH]: 5 }),
  '/head-list': (res) => res.writeHead(200, [LENGTH, 5]),
  '/head-coding': (res) => res.writeHead(200, [CODING, 'chunked']),
  '/disposition': (res) => (res.setHeader(LENGTH, 5), res.setHeader(DISPOSITION, 'a; b="\xe9"')),
  '/remove': (res) => (res.setHeader('Content-Length', 9), res.removeHeader(LENGTH), res.removeHeader(CODING)),
};
const server = http.createServer((req, res) => {
  answers[req.url](res);
  res.write('he');
  res.end('llo');
});

/** The head and the body that a client puts on the wire. */
const sent = (options) =>
  new Promise((done) => {
    const server = net.createServer((socket) => {
      let got = '';
      socket.on('data', (d) => {
        got += d.toString('latin1');
        if (got.endsWith('llo') || got.endsWith('0\r\n\r\n')) {
          socket.end('HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n');
          server.close(() => done(got.replace(/127.0.0.1:\d+/, 'HOST')));
        }
      });
    });
    server.listen(0, '127.0.0.1', () => {
      const req = http.request({ host: '127.0.0.1', port: server.address().port, agent: false, ...options });
      req.write('he');
      req.end('llo');
    });
  });

(async () => {
  await serve(server, async (port) => {
    for (const path of Object.keys(answers)) {
      show(path, await talk(port, [`GET ${path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n`]));
    }
  });
  for (const method of ['GET', 'POST']) {
    show(`${method} length`, await sent({ method, headers: { [LENGTH]: 5 } }));
    show(`${method} coding`, await sent({ method, headers: [CODING, 'chunked', 'Host', 'a'] }));
  }
  // a second line of such a name does not join the first one
  for (const name of ['Content-Length', 'Authorization', 'If-Modified-Since', 'Proxy-Authorization', 'Something-Else']) {
    const to = {};
    const message = new http.IncomingMessage();
    for (const [i, n] of [name, cut(name), cut(name).toLowerCase()].entries()) message._addHeaderLine(n, `v${i}`, to);
    console.log(name, to);
  }
  // the status of an error with such a code
  const strict = http.createServer(() => {});
  strict.on('connection', (socket) => {
    socket.on('data', () => socket.emit('error', Object.assign(new Error('x'), { code: cut('HPE_HEADER_OVERFLOW') })));
  });
  await serve(strict, async (port) => show('code', await talk(port, ['GET / HTTP/1.1\r\n'])));
})();
