// stress-every: 5
// A program with objects of more kinds than one empty object can have as fast shapes: the runtime's own objects must still have all their fields.
'use strict';
for (let n = 1; n < 12; n++) for (let i = 0; i < 80; i++) { const o = {}; for (let k = 0; k < n; k++) o[`k${i}_${k}`] = k; }
const http = require('http'), net = require('net'), { Writable } = require('stream'); console.log(require('fs').statSync(__filename).isFile());
{ const w = new Writable({ write(c, e, cb) { cb(); } }); w.write('a', () => console.log('written')); w.end(() => console.log('ended')); }
const s = net.createServer((c) => { c.on('error', () => {}); c.on('data', () => c.end('HTTP/1.1 200 OK\r\nA: b\r\n\r\nbody')); }).listen(0, '127.0.0.1', () => { const req = http.request({ port: s.address().port, host: '127.0.0.1', method: 'POST', timeout: 5000, agent: false }, (res) => { console.log(res.statusCode, res.headers, Object.keys(req).length); let t = ''; res.setEncoding('utf8').on('data', (d) => t += d).on('end', () => { console.log(t); s.close(); }); }); req.write('x', () => console.log('sent')); req.end('y'); });
