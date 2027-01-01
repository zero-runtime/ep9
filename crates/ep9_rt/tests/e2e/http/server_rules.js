// stress-every: 1000
'use strict';
// What a server says with no help of the program: bad requests, Expect, upgrades, limits, times.
const http = require('node:http');
const { talk, serve, show } = require('./lib/raw.js');

const get = (path, more = '') => `GET ${path} HTTP/1.1\r\nHost: a\r\n${more}\r\n`;
const last = 'Connection: close\r\n';
const answer = (req, res) => res.end(req.url);

(async () => {
  await serve(http.createServer(answer), async (port) => {
    show('no Host', await talk(port, ['GET / HTTP/1.1\r\n\r\n']));
    show('no Host in 1.0', await talk(port, ['GET / HTTP/1.0\r\n\r\n']));
    show('bad method', await talk(port, ['BAD! / HTTP/1.1\r\n\r\n']));
    show('bad header', await talk(port, [get('/', 'a b: c\r\n')]));
    show('large head', await talk(port, [get('/', `x: ${'y'.repeat(20000)}\r\n`)]));
    show('large extension', await talk(port, [get('/', 'Transfer-Encoding: chunked\r\n') + `2;${'a'.repeat(20000)}\r\n`], (t) => t.endsWith('/')));
    show('bad second request', await talk(port, [get('/one') + 'BAD! / HTTP/1.1\r\n\r\n']));
    show('ends in the head', await talk(port, ['GET / HTT', null]));
    show('PRI', await talk(port, ['PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n']));
    show('expect', await talk(port, [get('/', `${last}Expect: 100-continue\r\n`)]));
    show('expect more', await talk(port, [get('/', `${last}Expect: more\r\n`)]));
    show('upgrade nobody hears', await talk(port, [get('/', `Connection: Upgrade\r\nUpgrade: x\r\n`) + get('/2', last)], (t) => t.endsWith('/')));
    show('connect nobody hears', await talk(port, ['CONNECT a:1 HTTP/1.1\r\nHost: a\r\n\r\n']));
  });
  await serve(http.createServer({ requireHostHeader: false }, answer), async (port) => {
    show('no Host and no rule', await talk(port, [`GET / HTTP/1.1\r\n${last}\r\n`]));
  });

  const own = http.createServer(answer);
  own.on('clientError', (e, socket) => {
    console.log('clientError', e.code, e.message, e.bytesParsed, e.rawPacket?.length);
    socket.end('HTTP/1.1 400 Mine\r\n\r\n');
  });
  own.on('checkContinue', (req, res) => {
    console.log('checkContinue', req.headers.expect);
    res.writeContinue();
    res.end('went on');
  });
  own.on('checkExpectation', (req, res) => {
    console.log('checkExpectation', req.headers.expect);
    res.statusCode = 417;
    res.end();
  });
  own.on('upgrade', (req, socket, head) => {
    console.log('upgrade', req.headers.upgrade, head.toString(), socket.listenerCount('data'), socket.parser, req.upgrade);
    socket.write('HTTP/1.1 101 Up\r\n\r\n');
    socket.on('data', (d) => socket.end(`<${d}>`));
  });
  own.on('connect', (req, socket, head) => {
    console.log('connect', req.url, head.toString());
    socket.end('HTTP/1.1 200 Go\r\n\r\n');
  });
  await serve(own, async (port) => {
    show('own error', await talk(port, ['BAD! / HTTP/1.1\r\n\r\n']));
    show('own expect', await talk(port, [get('/', `${last}Expect: 100-continue\r\n`)]));
    show('own expect more', await talk(port, [get('/', `${last}Expect: more\r\n`)]));
    show('own upgrade', await talk(port, [`${get('/', 'Connection: Upgrade\r\nUpgrade: x\r\n')}head`, { after: '101' }, 'later']));
    show('own connect', await talk(port, ['CONNECT a:1 HTTP/1.1\r\nHost: a\r\n\r\nrest']));
  });
  const picks = http.createServer({ shouldUpgradeCallback: (req) => req.url === '/up' }, answer);
  picks.on('upgrade', (req, socket) => socket.end(`up ${req.upgrade}`));
  await serve(picks, async (port) => {
    const up = `${last.replace('close', 'Upgrade')}Upgrade: x\r\n`;
    show('picked', await talk(port, [get('/up', up)]));
    show('not picked', await talk(port, [get('/not', up) + get('/', last)], (t) => t.endsWith('/not')));
  });

  const few = http.createServer(answer);
  few.maxRequestsPerSocket = 2;
  few.on('dropRequest', (req, socket) => console.log('dropRequest', req.url, socket === req.socket));
  await serve(few, async (port) => {
    show('three of two', await talk(port, [get('/1') + get('/2') + get('/3')], (t) => t.includes('503')));
  });
  const counted = http.createServer((req, res) => res.end(String(Object.keys(req.headers))));
  counted.maxHeadersCount = 2;
  await serve(counted, async (port) => {
    show('two headers', await talk(port, [get('/', `a: 1\r\nb: 2\r\n${last}`)], (t) => t.endsWith('host,a')));
  });

  // The times. The answer of the server is all that is compared, not when it came. (A limit that ends before the server has
  // read the bytes gives the client a reset, in node too: each limit gets short when they are there.)
  const quick = { connectionsCheckingInterval: 20 };
  const head = http.createServer(quick, answer);
  head.on('connection', (socket) => {
    const timer = setInterval(() => {
      if (socket.bytesRead === 0) return;
      clearInterval(timer);
      head.headersTimeout = 60;
    }, 5);
  });
  await serve(head, async (port) => {
    show('slow head', await talk(port, ['GET / HTTP/1.1\r\n']));
  });
  const body = http.createServer(quick, () => {
    body.headersTimeout = body.requestTimeout = 60;
  });
  await serve(body, async (port) => {
    show('slow body', await talk(port, [get('/', 'Content-Length: 9\r\n') + 'a']));
  });
  await serve(http.createServer({ keepAliveTimeout: 20, keepAliveTimeoutBuffer: 20 }, answer), async (port) => {
    show('nothing after the answer', await talk(port, [get('/')]));
  });
  const slow = http.createServer(() => {});
  slow.setTimeout(30, (socket) => {
    if (socket.bytesRead === 0) return;
    console.log('timeout', socket.constructor.name);
    socket.destroy();
  });
  await serve(slow, async (port) => show('own time', await talk(port, [get('/')])));
  await serve(http.createServer({ rejectNonStandardBodyWrites: true }, (req, res) => {
    try {
      res.writeHead(204).end('body');
    } catch (e) {
      console.log(e.code);
      res.end();
    }
  }), async (port) => show('no body allowed', await talk(port, [get('/', last)])));

  for (const options of [
    'x', 1, [], { maxHeaderSize: 'a' }, { requestTimeout: -1 }, { headersTimeout: 1.5 }, { headersTimeout: 10, requestTimeout: 5 },
    { keepAliveTimeout: '1' }, { requireHostHeader: 1 }, { joinDuplicateHeaders: 0 }, { insecureHTTPParser: 1 },
    { httpValidation: 'x' }, { httpValidation: 'strict', insecureHTTPParser: true }, { shouldUpgradeCallback: 1 },
    { rejectNonStandardBodyWrites: 1 }, { optimizeEmptyRequests: 1 }, { keepAliveTimeoutBuffer: -1 }, { connectionsCheckingInterval: 'x' },
  ]) {
    try {
      http.createServer(options);
      console.log('no error', options);
    } catch (e) {
      console.log(e.name, e.code, e.message);
    }
  }
})();
