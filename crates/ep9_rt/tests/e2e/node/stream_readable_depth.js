// stress-every: 8192
// Deep synchronous recursion through Readable.prototype.push -> emit('data') -> push(),
// read() -> emit('data') -> read(), and _read() -> push() -> read() must throw a catchable
// RangeError (no crash/signal) on all platforms (including Windows 1 MiB stack), leaving
// streams usable.
'use strict';

const { Readable } = require('node:stream');

async function run() {
  // 1. Flowing push -> emit('data') -> push recursion throws catchable RangeError
  let caught1 = null;
  let count1 = 0;
  const r1 = new Readable({ objectMode: true, read() {} });
  r1.on('data', () => {
    if (++count1 < 100000) {
      r1.push('x');
    }
  });
  await new Promise((res) => setImmediate(res));
  try {
    r1.push('x');
  } catch (err) {
    caught1 = err;
  }
  console.log('push-depth', caught1 instanceof RangeError, caught1 && caught1.name, count1 < 100000);

  // 2. Sync read -> emit('data') -> push -> read recursion (without _read) throws catchable RangeError
  let caught2 = null;
  let count2 = 0;
  const r2 = new Readable({
    objectMode: true,
    highWaterMark: 0,
    read() {},
  });
  r2.pause();
  r2.push('z');
  r2.on('data', () => {
    if (++count2 < 100000) {
      r2.push('z');
      r2.read();
    }
  });
  try {
    r2.read();
  } catch (err) {
    caught2 = err;
  }
  r2.destroy();
  console.log('read-data-depth', caught2 instanceof RangeError, caught2 && caught2.name, count2 < 100000);

  // 3. Sync _read -> push -> read recursion surfaces RangeError (no crash/signal)
  let count3 = 0;
  const r3 = new Readable({
    objectMode: true,
    highWaterMark: 100000,
    read() {
      if (++count3 < 100000) {
        this.push('y');
        this.read();
      }
    },
  });
  r3.on('error', () => {});
  let caught3 = null;
  try {
    r3.read();
  } catch (err) {
    caught3 = err;
  }
  await new Promise((res) => setImmediate(res));
  const sawRange3 = (caught3 instanceof RangeError) || (r3.errored instanceof RangeError);
  console.log('read-under-depth', sawRange3, count3 < 100000);

  // 3b. Stack overflow inside user _read is caught by read() and routed to errorOrDestroy (as Node)
  let err3b = null;
  function blow() {
    return blow();
  }
  const r3b = new Readable({
    objectMode: true,
    read() {
      blow();
    },
  });
  r3b.on('error', (e) => {
    err3b = e;
  });
  let caught3b = null;
  try {
    r3b.read();
  } catch (err) {
    caught3b = err;
  }
  await new Promise((res) => setImmediate(res));
  console.log(
    'read-blow-errored',
    caught3b === null,
    r3b.errored instanceof RangeError,
    err3b instanceof RangeError,
    r3b.destroyed,
  );

  // Runtime remains healthy after recovering from stack overflow.
  const r4 = new Readable({ encoding: 'utf8', read() {} });
  r4.push('after-');
  r4.push('ok');
  r4.push(null);
  const got = [];
  r4.on('data', (c) => got.push(c));
  await new Promise((res) => r4.on('end', res));
  console.log('after', got.join(''), r4.readableEnded);
}

run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
