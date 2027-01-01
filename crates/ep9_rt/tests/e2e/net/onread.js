// stress-every: 1500
// node:net with onread: the bytes go into a buffer of the program, a function gives the next buffer, false stops the reads.
'use strict';
const net = require('net');
const run = (name, onread, send, use = () => {}) => new Promise((done) => {
  const server = net.createServer((s) => { send(s); }); server.listen(0, '127.0.0.1', () => {
    const c = net.connect({ port: server.address().port, host: '127.0.0.1', onread }); c.on('data', () => console.log('data event')); use(c); c.on('end', () => console.log(name, 'end')); c.on('close', () => { console.log(name, 'close', c.bytesRead); server.close(done); });
  });
});
(async () => {
  let all = '', sizes = 0; const buffer = Buffer.alloc(10);
  await run('one buffer', { buffer, callback(n, b) { if (b !== buffer || !(this instanceof net.Socket)) console.log('wrong'); all += b.toString('latin1', 0, n); sizes = Math.max(sizes, n); return true; } }, (s) => s.end('the quick brown fox jumps over the lazy dog')); console.log(all, sizes);
  all = ''; let made = 0; await run('new buffers', { buffer: () => { made++; return new Uint8Array(4); }, callback(n, b) { all += Buffer.from(b.buffer, 0, n).toString(); } }, (s) => s.end('0123456789ab')); console.log(all, made);
  all = ''; const seen = []; await run('pause', { buffer: Buffer.alloc(3), callback(n, b) { seen.push(n); all += b.toString('utf8', 0, n); if (seen.length === 2) { setTimeout(() => { seen.push('resume'); this.resume(); }, 20); return false; } } }, (s) => s.end('abcdefghi')); console.log(all, seen.join());
  all = ''; let peer; await run('pause and resume', { buffer: Buffer.alloc(64), callback(n, b) { all += b.toString('utf8', 0, n); } }, (s) => { peer = s; s.write('x'); }, (c) => c.on('connect', () => { c.pause(); const wait = setInterval(() => { if (all !== 'x') return; clearInterval(wait); all += '|'; c.resume(); peer.end('y'); }, 1); })); console.log(all);
  all = ''; const shared = new Uint8Array(new SharedArrayBuffer(16), 4, 8); await run('shared memory', { buffer: shared, callback(n, b) { all += Buffer.from(b.slice(0, n)).toString(); } }, (s) => s.end('shared bytes!')); console.log(all);
  await run('a throw', { buffer: Buffer.alloc(8), callback() { process.once('uncaughtException', (e) => { console.log('caught', e.message); }); throw new Error('of the program'); } }, (s) => s.end('x'));
  for (const onread of [{ buffer: 'x', callback() {} }, { buffer: Buffer.alloc(1) }, null, 5]) { const s = new net.Socket({ onread }); console.log(s._handle, s.destroy().destroyed); }
})();
