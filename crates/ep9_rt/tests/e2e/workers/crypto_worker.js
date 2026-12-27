// node:crypto in a Worker and beside it, and with values of another vm context.
// node: 24.22.1
// stress-every: 100
'use strict';
const { Worker, isMainThread, parentPort, workerData } = require('worker_threads');
const c = require('crypto');
const work = (n) => { const h = c.createHash('sha256'); for (let i = 0; i < n; i++) { h.update(`line ${i}\n`); if (i % 7 === 0) h.update(new Uint8Array([i])); } return [h.copy().digest('hex'), h.digest('base64')]; };
if (!isMainThread) {
  parentPort.postMessage({ sums: work(workerData), id: crypto.randomUUID(), same: crypto === c.webcrypto });
  c.randomBytes(4, (e, b) => parentPort.postMessage({ async: [e, b.length] }));
} else {
  const vm = require('vm');
  const context = vm.createContext({ c });
  console.log(vm.runInContext(`
    const h = c.createHash('md5').update(new Uint8Array([97])).update('b');
    class Mine extends c.Hash {}
    const list = [h instanceof Object, h.digest('hex'), new Mine('md5').update(new DataView(new ArrayBuffer(1))).digest('hex'), c.hash('sha1', new Uint8Array(3)), c.randomFillSync(new Uint16Array(4)).length, c.timingSafeEqual(new Uint8Array(2), new ArrayBuffer(2))];
    try { c.createHash({}); } catch (e) { list.push(e.code, e instanceof Error); }
    list;`, context).join());
  const expected = work(900).join(); let ids = new Set([crypto.randomUUID()]), ends = 0;
  for (let i = 0; i < 3; i++) {
    const w = new Worker(__filename, { workerData: 900 }); const got = [];
    w.on('message', (m) => { if (m.id) ids.add(m.id); got.push(m.sums ? `${m.sums.join() === expected} ${m.same}` : m.async.join()); });
    w.on('exit', (code) => { console.log(code, got.join(' | ')); if (++ends === 3) console.log(ids.size); });
  }
}
