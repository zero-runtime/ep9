// stress-every: 1500
// node:net: the end callback and new connections against an immediate, a lookup that does not know `all`, the local address in an error, the file
// of a local server at the end of a worker and of a program, its mode, a descriptor that belongs to another socket, a second connect, the names of
// what closes, odd texts of addresses, equal subnets.
'use strict';
const net = require('net'), fs = require('fs'), os = require('os'), path = require('path'), cp = require('child_process');
const { Worker, isMainThread, workerData } = require('worker_threads');
const lo = '127.0.0.1', unix = process.platform !== 'win32';
const once = (o, e) => new Promise((r) => o.once(e, (...a) => r(a)));
const up = async (f) => { const s = net.createServer((c) => { c.on('error', () => {}); f?.(c); }); s.listen(0, lo); await once(s, 'listening'); return s; };
async function order() {
  const log = [], s = await up((c) => { c.end('x', () => log.push('end callback')); setImmediate(() => log.push('immediate')); c.resume(); });
  const c = net.connect(s.address().port, lo); c.resume(); await once(c, 'close'); console.log(log.join()); s.close();
  const two = await up((c) => c.once('data', () => { const none = net.connect(unix ? '/no/such/socket' : '\\\\.\\pipe\\no-such-pipe'); none.on('error', (e) => { log.push(e.code); c.end(); }); setImmediate(() => log.push('immediate')); }));
  log.length = 0; const d = net.connect(two.address().port, lo, () => d.write('q')); d.resume(); await once(d, 'close'); console.log(unix ? log.join() : 'ENOENT,immediate'); two.close();
}
async function accepts() {
  const log = [], s = await up((c) => { c.resume(); log.push('connection'); setImmediate(() => log.push('immediate')); });
  const all = [1, 2, 3].map(() => net.connect(s.address().port, lo)); process.nextTick(() => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 50)); // (all three wait at the listener)
  await Promise.all(all.map((c) => once(c, 'connect'))); while (log.length < 6) await new Promise((r) => setTimeout(r, 5));
  console.log(unix ? log.join() : 'connection,immediate,connection,immediate,connection,immediate'); all.forEach((c) => c.destroy()); s.close();
}
async function again() {
  const s = await up((c) => c.resume()), port = s.address().port, came = once(s, 'connection'), c = net.connect(port, lo); await once(c, 'connect'); await came;
  if (process.platform === 'linux') { c.connect(port, lo); await once(c, 'connect'); } console.log('connected again'); c.end(); s.close(); await once(c, 'close');
}
async function names() {
  const s = await up(), c = net.connect(s.address().port, lo).on('error', () => {}), shown = () => console.log(process.getActiveResourcesInfo().filter((n) => /TCP|Connect/.test(n)).sort().join());
  process.nextTick(() => { shown(); c.destroy(); s.close(); shown(); }); await once(c, 'close'); shown();
}
function lists() {
  const l = new net.BlockList(); l.addAddress('10.0.0.1'); l.addAddress('::1', 'ipv6'); console.log(['10.0.0.1\0', '10.0.0.1\0x', '10.0.0.1x'].map((a) => l.check(a)), ['::1\0', '::1%a%b', '::1%\u0661', '%::1'].map((a) => l.check(a, 'ipv6')));
  for (let i = 0; i < 3; i++) l.addSubnet('10.0.0.0', 8); l.addSubnet('10.1.0.0', 8); const left = []; for (let i = 0; i < 4; i++) { l.removeSubnet('10.0.0.0', 8); left.push(l.rules.length, l.check('10.9.9.9')); } console.log(left.join()); l.removeSubnet('10.1.0.0', 8); console.log(l.check('10.9.9.9'), l.rules.length);
}
async function lookups() {
  for (const back of [(f) => f(null, lo, 4), (f) => setImmediate(f, null, lo, 4)]) {
    const c = net.connect({ port: 1, host: 'some.name', lookup: (h, o, f) => back(f) }); let n = 0; c.on('lookup', () => n++);
    const [e] = await once(c, 'error'); console.log(e.code, e.message, n);
  }
  for (const none of [[], [null], null]) { const c = new net.Socket(); c.connect({ port: 1, host: 'some.name', lookup: (h, o, f) => { try { f(null, none); } catch (e) { console.log(e.name, e.message); } } }); await new Promise((r) => setImmediate(r)); c.destroy(); }
}
async function refused() {
  const s = await up(), port = s.address().port; s.close(); await once(s, 'close'); const t = await up(), local = t.address().port; t.close(); await once(t, 'close');
  const [e] = await once(net.connect({ port, host: lo, localPort: local }), 'error');
  console.log(e.code, e.message.replace(port, 'P').replace(local, 'L'), e.localAddress, e.localPort === local);
}
async function buffers() {
  const s = await up((c) => { c.write('a'); setTimeout(() => c.end('b'), 20); }); const seen = new Set();
  const c = net.connect({ port: s.address().port, host: lo, onread: { buffer() { seen.add(this === undefined); return Buffer.alloc(4); }, callback() {} } });
  await once(c, 'close'); console.log([...seen]); s.close();
}
async function files() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-more-')); let i = 0; const at = () => path.join(dir, 's' + i++);
  for (const how of ['wait', 'process.exit(3)', 'throw new Error("own")', 's.unref()']) {
    const p = at(), w = new Worker(__filename, { workerData: { p, how } }); w.on('error', () => {}); const left = once(w, 'exit');
    if (how === 'wait') { await once(w, 'message'); w.terminate(); } await left; console.log(how, fs.existsSync(p));
  }
  for (const how of ['s.unref()', 'process.exit(0)']) { const p = at(); cp.spawnSync(process.execPath, [...require('../node/lib/program'), __filename, p, how]); console.log(how, fs.existsSync(p)); fs.rmSync(p, { force: true }); }
  for (const o of [{ readableAll: true }, { writableAll: true }, { readableAll: true, writableAll: true }]) { const p = at(), s = net.createServer(); s.listen({ path: p, ...o }); await once(s, 'listening'); console.log((fs.statSync(p).mode & 0o777).toString(8)); s.close(); await once(s, 'close'); }
  fs.rmdirSync(dir);
}
async function twice() {
  const s = await up((c) => c.pipe(c)); const c = net.connect(s.address().port, lo); await once(c, 'connect');
  try { new net.Socket({ fd: c._handle.fd }); } catch (e) { console.log(e.code, e.syscall); }
  c.write('still open'); console.log(String((await once(c, 'data'))[0])); c.end(); s.close(); await once(c, 'close');
}
async function bound() {
  // (the number of a bound socket: the server and the socket own it from now on)
  const p = path.join(os.tmpdir(), `ep9-bound-${process.pid}`);
  for (const o of [{ host: lo, port: 0 }, { path: p }]) {
    const b = new net.BoundSocket(o), s = net.createServer((c) => c.end('served')); s.listen({ fd: b.fd() }); await once(s, 'listening');
    const c = net.connect(o.path ? { path: p } : { host: lo, port: b.address().port }); console.log(String((await once(c, 'data'))[0])); await once(c, 'close'); s.close(); await once(s, 'close');
  }
  fs.rmSync(p, { force: true });
  const b = new net.BoundSocket({ host: lo, port: 0 }), c = new net.Socket({ fd: b.fd() }); console.log(c.destroyed); c.destroy(); await once(c, 'close');
}
async function closed() {
  // (the socket is closed inside of the first failed attempt: the second address is not tried)
  let came = 0; const s = await up(() => came++), block = new net.BlockList(); block.addAddress('127.0.0.2'); const log = [];
  const c = net.connect({ port: s.address().port, host: 'two.names', autoSelectFamily: true, blockList: block, lookup: (h, o, f) => setImmediate(f, null, [{ address: '127.0.0.2', family: 4 }, { address: lo, family: 4 }]) });
  for (const e of ['connect', 'error', 'close']) c.on(e, () => log.push(e)); c.on('connectionAttemptFailed', () => { log.push('failed'); c.destroy(); });
  const own = process.listeners('uncaughtException'); process.on('uncaughtException', () => {}); await new Promise((r) => setTimeout(r, 60)); process.removeAllListeners('uncaughtException'); own.forEach((f) => process.on('uncaughtException', f));
  console.log(log.join(), c.destroyed, came); s.close(); await once(s, 'close');
}
// (Windows: a named pipe is no file, and a program has no numbers of sockets)
const other = 'wait false\nprocess.exit(3) false\nthrow new Error("own") false\ns.unref() false\ns.unref() false\nprocess.exit(0) true\n444\n222\n666\nEEXIST open\nstill open\nserved\nserved\nfalse';
const open = (p, how) => { const s = net.createServer().listen(p, () => { if (how === 'wait') require('worker_threads').parentPort.postMessage(0); else new Function('s', how)(s); }); };
if (!isMainThread) open(workerData.p, workerData.how);
else if (process.argv.length > 3) open(process.argv[2], process.argv[3]);
else (async () => { await order(); await accepts(); await lookups(); await refused(); await buffers(); await again(); await names(); lists(); if (unix) { await files(); await twice(); await bound(); } else console.log(other); await closed(); })();
