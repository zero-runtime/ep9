// stress-every: 8192
// Deep synchronous recursion through Writable.prototype.write -> _write -> cb() -> write()
// must throw a catchable RangeError (no crash/signal) on all platforms, leaving streams usable.
'use strict';

const { Writable } = require('node:stream');

let caught = null;
let count = 0;
const w = new Writable({
  write(_chunk, _enc, cb) {
    cb();
    if (++count < 100000) {
      this.write('x');
    }
  },
});

try {
  w.write('x');
} catch (err) {
  caught = err;
}

console.log('caught', caught instanceof RangeError, caught && caught.name, count < 100000);

// Stream runtime remains healthy after recovering from stack overflow.
const ok = [];
const w2 = new Writable({
  write(chunk, _enc, cb) {
    ok.push(chunk.toString());
    cb();
  },
});
w2.write('after');
w2.end('ok', () => {
  console.log('after', ok.join('+'), w2.writableFinished);
});
