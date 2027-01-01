// stress-every: 1000
'use strict';
// The bytes of a plain connection never become a Buffer. Each way out of that: a listener, pipe, an upgrade, a method of
// the program, a socket that is no socket. And the order of the ticks around the parts of a body.
const http = require('node:http');
const net = require('node:net');
const { Duplex } = require('node:stream');
const { AsyncLocalStorage } = require('node:async_hooks');
const channels = require('node:diagnostics_channel');
const { talk, serve, show } = require('./lib/raw.js');

const get = (path, more = '') => `GET ${path} HTTP/1.1\r\nHost: a\r\n${more}\r\n`;
const post = (path, n, body, more = '') => `POST ${path} HTTP/1.1\r\nHost: a\r\n${more}Content-Length: ${n}\r\n\r\n${body}`;
const last = 'Connection: close\r\n';

(async () => {
  // The state of the handle before and after a listener for the bytes.
  for (const event of ['data', 'readable', 'end']) {
    const server = http.createServer((req, res) => {
      const { socket } = req;
      if (req.url === '/1') {
        console.log(event, socket.parser._consumed, socket._handle._consumed, socket.listenerCount('pause'));
        socket.on(event, (d) => console.log(event, 'heard', d?.length));
        console.log(event, socket.parser._consumed, socket._handle._consumed, socket.listenerCount('pause'));
      }
      res.end(req.url);
    });
    await serve(server, async (port) => {
      const ends = (t) => t.endsWith('/2');
      show(event, await talk(port, [get('/1') + get('/2')], ends));
      // (With `readable` nobody reads what comes later: no answer, in node too.)
      if (event !== 'readable') show(`${event}, one by one`, await talk(port, [get('/1'), { after: '/1' }, get('/2')], ends));
    });
  }
  // 'connection' of the program: before the listener of http and after it.
  const early = http.createServer((req, res) => res.end('x'));
  early.prependListener('connection', (s) => s.on('data', (d) => console.log('before', d.length, typeof s.parser)));
  await serve(early, async (port) => show('before', await talk(port, [get('/', last)])));
  const late = http.createServer((req, res) => res.end('x'));
  late.on('connection', (s) => {
    s.addListener('data', (d) => console.log('after', d.length, s.parser._consumed));
    try {
      s.setEncoding('utf8');
    } catch (e) {
      console.log(e.code);
    }
  });
  await serve(late, async (port) => show('after', await talk(port, [get('/', last)])));

  // Methods of the program on the socket, the answer and the server.
  const own = http.createServer((req, res) => {
    const { write } = res.socket;
    res.socket.write = function(...args) {
      console.log('socket.write', args[0].length > 0, args[1]);
      return write.apply(this, args);
    };
    const { end } = res;
    res.end = function(...args) {
      console.log('res.end', ...args);
      return end.apply(this, args);
    };
    res.on('prefinish', () => console.log('prefinish', res.writableEnded, res.writableFinished));
    res.on('finish', () => console.log('finish', res.writableFinished, req.complete));
    res.on('close', () => console.log('close', res.destroyed, res.socket));
    req.on('close', () => console.log('req close', req.destroyed));
    res.end('own', () => console.log('end callback'));
  });
  own.emit = function(name, ...args) {
    console.log('server.emit', name);
    return net.Server.prototype.emit.call(this, name, ...args);
  };
  await serve(own, async (port) => show('own methods', await talk(port, [get('/', last)])));

  // Classes of the program.
  class Req extends http.IncomingMessage {
    get twice() {
      return this.url + this.url;
    }
  }
  class Res extends http.ServerResponse {
    json(v) {
      this.setHeader('content-type', 'application/json');
      return this.end(JSON.stringify(v));
    }
  }
  const classes = http.createServer({ IncomingMessage: Req, ServerResponse: Res }, (req, res) => res.json(req.twice));
  await serve(classes, async (port) => show('classes', await talk(port, [get('/a', last)])));

  // A connection that is no net.Socket.
  const streams = http.createServer((req, res) => {
    req.resume().on('end', () => res.end('from a stream'));
  });
  let text = '';
  const wire = new Duplex({ read() {}, write(d, e, cb) { text += d; cb(); } });
  await new Promise((done) => {
    wire.on('finish', done);
    streams.emit('connection', wire);
    wire.push(post('/', 3, 'ab', last));
    setImmediate(() => wire.push('c'));
  });
  show('a stream', text.replace(/Date: [^\r]*/, 'Date: D'));

  // Ticks and jobs run behind each part of a body, and not between a head and its end.
  const order = http.createServer((req, res) => {
    const log = [];
    const mark = (name) => {
      log.push(name);
      process.nextTick(() => log.push(`${name} tick ${req.complete}`));
      Promise.resolve().then(() => log.push(`${name} job ${req.complete}`));
    };
    mark('request');
    req.on('data', (d) => mark(`data ${d}`));
    req.on('end', () => {
      mark('end');
      res.end(log.join());
      setImmediate(() => console.log(log.join()));
    });
    req.resume();
  });
  await serve(order, async (port) => {
    show('order', await talk(port, [post('/', 3, 'abc', last)]));
    const chunks = 'Transfer-Encoding: chunked\r\n\r\n1\r\na\r\n1\r\nb\r\n0\r\n\r\n';
    show('order of chunks', await talk(port, [`POST / HTTP/1.1\r\nHost: a\r\n${last}${chunks}`]));
    show('order with no body', await talk(port, [get('/', last)]));
  });

  // A parser with a `free` of the program, and its slots while it works and after it.
  const { HTTPParser } = require('node:_http_common');
  let parser;
  let isFree;
  const freed = new Promise((done) => (isFree = done));
  const free = http.createServer((req, res) => {
    ({ parser } = req.socket);
    const slots = ['kOnExecute', 'kOnTimeout'].map((k) => typeof parser[HTTPParser[k]]);
    console.log(slots.join(), parser.socket === req.socket, parser.incoming === req);
    parser.free = () => {
      console.log('free', parser._consumed, parser[HTTPParser.kOnExecute], parser[HTTPParser.kOnTimeout]);
      isFree();
    };
    res.end();
  });
  await serve(free, async (port) => {
    const text = await talk(port, [get('/', last)]);
    await freed;
    show('own free', text);
  });
  delete parser.free;

  // The async context of each request, also with two on one connection.
  const store = new AsyncLocalStorage();
  let n = 0;
  const context = http.createServer((req, res) => {
    console.log('store before', store.getStore());
    store.run(`${req.url} ${++n}`, () => {
      setImmediate(() => res.end(store.getStore()));
      res.on('finish', () => console.log('finish', store.getStore()));
    });
  });
  await serve(context, async (port) => show('context', await talk(port, [get('/1') + get('/2', last)])));

  // The channels of the server.
  const events = ['http.server.request.start', 'http.server.response.created', 'http.server.response.finish'];
  const hear = (m, name) => console.log(name, Object.keys(m).join(), m.request.url, m.response.statusCode);
  for (const name of events) channels.subscribe(name, hear);
  const told = http.createServer((req, res) => res.writeHead(202).end());
  await serve(told, async (port) => show('channels', await talk(port, [get('/c', last)])));
  for (const name of events) channels.unsubscribe(name, hear);

  // A client that goes away in the middle of a body.
  let client;
  const closed = new Promise((done) => {
    const gone = http.createServer((req, res) => {
      req.on('data', () => client.destroy());
      req.on('aborted', () => console.log('aborted'));
      req.on('error', (e) => console.log('req error', e.code, e.message));
      req.signal.addEventListener('abort', () => console.log('signal'));
      req.on('close', () => setImmediate(done));
      res.on('close', () => console.log('res close', res.writableFinished));
    });
    serve(gone, (port) => {
      client = net.connect(port, '127.0.0.1', () => client.write(post('/', 10, 'abc')));
      return closed;
    });
  });
  await closed;
  // An async listener that throws.
  const { captureRejections } = require('node:events').EventEmitter;
  require('node:events').captureRejections = true;
  const throws = http.createServer(async (req, res) => {
    res.setHeader('X-Secret', '1');
    if (req.url === '/late') res.write('some');
    throw new Error('x');
  });
  await serve(throws, async (port) => {
    show('rejected', await talk(port, [get('/', last)]));
    show('rejected late', await talk(port, [get('/late', last)]));
  });
  require('node:events').captureRejections = captureRejections;
})();
