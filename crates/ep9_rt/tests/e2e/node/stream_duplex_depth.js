// stress-every: 8192
// Deep synchronous recursion through PassThrough/Transform (push -> data -> push, _transform ->
// _write, backpressure _read -> kCallback -> clearBuffer -> _write -> read) must throw a catchable
// RangeError (no crash/signal) on all platforms (including Windows 1 MiB stack), and consumers.text
// over many async chunks must use constant native stack, leaving the runtime healthy.
'use strict';

const { Transform, PassThrough } = require('node:stream');
const { text } = require('node:stream/consumers');

async function run() {
  // 1. PassThrough flowing push -> data -> push recursion throws catchable RangeError
  let caught1 = null;
  let count1 = 0;
  const pt = new PassThrough({ objectMode: true });
  pt.on('data', () => {
    if (++count1 < 100000) {
      pt.push('x');
    }
  });
  try {
    pt.write('x');
  } catch (err) {
    caught1 = err;
  }
  pt.destroy();
  console.log('pt-depth', caught1 instanceof RangeError, caught1 && caught1.name, count1 < 100000);

  // 2. Transform _transform -> _write recursion throws catchable RangeError
  let caught2 = null;
  let count2 = 0;
  const tf = new Transform({
    objectMode: true,
    transform(chunk, enc, cb) {
      if (++count2 < 100000) {
        this._write(chunk, enc, cb);
        return;
      }
      cb(null, chunk);
    },
  });
  tf.on('data', () => {});
  try {
    tf.write('y');
  } catch (err) {
    caught2 = err;
  }
  tf.destroy();
  console.log('tf-depth', caught2 instanceof RangeError, caught2 && caught2.name, count2 < 100000);

  // 3. Transform backpressure _read -> kCallback -> clearBuffer -> _write -> push -> _read recursion
  let count3 = 0;
  const tfBp = new Transform({
    objectMode: true,
    highWaterMark: 1,
    transform(chunk, _e, cb) {
      cb(null, chunk);
    },
  });
  tfBp.on('error', () => {});
  const origRead = tfBp._read;
  tfBp._read = function () {
    origRead.call(this);
    if (++count3 < 100000) {
      this.write('z');
      this.read();
    }
  };
  tfBp.write('z');
  tfBp.write('z');
  let caught3 = null;
  try {
    tfBp.read();
  } catch (err) {
    caught3 = err;
  }
  await new Promise((res) => setImmediate(res));
  const sawRange3 = (caught3 instanceof RangeError) || (tfBp.errored instanceof RangeError);
  tfBp.destroy();
  console.log('tf-bp-depth', sawRange3, count3 < 100000);

  // 4. consumers.text over 2,000 async chunks runs on constant native stack
  const many = await text((async function* () {
    for (let i = 0; i < 2000; i++) yield 'a';
  })());
  console.log('text-many', many.length);

  // 5. Runtime remains healthy after stack-overflow recovery
  const ok = new PassThrough();
  const got = [];
  ok.on('data', (c) => got.push(c.toString()));
  ok.write('after-');
  ok.end('ok');
  await new Promise((res) => ok.on('end', res));
  console.log('after', got.join(''), ok.readableEnded, ok.writableFinished);
}

run().catch((e) => { console.error(e); process.exitCode = 1; });
