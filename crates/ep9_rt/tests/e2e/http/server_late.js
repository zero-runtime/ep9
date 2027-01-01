// stress-every: 1000
'use strict';
// A server that starts late in a large program: the engine has seen so many forms of plain objects that a new one is a
// dictionary. The messages and the ticks of the streams have all their fields.
const held = [];
for (let n = 1; n <= 40; n++) {
  const rest = Array.from({ length: n - 1 }, (_, i) => `"r${i}": 0`);
  for (let i = 0; i < 80; i++) {
    const text = `{ ${[`"first${n}_${i}": 0`, ...rest].join()} }`;
    held.push(JSON.parse(text), Function(`return ${text}`)());
  }
}
const http = require('node:http');
const { talk, serve, show } = require('./lib/raw.js');

const get = (path, more = '') => `GET ${path} HTTP/1.1\r\nHost: a\r\n${more}\r\n`;
const server = http.createServer((req, res) => {
  if (req.url === '/1') {
    console.log(Object.keys(req).join());
    console.log(Object.keys(res).join());
  }
  res.write(`${req.method} ${req.httpVersion} `);
  res.end(req.url);
});
serve(server, async (port) => {
  show('late', await talk(port, [get('/1'), get('/2', 'Connection: close\r\n')]));
  console.log(held.length);
});
