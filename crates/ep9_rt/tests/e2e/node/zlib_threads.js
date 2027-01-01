// A long job on one thread: the others take what comes behind it, also the first steps of a zstd stream, which stays on
// its thread.
// stress-every: 400
'use strict';
const zlib = require('node:zlib');
const big = Buffer.alloc(12 << 20);
let s = 1;
for (let i = 0; i < big.length; i += 4096) { s = (Math.imul(s, 1103515245) + 12345) | 0; big.fill(String(s), i, i + 4096); }
const step = (z) => new Promise((ok) => z.write('abc', ok));
(async () => {
  const old = zlib.createZstdCompress();
  await step(old);
  for (const [name, make] of [['a new stream', () => zlib.createZstdCompress()], ['a stream that was there', () => old]]) {
    let order;
    // (On a machine with other work, the system can hold one of the threads for longer than the long job takes.)
    for (let i = 0; i < 10 && order?.[0] !== name; i++) {
      order = [];
      const long = new Promise((ok) => zlib.gzip(big, { level: 9 }, () => { order.push('the long job'); ok(); }));
      await new Promise((ok) => setTimeout(ok, 5));
      await step(make());
      order.push(name);
      await long;
    }
    print(order.join(', then '));
  }
})();
