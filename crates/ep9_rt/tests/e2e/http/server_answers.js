// stress-every: 1000
'use strict';
// The answers of a server: each form of writeHead, the headers of its own, bodies, pipelining, keep-alive.
const http = require('node:http');
const { talk, serve, show } = require('./lib/raw.js');

const get = (path, more = '', version = '1.1') => `GET ${path} HTTP/${version}\r\nHost: a\r\n${more}\r\n`;
const last = 'Connection: close\r\n';

let seen = 0;
const routes = {
  '/end': (req, res) => res.end('hello'),
  '/empty': (req, res) => res.end(),
  '/buffer': (req, res) => res.end(Buffer.from([0x68, 0x69, 0xff])),
  '/utf8': (req, res) => res.end('h\u00e9llo \u20ac'),
  '/latin1': (req, res) => res.end('h\u00e9', 'latin1'),
  '/chunks': (req, res) => {
    res.write('one');
    res.write(Buffer.from('two'));
    res.end('three');
  },
  '/chunks-late': (req, res) => {
    res.write('one');
    setImmediate(() => {
      res.write('two');
      setImmediate(() => res.end());
    });
  },
  '/length': (req, res) => {
    res.setHeader('Content-Length', 5);
    res.write('he');
    res.end('llo');
  },
  '/trailer': (req, res) => {
    res.setHeader('Trailer', 'X-T');
    res.write('a');
    res.addTrailers({ 'X-T': 'v' });
    res.end();
  },
  '/head-object': (req, res) => res.writeHead(201, { 'X-A': 1, 'x-list': ['a', 'b'], 'Set-Cookie': ['c=1', 'd=2'] }).end('x'),
  '/head-reason': (req, res) => res.writeHead(299, 'My Reason', { 'X-A': 'b' }).end('x'),
  '/head-flat': (req, res) => res.writeHead(200, ['A', '1', 'A', '2']).end('x'),
  '/head-pairs': (req, res) => res.writeHead(200, [['A', '1'], ['B', '2']]).end('x'),
  '/head-merge': (req, res) => {
    res.setHeader('A', 'old');
    res.setHeader('B', 'kept');
    res.writeHead(200, { a: 'new', C: 'more' }).end('x');
  },
  '/head-merge-flat': (req, res) => {
    res.setHeader('A', 'old');
    res.writeHead(200, ['a', '1', 'a', '2']).end('x');
  },
  '/head-unknown': (req, res) => res.writeHead(499).end('x'),
  '/head-own-text': (req, res) => {
    http.STATUS_CODES[498] = 'Mine';
    res.writeHead(498).end('x');
    delete http.STATUS_CODES[498];
  },
  '/status-message': (req, res) => {
    res.statusCode = 404;
    res.statusMessage = 'Gone Fishing';
    res.end();
  },
  '/204': (req, res) => {
    res.statusCode = 204;
    res.end('never seen');
  },
  '/304': (req, res) => {
    res.writeHead(304);
    res.end();
  },
  '/no-date': (req, res) => {
    res.sendDate = false;
    res.end('x');
  },
  '/own-date': (req, res) => {
    res.setHeader('Date', 'Mon, 01 Jan 2024 00:00:00 GMT');
    res.end('x');
  },
  '/close': (req, res) => {
    res.setHeader('Connection', 'close');
    res.end('x');
  },
  '/keep': (req, res) => {
    res.setHeader('Keep-Alive', 'timeout=9');
    res.end('x');
  },
  '/remove': (req, res) => {
    res.removeHeader('connection');
    res.removeHeader('transfer-encoding');
    res.removeHeader('date');
    res.write('x');
    res.end('y');
  },
  '/flush': (req, res) => {
    res.flushHeaders();
    setImmediate(() => res.end('late'));
  },
  '/processing': (req, res) => {
    res.writeProcessing();
    res.writeEarlyHints({ link: '</a.css>; rel=preload; as=style', 'x-trace': 'id' });
    res.writeEarlyHints({ link: ['</a.css>; rel=preload', '</b.js>; rel=preload'] });
    res.writeEarlyHints({ link: [] });
    res.end('x');
  },
  '/echo': (req, res) => {
    const parts = [];
    req.on('data', (d) => (seen = parts.push(d.toString())));
    req.on('end', () => res.end(`${req.method} ${parts.join('|')} ${JSON.stringify(req.trailers)}`));
  },
};

(async () => {
  const server = http.createServer((req, res) => routes[req.url](req, res));
  await serve(server, async (port) => {
    for (const path of Object.keys(routes)) {
      if (path !== '/echo') show(path, await talk(port, [get(path, last)]));
    }
    for (const path of ['/end', '/empty', '/chunks', '/length', '/remove']) {
      show(`${path} 1.0`, await talk(port, [get(path, '', '1.0')]));
      show(`${path} HEAD`, await talk(port, [get(path, last).replace('GET', 'HEAD')]));
    }
    show('1.0 with te', await talk(port, [get('/chunks', 'TE: chunked\r\n', '1.0')]));
    show('1.0 keep-alive', await talk(port, [get('/end', 'Connection: keep-alive\r\n', '1.0') + get('/end', '', '1.0')]));
    show('keep-alive', await talk(port, [get('/end'), get('/chunks'), get('/end', last)]));
    show('pipelined', await talk(port, [get('/chunks-late') + get('/end') + get('/flush') + get('/empty', last)]));
    show('in small pieces', await talk(port, [...get('/end', last)]));
    const post = (more, body) => `POST /echo HTTP/1.1\r\nHost: a\r\n${last}${more}\r\n${body}`;
    show('a body', await talk(port, [post('Content-Length: 5\r\n', 'hello')]));
    // (each part waits until the server has the one before: the net can join two writes)
    const has = (n) => ({ when: () => seen === n });
    seen = 0;
    show('a body in parts', await talk(port, [post('Content-Length: 5\r\n', 'he'), has(1), 'l', has(2), 'lo']));
    const chunked = 'Transfer-Encoding: chunked\r\n';
    show('chunks', await talk(port, [post(chunked, '3\r\nabc\r\n2\r\nde\r\n0\r\nX-T: 1\r\n\r\n')]));
    show('nobody reads the body', await talk(port, [post('Content-Length: 5\r\n', 'hello').replace('/echo', '/end')]));
  });
})();
