// stress-every: 1500
// node:net over TCP: the events of both sides in their order, the encodings of a write, cork, half-open ends, counts and names.
'use strict';
const net = require('net');
const run = (name, options, serve, use) => new Promise((done) => {
  const lines = { srv: [], cli: [] };
  const watch = (who, s) => { for (const e of ['lookup', 'connect', 'ready', 'end', 'finish', 'close', 'error', 'drain', 'timeout', 'pause', 'resume']) s.on(e, (...a) => lines[who].push([e, ...a.map((x) => x?.code ?? String(x))].join(' '))); };
  const server = net.createServer(options, (s) => { watch('srv', s); serve(s, lines.srv); s.on('close', () => server.close()); });
  server.listen(0, '127.0.0.1', () => {
    const c = net.connect({ port: server.address().port, host: '127.0.0.1', ...options }); watch('cli', c); use(c, lines.cli); c.on('close', end);
  });
  let open = 2; server.on('close', end); function end() { if (--open) return; console.log(`-- ${name}`); console.log('server:', lines.srv.join(' | ')); console.log('client:', lines.cli.join(' | ')); done(); }
});
const text = (s, out, enc = 'utf8') => { let all = ''; s.setEncoding(enc); s.on('data', (d) => { all += d; }); s.on('end', () => out.push(`got ${all}`)); };
(async () => {
  await run('echo', {}, (s, out) => { text(s, out); s.on('end', () => out.push(`${s.bytesRead} read, ${s.bytesWritten} written`)); s.write('hi '); s.end('there'); }, (c, out) => {
    out.push(c.readyState, c.connecting, c.pending); text(c, out); c.on('connect', () => out.push(c.readyState, c.connecting, c.pending, c.remoteAddress, c.remoteFamily, typeof c.remotePort, c.localAddress, c.localFamily, Object.keys(c.address()).join()));
    c.on('end', () => out.push(c.readyState)); c.write('a'); c.write('b', () => out.push('b is out')); c.end('c', () => out.push('ended')); out.push(`${c.bytesWritten} written`); c.on('close', () => out.push(`${c.bytesRead} read, ${c.bytesWritten} written, ${c.readyState}, ${c.remoteAddress}, ${c.destroyed}`));
  });
  await run('encodings', {}, (s, out) => { text(s, out, 'hex'); s.end(); }, (c) => {
    c.write('\u00e9\u4e2d', 'utf8'); c.write('\u00e9\u4e2d', 'latin1'); c.write('\u00e9\u4e2d', 'utf16le'); c.write('00ff1', 'hex'); c.write('//79', 'base64'); c.write('_v8', 'base64url'); c.write('a\u00e9', 'ascii');
    c.write(Buffer.from('buf')); c.write(new Uint8Array([1, 2, 3]).subarray(1)); c.write(''); c.write(Buffer.alloc(0)); c.end(new Uint8Array(new Uint16Array([0x4142]).buffer));
  });
  await run('cork', {}, (s, out) => { let n = 0; s.on('data', (d) => { n += d.length; }); s.on('end', () => { out.push(`${n} bytes`); s.end(); }); }, (c, out) => {
    c.on('connect', () => { c.cork(); for (let i = 0; i < 20; i++) c.write('x'.repeat(i)); c.write(Buffer.from('end')); out.push(c.writableLength, c.bytesWritten); c.uncork(); out.push(c.writableLength, c.bytesWritten); process.nextTick(() => { out.push(c.writableLength, c.bytesWritten); c.end(); }); });
    c.resume();
  });
  await run('half open', { allowHalfOpen: true }, (s, out) => { text(s, out); s.on('end', () => { out.push(s.readyState); setImmediate(() => { s.write('late '); s.end('answer'); }); }); }, (c, out) => { text(c, out); c.end('question'); c.on('finish', () => out.push(c.readyState)); });
  await run('no half open', {}, (s) => { s.resume(); s.end(); }, (c, out) => { c.resume(); c.on('end', () => c.write('too late', (e) => out.push(`write: ${e?.code}`))); });
  await run('pause', {}, (s) => { s.write('one'); s.end(); }, (c, out) => { c.pause(); c.on('data', (d) => out.push(`data ${d}`)); c.on('connect', () => setTimeout(() => { out.push('goes on', c.isPaused()); c.resume(); }, 20)); });
  await run('read by hand', {}, (s) => { s.end('0123456789'); }, (c, out) => { c.on('readable', () => { let d; while ((d = c.read(4)) !== null || (d = c.read()) !== null) out.push(String(d)); }); });
  await run('destroy', {}, (s) => { s.resume(); }, (c, out) => { c.on('connect', () => { out.push(c.destroy() === c, c.destroyed, c._handle); c.write('x', (e) => out.push(`write: ${e.code}`)); c.end(() => out.push('end')); c.destroy(); }); });
  await run('destroy with an error', {}, (s) => { s.resume(); }, (c) => { c.on('connect', () => { c.destroy(new Error('mine')); }); });
  await run('destroySoon', {}, (s, out) => { text(s, out); }, (c) => { c.on('connect', () => { c.write('all of it'); c.destroySoon(); }); });
  await run('iterate', {}, (s) => { s.write('a'); setTimeout(() => s.end('b'), 10); }, async (c, out) => { let all = ''; for await (const d of c) all += d; out.push(`all ${all}`); });
})();
