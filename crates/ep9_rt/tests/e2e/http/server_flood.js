// stress-every: 1000
'use strict';
// A client sends requests and reads no answers: the server stops to read, and goes on when the answers go out.
const http = require('node:http');
const net = require('node:net');
const { serve } = require('./lib/raw.js');

const COUNT = 300;
const body = Buffer.alloc(100000, 'x');
let seen = 0;
const server = http.createServer((req, res) => {
  seen++;
  res.end(body);
});
serve(server, async (port) => {
  const request = `GET / HTTP/1.1\r\nHost: a\r\nX: ${'y'.repeat(1000)}\r\n\r\n`;
  const socket = net.connect(port, '127.0.0.1', () => socket.write(request.repeat(COUNT)));
  socket.pause();
  let old = -1;
  while (seen === 0 || seen !== old) {
    old = seen;
    await new Promise((done) => setTimeout(done, 100));
  }
  console.log('all at once:', seen === COUNT);
  let bytes = 0;
  socket.on('data', (d) => (bytes += d.length));
  socket.resume();
  while (bytes < COUNT * body.length) await new Promise((done) => setTimeout(done, 10));
  console.log('seen', seen);
  socket.destroy();
});
