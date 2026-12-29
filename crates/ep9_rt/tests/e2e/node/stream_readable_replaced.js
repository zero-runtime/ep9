// Every public member Readable reaches by name must be read dynamically so user replacements run.
'use strict';

const EventEmitter = require('node:events');
const Stream = require('node:stream');
const { Readable, Writable } = Stream;

const log = [];

// 1. Replaced _read, read, emit, pause, resume, destroy, on, listenerCount
const r = new Readable({ read() { log.push('orig-_read'); } });
r._read = function(size) {
  log.push('custom-_read:' + (typeof size));
  this.push('hi');
  this.push(null);
};
const origEmit = r.emit;
r.emit = function(ev, ...args) {
  log.push('emit:' + String(ev));
  return origEmit.call(this, ev, ...args);
};
const origPause = r.pause;
r.pause = function() {
  log.push('custom-pause');
  return origPause.call(this);
};
const origResume = r.resume;
r.resume = function() {
  log.push('custom-resume');
  return origResume.call(this);
};
const origRead = r.read;
r.read = function(...a) {
  log.push('custom-read:' + a.length);
  return origRead.apply(this, a);
};
const origDestroy = r.destroy;
r.destroy = function(...a) {
  log.push('custom-destroy');
  return origDestroy.apply(this, a);
};

const rDone = new Promise((res) => r.on('close', res));
r.on('data', (c) => log.push('data:' + c.toString()));
r.on('end', () => log.push('end-cb'));

// 2. Replaced Stream.prototype.on / removeListener / removeAllListeners
const origProtoOn = Stream.prototype.on;
const origProtoRm = Stream.prototype.removeListener;
const origProtoRma = Stream.prototype.removeAllListeners;
const protoLog = [];
Stream.prototype.on = function(ev, fn) { protoLog.push('sp.on:' + String(ev)); return origProtoOn.call(this, ev, fn); };
Stream.prototype.removeListener = function(ev, fn) { protoLog.push('sp.rm:' + String(ev)); return origProtoRm.call(this, ev, fn); };
Stream.prototype.removeAllListeners = function(...a) { protoLog.push('sp.rma:' + a.length); return origProtoRma.apply(this, a); };
{
  const r2 = new Readable({ read() {} });
  const fn = () => {};
  r2.on('foo', fn);
  r2.removeListener('foo', fn);
  r2.removeAllListeners('foo');
}
Stream.prototype.on = origProtoOn;
Stream.prototype.removeListener = origProtoRm;
Stream.prototype.removeAllListeners = origProtoRma;
console.log('proto-hooks', protoLog.join(','));

// 3. Replaced Buffer.from, Buffer.allocUnsafe, Stream._isArrayBufferView, Stream._uint8ArrayToBuffer
const origFrom = Buffer.from;
const origAllocUnsafe = Buffer.allocUnsafe;
const origIsAbv = Stream._isArrayBufferView;
const origU8 = Stream._uint8ArrayToBuffer;
const bufLog = [];
Buffer.from = function(...a) { bufLog.push('Buffer.from:' + a[1]); return origFrom.apply(this, a); };
Buffer.allocUnsafe = function(n) { bufLog.push('Buffer.allocUnsafe:' + n); return origAllocUnsafe.call(this, n); };
Stream._isArrayBufferView = function(x) { bufLog.push('isAbv'); return origIsAbv.call(this, x); };
Stream._uint8ArrayToBuffer = function(x) { bufLog.push('u8ToBuf'); return origU8.call(this, x); };
{
  const r3 = new Readable({ read() {} });
  r3.push('ab');
  r3.push(new Uint8Array([99, 100]));
  const combined = r3.read();
  bufLog.push('read:' + combined.toString());
}
Buffer.from = origFrom;
Buffer.allocUnsafe = origAllocUnsafe;
Stream._isArrayBufferView = origIsAbv;
Stream._uint8ArrayToBuffer = origU8;
console.log('buf-hooks', bufLog.join(','));

// 4. Replaced process.nextTick
const origNT = process.nextTick;
let ntCalls = 0;
process.nextTick = function(fn, ...a) {
  ntCalls++;
  return origNT.call(this, fn, ...a);
};
const r4 = new Readable({ read() {} });
r4.push('z');
r4.push(null);
r4.on('readable', () => { r4.read(); });
process.nextTick = origNT;
console.log('nt-replaced', ntCalls > 0);

// 5. Replaced pipe/unpipe/push hooks on source & dest
const pipeLog = [];
const src = new Readable({ objectMode: true, read() {} });
const origUnpipe = src.unpipe;
src.unpipe = function(d) { pipeLog.push('src.unpipe'); return origUnpipe.call(this, d); };
const dest = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
const origWrite = dest.write;
dest.write = function(c) { pipeLog.push('dest.write:' + c); return origWrite.call(this, c); };
const origEnd = dest.end;
dest.end = function() { pipeLog.push('dest.end'); return origEnd.call(this); };
const pipeDone = new Promise((res) => dest.on('finish', res));
src.pipe(dest);
src.push('p1');
src.push(null);

// 6. Replaced this.push during wrap()
const wrapLog = [];
const legacy = new EventEmitter();
const rw = new Readable({ objectMode: true });
const origPush = rw.push;
rw.push = function(c) { wrapLog.push('wrap.push:' + c); return origPush.call(this, c); };
rw.wrap(legacy);
legacy.emit('data', 'w1');
legacy.emit('end');
console.log('wrap-push', wrapLog.join(','));

