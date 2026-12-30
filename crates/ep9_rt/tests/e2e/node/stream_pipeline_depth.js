// stress-every: 2048
'use strict';

const { Readable, Writable } = require('node:stream');
const sp = require('node:stream/promises');
const tp = require('node:timers/promises');

// Verify constant native stack across many sequential async waits in:
// 1. Readable.from over a long async iterable
// 2. stream/promises.pipeline (pumpToNode) over a long async generator
// 3. timers/promises.setImmediate loop
(async () => {
  const N = 400;

  let fromSum = 0;
  const r = Readable.from((async function* () {
    for (let i = 1; i <= N; i++) yield i;
  })());
  for await (const x of r) fromSum += x;

  let pipeSum = 0;
  await sp.pipeline(
    async function* () {
      for (let i = 1; i <= N; i++) yield i;
    },
    async function* (src) {
      for await (const x of src) yield x;
    },
    new Writable({
      objectMode: true,
      write(c, _e, cb) {
        pipeSum += c;
        cb();
      },
    }),
  );

  let immCount = 0;
  for (let i = 0; i < 200; i++) {
    await tp.setImmediate();
    immCount++;
  }

  console.log('depth-ok:', fromSum, pipeSum, immCount);
})();
