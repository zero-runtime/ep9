// node:tty replaced hooks: hasColors ignoring this.getColorDepth, replaced write/emit,
// WriteStream prototype method forwarding with dynamic receiver.
// node: 24.22.1
// stress-every: 25
'use strict';
const tty = require('node:tty');

// 1. WriteStream.prototype.hasColors does NOT call this.getColorDepth (matches Node 24.22.1)
let depthCalled = 0;
const fakeWs = {
  getColorDepth() { depthCalled++; return 24; },
};
Object.setPrototypeOf(fakeWs, tty.WriteStream.prototype);
const hc1 = fakeWs.hasColors(256, { FORCE_COLOR: '1' });
const hc2 = fakeWs.hasColors(16, { FORCE_COLOR: '1' });
const hc3 = fakeWs.hasColors({ NO_COLOR: '1' });
console.log('hasColors bypass getColorDepth:', depthCalled, hc1, hc2, hc3);

// 2. hasColors invalid count argument checks
for (const bad of ['16', {}, Symbol('s'), -1, 0, 1.5, NaN]) {
  try {
    tty.WriteStream.prototype.hasColors(bad, { FORCE_COLOR: '1' });
    console.log('bad count ok:', String(bad));
  } catch (e) {
    console.log('bad count err:', typeof bad, e.name, e.code);
  }
}

// 3. cursorTo / moveCursor / clearLine / clearScreenDown observe dynamically replaced .write()
const calls = [];
let writeRet = false;
const dyn = Object.create(tty.WriteStream.prototype);
dyn.write = function(chunk, cb) {
  calls.push(['w1', chunk, typeof cb]);
  if (typeof cb === 'function') cb();
  return writeRet;
};
console.log('dyn false:', dyn.cursorTo(1, 2), dyn.moveCursor(0, 1), dyn.clearLine(0), dyn.clearScreenDown());
writeRet = true;
dyn.write = function(chunk, cb) {
  calls.push(['w2', chunk, typeof cb]);
  if (typeof cb === 'function') cb('arg');
  return writeRet;
};
let cbCount = 0;
console.log('dyn true:', dyn.cursorTo(3, () => cbCount++), dyn.moveCursor(-2, 0, () => cbCount++));
console.log('dyn calls:', calls.length, cbCount, calls[0][0], calls[calls.length - 1][0]);

// 4. WriteStream.prototype.getWindowSize reads live this.columns / this.rows
const sized = Object.create(tty.WriteStream.prototype);
sized.columns = 132;
sized.rows = 43;
console.log('getWindowSize:', sized.getWindowSize());

// 5. WriteStream.prototype._refreshSize with custom _handle.getWindowSize & emit
const refreshed = Object.create(tty.WriteStream.prototype);
refreshed.columns = 80;
refreshed.rows = 24;
const emitted = [];
refreshed.emit = (ev) => emitted.push(ev);
refreshed._handle = {
  getWindowSize(out) { out[0] = 100; out[1] = 30; return 0; },
};
refreshed._refreshSize();
console.log('refresh 1:', refreshed.columns, refreshed.rows, emitted);
// Same size does not emit resize again
refreshed._refreshSize();
console.log('refresh 2:', refreshed.columns, refreshed.rows, emitted);
// Failed getWindowSize (returns errno) does not change size or emit
refreshed._handle = {
  getWindowSize() { return -1; },
};
refreshed._refreshSize();
console.log('refresh err:', refreshed.columns, refreshed.rows, emitted);
