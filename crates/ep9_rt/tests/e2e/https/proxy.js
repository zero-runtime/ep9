// stress-every: 400
// node:https through a proxy: CONNECT, the errors before the tunnel stands, and a proxy that speaks TLS itself.
'use strict';
const https = require('https'), http = require('http'), net = require('net'), { file, pair, once, listen } = require('../tls/lib/help.js');
const ca = file('ca.crt'), text = async (res) => { let t = ''; res.setEncoding('utf8'); for await (const d of res) t += d; return t; };
const tunnel = (log, answer) => (req, socket) => { log.push(`${req.method} ${req.url.replace(/\d{4,}/, 'PORT')} ${req.headers['proxy-authorization']} ${req.headers['proxy-connection']}`); socket.on('error', () => {}); if (answer !== undefined) { socket.end(answer); return; } const [host, port] = req.url.split(':'), far = net.connect(port, host === 'localhost' ? '127.0.0.1' : host, () => { socket.write('HTTP/1.1 200 Connection established\r\n\r\n'); far.pipe(socket).pipe(far); }); far.on('error', () => socket.destroy()); };
const ask = (options) => new Promise((ok) => { const req = https.request({ host: 'localhost', ca, ...options }, async (res) => { ok(`${res.statusCode} ${await text(res)} ${req.reusedSocket}`); }); let n = 0; req.on('timeout', () => n++); req.on('error', (e) => ok(`${e.code} ${e.message.replace(/\d{4,}/g, 'N')} ${e.statusCode} ${n}`)); req.end(); });
(async () => {
  const server = https.createServer(pair('rsa'), (q, a) => a.end(`hi ${q.url}`)), port = await listen(server), log = [];
  const proxy = http.createServer(); proxy.on('connect', tunnel(log)); const at = await listen(proxy);
  for (const env of [{ HTTPS_PROXY: `http://127.0.0.1:${at}` }, { https_proxy: `http://me:a%20b@127.0.0.1:${at}` }, { HTTPS_PROXY: `http://127.0.0.1:${at}`, NO_PROXY: '127.0.0.1' }]) { const agent = new https.Agent({ keepAlive: true, proxyEnv: env }); for (const path of ['/1', '/2']) console.log(await ask({ port, agent, path })); agent.destroy(); }
  { const agent = new https.Agent({ proxyEnv: { HTTPS_PROXY: `http://127.0.0.1:${at}`, NO_PROXY: '127.0.0.1' } }); console.log(await ask({ port, agent, host: '127.0.0.1', servername: 'localhost' })); console.log(log.length); }
  console.log(await ask({ port, agent: new https.Agent({ proxyEnv: { HTTPS_PROXY: `http://127.0.0.1:${at}` } }), servername: 'example.org' }));
  for (const answer of ['HTTP/1.1 403 Forbidden\r\n\r\n', '', `HTTP/1.1 200 OK\r\nx: ${'y'.repeat(20000)}\r\n\r\n`, 'garbage\r\n\r\n']) { const bad = http.createServer(); bad.on('connect', tunnel(log, answer)); const p = await listen(bad); console.log(await ask({ port, agent: new https.Agent({ proxyEnv: { HTTPS_PROXY: `http://127.0.0.1:${p}` } }) })); bad.closeAllConnections(); bad.close(); }
  { const mute = net.createServer((s) => { s.on('error', () => {}); s.resume(); }), p = await listen(mute); console.log((await ask({ port, timeout: 40, agent: new https.Agent({ proxyEnv: { HTTPS_PROXY: `http://127.0.0.1:${p}` } }) })).replace(/ \d+ms/, ' ms')); mute.close(); }
  // (port 1: no server has it, and no system gives it to a program)
  console.log(await ask({ port, agent: new https.Agent({ proxyEnv: { HTTPS_PROXY: 'http://127.0.0.1:1' } }) }));
  // a proxy with TLS, for both kinds of requests
  const safe = https.createServer(pair('rsa'), (q, a) => { a.end(`proxied ${q.url.replace(/\d{4,}/, 'PORT')}`); }); safe.on('connect', tunnel(log)); const sp = await listen(safe), all = https.globalAgent; process.env.NODE_TLS_REJECT_UNAUTHORIZED = '0'; const warned = once(process, 'warning');
  console.log(await ask({ port, agent: new https.Agent({ proxyEnv: { HTTPS_PROXY: `https://127.0.0.1:${sp}` } }) })); const [w] = await warned; console.log(w.name, w.message.slice(0, 60));
  console.log(await new Promise((ok, no) => { http.get({ host: 'localhost', port: 81, path: '/x', agent: new http.Agent({ proxyEnv: { HTTP_PROXY: `https://127.0.0.1:${sp}` } }) }, async (res) => ok(await text(res))).on('error', no); })); void all;
  for (const l of log) console.log(l); for (const s of [server, proxy, safe]) { s.closeAllConnections(); s.close(); }
})();
