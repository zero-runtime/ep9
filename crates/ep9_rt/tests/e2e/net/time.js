// stress-every: 1500
// node:net: setTimeout of a socket, what ref and unref do to the life of the program, and what process.getActiveResourcesInfo shows.
'use strict';
const net = require('net'); const once = (o, e) => new Promise((r) => o.once(e, (...a) => r(a)));
(async () => {
  let last; const server = net.createServer((s) => { last = s; s.on('error', () => {}); s.resume(); s.on('end', () => s.end()); }); server.listen(0, '127.0.0.1'); await once(server, 'listening'); const port = server.address().port;
  console.log(process.getActiveResourcesInfo().filter((n) => /TCP|Connect/.test(n)).join());
  const c = net.connect(port, '127.0.0.1'); console.log(process.getActiveResourcesInfo().filter((n) => /TCP|Connect/.test(n)).sort().join()); await once(c, 'connect'); await new Promise((r) => setTimeout(r, 20));
  console.log(process.getActiveResourcesInfo().filter((n) => /TCP|Connect/.test(n)).sort().join(), process._getActiveHandles().filter((h) => h instanceof net.Socket && h.remotePort === port).length, process._getActiveHandles().includes(server)); c.unref(); server.unref(); console.log(process.getActiveResourcesInfo().filter((n) => /TCP|Connect/.test(n)).join()); c.ref(); server.ref();
  let n = 0; console.log(c.setTimeout(30, () => { n++; }) === c, c.timeout); const [t] = await Promise.all([once(c, 'timeout'), new Promise((r) => setTimeout(r, 80))]); console.log('timeout', t.length, n, c.destroyed);
  c.setTimeout(0); c.on('timeout', () => console.log('not again')); await new Promise((r) => setTimeout(r, 60)); const f = () => console.log('never'); c.setTimeout(20, f); c.setTimeout(0, f); await new Promise((r) => setTimeout(r, 40));
  let fired = false; c.removeAllListeners('timeout'); c.setTimeout(200, () => { fired = true; }); const beat = setInterval(() => c.write('x'), 40); await new Promise((r) => setTimeout(r, 320)); clearInterval(beat); console.log('kept alive by writes', fired); c.setTimeout(0);
  process.once('warning', (w) => console.log(w.name, w.message)); c.setTimeout(2 ** 32); c.setTimeout(0); await new Promise((r) => setTimeout(r, 10));
  c.end(); await once(c, 'close'); console.log('closed'); const again = c.connect(port, '127.0.0.1'); await once(again, 'connect'); console.log('connected again', again === c, c.destroyed, c.bytesRead); c.destroy(); await once(c, 'close');
  const idle = net.connect(port, '127.0.0.1'); await once(idle, 'connect'); idle.unref(); while (last.destroyed) await new Promise((r) => setTimeout(r, 1)); last.unref(); server.unref(); process.on('exit', () => console.log('the program ends with an open socket', !idle.destroyed, server.listening));
})();
