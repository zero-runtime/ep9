'use strict';
// The class of an answer with no server: its methods, its errors, its fields.
const http = require('node:http');
const { EventEmitter } = require('node:events');
const { Writable } = require('node:stream');

const fails = (name, f) => {
  try {
    console.log(name, 'no error', f());
  } catch (e) {
    console.log(name, e.name, e.code, e.message);
  }
};
const fresh = (method = 'GET', major = 1, minor = 1) => {
  const res = new http.ServerResponse({ method, httpVersionMajor: major, httpVersionMinor: minor, headers: {} });
  let text = '';
  const socket = new Writable({ write(d, e, cb) { text += d; cb(); } });
  res.assignSocket(socket);
  return { res, socket, text: () => text.replace(/Date: [^\r]*/, 'Date: D') };
};

{
  const { res, socket, text } = fresh();
  fails('assign twice', () => res.assignSocket(socket));
  fails('status 99', () => res.writeHead(99));
  fails('status 1000', () => res.writeHead(1000));
  fails('status x', () => res.writeHead('x'));
  fails('status object', () => res.writeHead({ a: 1 }));
  fails('odd list', () => res.writeHead(200, ['a']));
  fails('bad name', () => res.writeHead(200, { 'a b': 1 }));
  fails('bad value', () => res.writeHead(200, { a: 'b\n' }));
  fails('bad text', () => res.writeHead(200, 'a\nb'));
  fails('101', () => res.writeInformation(101));
  fails('200', () => res.writeInformation(200));
  fails('info x', () => res.writeInformation('x'));
  fails('info list', () => res.writeInformation(150, ['a']));
  fails('info header', () => res.writeInformation(150, { a: undefined }));
  fails('hints', () => res.writeEarlyHints('x'));
  fails('link', () => res.writeEarlyHints({ link: 'x' }));
  fails('link number', () => res.writeEarlyHints({ link: 1 }));
  fails('link list', () => res.writeEarlyHints({ link: ['</a>; rel=x', 'y'] }));
  console.log(res.writeInformation(150, [['a', 1]]), res.writeInformation(150, ['b', 2]), res.writeEarlyHints({}));
  res.statusMessage = undefined;
  console.log(res.writeHead('201') === res, res.statusCode, res.statusMessage, res.headersSent);
  fails('again', () => res.writeHead(200));
  fails('late info', () => res.writeContinue());
  res.end('x');
  console.log(JSON.stringify(text()));
  res.detachSocket(socket);
  console.log(res.socket, socket._httpMessage);
  fails('detach twice', () => res.detachSocket(socket));
}
{
  const { res, text } = fresh('HEAD');
  console.log(res._hasBody, res.sendDate, res._sent100, res._expect_continue, res.req.method);
  res.end('nothing');
  console.log(JSON.stringify(text()));
}
{
  const { res } = fresh('GET', 1, 0);
  console.log(res.shouldKeepAlive, res.useChunkedEncodingByDefault);
}
{
  // The old way of a child class, and a class.
  function Old(req) {
    http.ServerResponse.call(this, req);
  }
  Object.setPrototypeOf(Old.prototype, http.ServerResponse.prototype);
  class New extends http.ServerResponse {
    writeHead(...a) {
      console.log('writeHead', ...a);
      return super.writeHead(...a);
    }
    _storeHeader(first, headers) {
      console.log('_storeHeader', JSON.stringify(first), headers);
      return super._storeHeader(first, headers);
    }
  }
  const req = { method: 'GET', httpVersionMajor: 1, httpVersionMinor: 1 };
  console.log(new Old(req) instanceof http.OutgoingMessage, new Old(req).statusCode);
  const res = new New(req);
  res.on('socket', (s) => console.log('socket', s === res.socket));
  res.assignSocket(new Writable({ write(d, e, cb) { cb(); } }));
  res.setHeader('A', 'b');
  res.end('x');
}
{
  const server = http.createServer({ keepAliveTimeout: 1 });
  console.log(http.Server() instanceof http.Server, server instanceof require('node:net').Server, server instanceof EventEmitter);
  console.log(server.listeners('connection')[0] === http._connectionListener, server.listeners('listening').length);
  console.log(server.timeout, server.keepAliveTimeout, server.headersTimeout, server.requestTimeout, server.maxHeadersCount,
    server.maxRequestsPerSocket, server.keepAliveTimeoutBuffer, server.connectionsCheckingInterval, server.httpAllowHalfOpen,
    server.noDelay, server.allowHalfOpen);
  console.log(server.setTimeout(5) === server, server.timeout, server.closeAllConnections(), server.closeIdleConnections());
  server.close((e) => console.log('closed', e.code));
  console.log(http.createServer({ requestTimeout: 100 }).headersTimeout, http.createServer({ requestTimeout: 0 }).headersTimeout);
  for (const f of [http.Server, http.ServerResponse, http.createServer, http._connectionListener]) console.log(f.name, f.length);
  const names = (f) => Object.getOwnPropertyNames(f.prototype).join();
  console.log(names(http.Server), '\n', names(http.ServerResponse));
  console.log(Object.keys(server).join());
  server[Symbol.asyncDispose]().catch((e) => console.log('dispose', e.code));
}