// 7. Readable constructor fast-path invalidation guards (EventEmitter.init, captureRejections,
// proto _events/_maxListeners, Object.prototype option, invalid captureRejections, null-proto opts)
{
  const ctorLog = [];
  // 7a. EventEmitter.init replaced
  const origInit = EventEmitter.init;
  let initCalled = 0;
  EventEmitter.init = function(...a) {
    initCalled++;
    return origInit.apply(this, a);
  };
  new Readable({ read() {} });
  EventEmitter.init = origInit;
  ctorLog.push('ee-init:' + initCalled);

  // 7b. EventEmitter.captureRejections toggled live (without structural proto change)
  const kCap = Object.getOwnPropertySymbols(EventEmitter.prototype).find(
    (s) => s.description === 'kCapture'
  );
  const rCap0 = new Readable({ read() {} });
  EventEmitter.captureRejections = true;
  const rCap1 = new Readable({ read() {} });
  EventEmitter.captureRejections = false;
  const rCap2 = new Readable({ read() {}, captureRejections: true });
  ctorLog.push('cap:' + rCap0[kCap] + ',' + rCap1[kCap] + ',' + rCap2[kCap]);

  // 7c. EventEmitter.prototype._maxListeners truthy -> no own _maxListeners
  EventEmitter.prototype._maxListeners = 7;
  const rMax = new Readable({ read() {} });
  EventEmitter.prototype._maxListeners = undefined;
  ctorLog.push('max:' + Object.prototype.hasOwnProperty.call(rMax, '_maxListeners') + ':' + rMax._maxListeners);

  // 7d. Object.prototype option inherited
  Object.prototype.objectMode = true;
  const rOm = new Readable({ read() {} });
  delete Object.prototype.objectMode;
  ctorLog.push('proto-om:' + rOm.readableObjectMode);

  // 7e. Invalid captureRejections throws ERR_INVALID_ARG_TYPE
  let capErr = null;
  try {
    new Readable({ read() {}, captureRejections: 'bad' });
  } catch (e) {
    capErr = e.code;
  }
  ctorLog.push('cap-err:' + capErr);

  // 7f. Null-prototype options object
  const nullOpts = Object.create(null);
  nullOpts.objectMode = true;
  nullOpts.highWaterMark = 3;
  nullOpts.read = () => {};
  const rNull = new Readable(nullOpts);
  ctorLog.push('null-opts:' + rNull.readableObjectMode + ':' + rNull.readableHighWaterMark);

  // 7g. Readable.ReadableState.prototype replaced
  const origRsProto = Readable.ReadableState.prototype;
  const customRsProto = Object.create(origRsProto);
  customRsProto.customTag = 42;
  Readable.ReadableState.prototype = customRsProto;
  const rRsP = new Readable({ read() {} });
  Readable.ReadableState.prototype = origRsProto;
  ctorLog.push('rs-proto:' + rRsP._readableState.customTag);

  console.log('ctor-guards', ctorLog.join(','));
}

// 9. Replaced .call/.apply hooks on Stream.prototype.on / removeListener / removeAllListeners
{
  const hookLog = [];
  const wrappedMap = new Map();
  const origOnCall = Stream.prototype.on.call;
  const origRmCall = Stream.prototype.removeListener.call;
  const origRmaApply = Stream.prototype.removeAllListeners.apply;
  Stream.prototype.on.call = function(self, ev, fn) {
    const wrapped = (...a) => { hookLog.push('w:' + ev); return fn(...a); };
    wrappedMap.set(fn, wrapped);
    return origOnCall.call(this, self, ev, wrapped);
  };
  Stream.prototype.removeListener.call = function(self, ev, fn) {
    const wrapped = wrappedMap.get(fn) || fn;
    return origRmCall.call(this, self, ev, wrapped);
  };
  Stream.prototype.removeAllListeners.apply = function(self, a) {
    hookLog.push('rma-apply:' + a.length);
    return origRmaApply.call(this, self, a);
  };
  const rh = new Readable({ read() {} });
  const cb = () => hookLog.push('cb');
  rh.on('ping', cb);
  rh.emit('ping');
  rh.off('ping', cb);
  rh.emit('ping');
  hookLog.push('left:' + rh.listenerCount('ping'));
  rh.removeAllListeners('ping');
  delete Stream.prototype.on.call;
  delete Stream.prototype.removeListener.call;
  delete Stream.prototype.removeAllListeners.apply;
  console.log('fn-call-hooks', hookLog.join(','));
}

// 8. Replaced Stream.call hook installs error listeners on direct and subclass Readable
const streamCallSeen = [];
const streamCallDone = new Promise((resolve) => {
  const origStreamCall = Stream.call;
  Stream.call = function(self, opts) {
    streamCallSeen.push('stream-call:' + (this === Stream));
    const res = origStreamCall.call(this, self, opts);
    self.on('error', (e) => streamCallSeen.push('handled:' + e.message));
    return res;
  };
  const sc1 = new Readable({ read() { throw new Error('sc-e1'); } });
  class SubSc extends Readable {
    _read() { throw new Error('sc-e2'); }
  }
  const sc2 = new SubSc();
  Stream.call = origStreamCall;
  sc1.read();
  sc2.read();
  setImmediate(resolve);
});

Promise.all([rDone, pipeDone, streamCallDone]).then(() => {
  console.log('r-log', log.join(','));
  console.log('pipe-log', pipeLog.join(','));
  console.log('stream-call-log', streamCallSeen.join(','));
});
