// stress-every: 1500
// node:net: resetAndDestroy, a peer that goes away, writes to it, and the end of the program in the middle of a write.
'use strict';
const net = require('net'); const once = (o, e) => new Promise((r) => o.once(e, (...a) => r(a))); const L = '127.0.0.1';
// (Windows takes all of a write at once: none waits)
const win = process.platform === 'win32';
(async () => {
  const server = net.createServer().listen(0, L); await once(server, 'listening'); const port = server.address().port; const pair = async () => { const c = net.connect(port, L); const [[s]] = await Promise.all([once(server, 'connection'), once(c, 'connect')]); return [c, s]; };
  { const [c, s] = await pair(); s.resume(); const e = once(s, 'error'), h = once(s, 'close'); console.log(c.resetAndDestroy() === c, c.destroyed); console.log((await e)[0].code, (await h)[0], c.resetAndClosing); }
  { const [c, s] = await pair(); c.resume(); const e = once(c, 'error'); s.resetAndDestroy(); const [x] = await e; console.log(x.code, x.syscall, x.message); }
  { const c = net.connect(port, L); c.on('close', (h) => console.log('close', h)); c.resetAndDestroy(); const [s] = await once(server, 'connection'); s.on('error', (e) => console.log('peer', e.code)); s.resume(); await once(s, 'close'); }
  { const [c, s] = await pair(); s.on('error', () => {}); c.on('error', () => {}); s.destroy(); const codes = new Set(); let n = 0; while (!c.destroyed && n++ < 1000) { c.write('x', (e) => e && codes.add(e.code)); await new Promise((r) => setTimeout(r, 1)); } console.log(c.destroyed, [...codes].every((e) => /^(EPIPE|ECONNRESET|ERR_STREAM_DESTROYED|ECONNABORTED)$/.test(e))); }
  { const [c, s] = await pair(); s.pause(); s.on('error', () => {}); c.on('error', () => {}); let r; c.write(Buffer.alloc(16 << 20), (e) => { r = e?.code; }); await new Promise((r) => setTimeout(r, 10)); console.log('waits', win || r === undefined && c.writableLength > 0); c.destroy(); await once(c, 'close'); console.log(win || r === 'ECANCELED', c.writableLength); s.destroy(); }
  const [c, s] = await pair(); s.pause(); c.write(Buffer.alloc(16 << 20), () => win || console.log('never')); c.end(); process.on('exit', (code) => console.log('exit', code, win || !c.writableFinished)); setTimeout(() => process.exit(0), 10);
})();
