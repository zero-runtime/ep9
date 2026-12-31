// stress-every: 2000
// node:net in worker threads: a server in one thread, its clients in another, and the end of a thread with open sockets.
'use strict';
const { Worker, isMainThread, parentPort } = require('worker_threads'); const net = require('net'); const once = (o, e) => new Promise((r) => o.once(e, (...a) => r(a)));
if (!isMainThread) {
  const server = net.createServer((s) => { s.on('error', () => {}); s.on('data', (d) => s.write(String(d).toUpperCase())); }).listen(0, '127.0.0.1', () => parentPort.postMessage(server.address().port));
} else (async () => {
  const w = new Worker(__filename); const [port] = await once(w, 'message'); const c = net.connect(port, '127.0.0.1'); c.setEncoding('utf8'); c.write('from the main thread'); console.log((await once(c, 'data'))[0]);
  c.on('error', () => {}); const gone = once(c, 'close'); console.log('ended', await w.terminate()); await gone; console.log('the socket hears of it', c.destroyed); const d = net.connect(port, '127.0.0.1'); console.log((await once(d, 'error'))[0].code);
  const own = new Worker(`const net = require('net'); const s = net.createServer((c) => c.end('x')).listen(0, '127.0.0.1', () => { net.connect(s.address().port, '127.0.0.1').on('data', (d) => { require('worker_threads').parentPort.postMessage(String(d)); s.close(); }); });`, { eval: true }); console.log(await once(own, 'message'), await once(own, 'exit'));
})();
