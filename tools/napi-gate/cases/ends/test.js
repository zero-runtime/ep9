'use strict';
// Flags: --expose-gc
// The bytes of an addon end after the last use of the Buffer or the SharedArrayBuffer on them (ends.c: each once).
const assert = require('assert');
const { isMainThread, Worker, parentPort, workerData } = require('worker_threads');
const addon = require('./build/Release/ends.node');

const COUNT = 20;
const turn = () => new Promise((done) => setTimeout(done, 5));
// A collector that takes each word of the stack for a possible object can keep a few of them, so the test asks for
// most: how many ended, of `COUNT`.
async function most(ended) {
  for (let i = 0; i < 100 && ended() < COUNT; i++) {
    global.gc();
    await turn();
  }
  assert(ended() >= COUNT - 5 && ended() <= COUNT, `${ended()} of ${COUNT} ended`);
}
const buffers = () => Math.trunc(addon.counts() / 100);
const shared = () => addon.counts() % 100;

async function main() {
  for (let i = 0; i < COUNT; i++) {
    const b = addon.new_buffer();
    assert(Buffer.isBuffer(b) && b.length === 1 << 20 && b[0] === 7 && b.at(-1) === 7);
    b[5] = 1;
    assert.strictEqual(b.subarray(5, 6)[0], 1);
    if (i === 0) assert.strictEqual(addon.counts(), 0);
  }
  await most(buffers);

  // Workers write into the same bytes, and the bytes outlive them.
  const ends = [];
  for (let i = 0; i < COUNT; i++) {
    const s = addon.new_shared();
    assert(s instanceof SharedArrayBuffer && s.byteLength === 64);
    if (i >= 4) continue;
    const worker = new Worker(__filename, { workerData: s });
    ends.push(new Promise((done) => worker.once('exit', () => {
      assert.deepStrictEqual([...new Uint8Array(s, 0, 3)], [7, 42, 7]);
      done();
    })));
  }
  await Promise.all(ends);
  await most(shared);
  console.log('the bytes ended');
}

if (isMainThread) main();
else {
  new Uint8Array(workerData)[1] = 42;
  parentPort.close();
}
