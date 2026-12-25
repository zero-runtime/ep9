import { S } from './cdp.mjs'; import net from 'node:net';
const [bin, ...args] = process.argv.slice(2);
const s = await S.launch(bin, args, 'p/pausecall.js'); const u = new URL(s.wsurl.replace('ws:', 'http:')); const id = u.pathname;
const raw = (text, ms = 1500) => new Promise((ok) => { const c = net.connect(+u.port, u.hostname); let o = ''; c.on('data', (d) => { o += d.toString('latin1'); }); c.on('close', () => ok(o || '(closed, nothing)')); c.on('error', (e) => ok('ERR ' + e.code)); c.write(text); setTimeout(() => { c.destroy(); ok(o || '(nothing in time)'); }, ms); });
const first = (t) => t.split('\r\n')[0];
const ws = (h = '', path = id) => `GET ${path} HTTP/1.1\r\n${h}Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n`;
const H = `Host: 127.0.0.1:${u.port}\r\n`;
for (const [n, t] of Object.entries({
  json: `GET /json HTTP/1.1\r\n${H}\r\n`, evilhost: `GET /json HTTP/1.1\r\nHost: evil.com\r\n\r\n`, evilhost2: `GET /json HTTP/1.1\r\nHost: 127.0.0.1.evil.com\r\n\r\n`, abs: `GET http://evil.com/json HTTP/1.1\r\n${H}\r\n`, nohost: `GET /json HTTP/1.1\r\n\r\n`, h10: `GET /json HTTP/1.0\r\n\r\n`,
  twohost: `GET /json HTTP/1.1\r\n${H}Host: evil.com\r\n\r\n`, origin: `GET /json HTTP/1.1\r\n${H}Origin: http://evil.com\r\n\r\n`, dot: `GET /json HTTP/1.1\r\nHost: localhost.\r\n\r\n`, octal: `GET /json HTTP/1.1\r\nHost: 0177.0.0.1\r\n\r\n`, hexhost: `GET /json HTTP/1.1\r\nHost: 0x7f.1\r\n\r\n`,
  busy: ws(H), wrongid: ws(H, '/abc'), slash: ws(H, id + '/'), query: ws(H, id + '?x'), dbl: ws(H, '/' + id), protocol: `GET /json/protocol HTTP/1.1\r\n${H}\r\n`, close: `GET /json/close/x HTTP/1.1\r\n${H}\r\n`, post: `POST /json HTTP/1.1\r\n${H}Content-Length: 5\r\n\r\nhello`, garbage: '\x16\x03\x01\x02\x00' + 'x'.repeat(100) + '\r\n\r\n', big: `GET /json HTTP/1.1\r\n${H}X: ${'a'.repeat(20000)}\r\n\r\n` })) console.log(n.padEnd(10), first(await raw(t)));
console.log((await raw(`GET /json HTTP/1.1\r\n${H}\r\n`)).slice(-700)); console.log(await raw(`GET /json/version HTTP/1.1\r\n${H}\r\n`));
s.kill(); process.exit(0);
