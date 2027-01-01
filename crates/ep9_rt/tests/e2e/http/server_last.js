// stress-every: 1000
'use strict';
// `end(text)`: the head and the text go to the socket as one write, with nothing held back around it. Each thing that a
// program can put on that way is seen, and a socket that the program holds back stays so.
const http = require('node:http');
const { talk, serve, show } = require('./lib/raw.js');

const seen = [];
const watch = (o, tag, ...names) => {
  for (const name of names) {
    const f = o[name];
    o[name] = function(...args) {
      seen.push(`${tag}.${name}(${typeof args[0]}) ${this.writableCorked}`);
      return f.apply(this, args);
    };
  }
};
const ways = {
  'plain': () => {},
  'socket.write': (res) => watch(res.socket, 'socket', 'write'),
  'socket.cork': (res) => watch(res.socket, 'socket', 'cork'),
  'socket.uncork': (res) => watch(res.socket, 'socket', 'uncork'),
  'socket._write': (res) => watch(res.socket, 'socket', '_write', '_writev'),
  'res.uncork': (res) => watch(res, 'res', 'uncork'),
  'res._send': (res) => watch(res, 'res', '_send'),
  'res._writeRaw': (res) => watch(res, 'res', '_writeRaw'),
  'res.writeHead': (res) => watch(res, 'res', 'writeHead', '_implicitHeader', '_storeHeader'),
  'own writeHead': (res) => {
    const { socket } = res;
    res.writeHead = function(status) {
      seen.push(`writeHead ${socket.writableCorked}`);
      return http.ServerResponse.prototype.writeHead.call(this, status, { 'x-own': 'yes' });
    };
  },
  'own _implicitHeader': (res) => {
    res._implicitHeader = function() {
      seen.push(`_implicitHeader ${this.socket.writableCorked}`);
      this.writeHead(201);
    };
  },
  'bad head': (res) => {
    res.statusMessage = 'a\nb';
  },
  'held': ({ socket }) => {
    socket.cork();
    setImmediate(() => {
      seen.push(`held ${socket.writableCorked} ${socket.writableLength > 0}`);
      socket.uncork();
    });
  },
  'res held': (res) => res.cork(),
  'early': (res) => res.flushHeaders(),
  'a part before': (res) => res.write('part '),
};
const ends = {
  'text': (res) => res.end('caf\u00e9'),
  'utf8': (res) => res.end('caf\u00e9', 'utf8'),
  'latin1': (res) => res.end('caf\u00e9', 'latin1'),
  'hex': (res) => res.end('6869', 'hex'),
  'buffer': (res) => res.end(Buffer.from('bytes')),
  'chunked': (res) => {
    res.setHeader('Transfer-Encoding', 'chunked');
    res.end('caf\u00e9');
  },
  'length': (res) => {
    res.writeHead(200, { 'Content-Length': 5 });
    res.end('caf\u00e9', () => seen.push('ended'));
  },
};
const server = http.createServer((req, res) => {
  const [way, end] = decodeURIComponent(req.url.slice(1)).split('/');
  res.on('prefinish', () => seen.push(`prefinish ${res.writableLength}`));
  res.on('finish', () => seen.push(`finish ${res.writableFinished} ${res.writableCorked}`));
  const { socket } = res;
  try {
    ways[way](res);
    ends[end](res);
  } catch (e) {
    seen.push(e.code, `held back ${socket.writableCorked}`);
    res.statusMessage = 'fine';
    if (!res.writableEnded) res.end();
  }
  const state = socket._writableState;
  seen.push(`after ${state.corked} ${state.pendingcb} ${state.length} ${socket.bytesWritten > 0} ${res.writableEnded}`);
});
serve(server, async (port) => {
  for (const way of Object.keys(ways)) {
    for (const end of Object.keys(ends)) {
      const path = encodeURIComponent(way) + '/' + end;
      const text = await talk(port, [`GET /${path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n`]);
      console.log(`== ${way}, ${end}: ${seen.splice(0).join('; ')}`);
      show(path, text.slice(text.indexOf('Connection: close') + 17));
    }
  }
});
