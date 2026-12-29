// Duplex, Transform, PassThrough, consumers.text, pipeline, and stream/promises across
// node:vm contexts and worker_threads Workers compared with Node 24.22.1.
'use strict';

const vm = require('node:vm');
const { Worker, isMainThread, parentPort } = require('node:worker_threads');
const Stream = require('node:stream');
const promises = require('node:stream/promises');
const { text } = require('node:stream/consumers');

if (!isMainThread) {
  (async () => {
    const { PassThrough, Transform, Readable, Writable } = Stream;
    const pt = new PassThrough();
    pt.write('wk-');
    pt.end('pt');
    const ptTxt = await text(pt);

    const out = [];
    await promises.pipeline(
      Readable.from(['w1', 'w2']),
      new Transform({ objectMode: true, transform(c, _e, cb) { cb(null, c.toUpperCase()); } }),
      new Writable({ objectMode: true, write(c, _e, cb) { out.push(c); cb(); } }),
    );
    parentPort.postMessage(`${ptTxt}|${out.join(',')}`);
  })().catch((e) => {
    parentPort.postMessage('ERR:' + e.message);
  });
} else {
  async function main() {
    // 1. node:vm context using host Duplex / Transform / PassThrough / consumers.text
    const ctx = vm.createContext({ Stream, text, promises, Buffer });
    const vmRes = await vm.runInContext(`(async () => {
      const { Duplex, Transform, PassThrough, Readable, Writable } = Stream;
      const d = new Duplex({
        read() {},
        write(c, _e, cb) { this.push(c); cb(); },
      });
      d.write('vm-');
      d.end();
      d.push(null);
      const t1 = await text(d);

      const pt = new PassThrough();
      pt.end('ok');
      const t2 = await text(pt);

      const got = [];
      await promises.pipeline(
        Readable.from(['v1']),
        new Transform({ objectMode: true, transform(c, _e, cb) { cb(null, c + '!'); } }),
        new Writable({ objectMode: true, write(c, _e, cb) { got.push(c); cb(); } }),
      );
      return t1 + t2 + '|' + got.join(',') + '|' + (pt instanceof PassThrough) + '|' + (pt instanceof Duplex);
    })()`, ctx);
    console.log('vm', vmRes);

    // 2. Worker thread isolation
    const workerRes = await new Promise((resolve, reject) => {
      const w = new Worker(__filename);
      w.on('message', resolve);
      w.on('error', reject);
    });
    console.log('worker', workerRes);
  }
  main().catch((e) => { console.error(e); process.exitCode = 1; });
}
