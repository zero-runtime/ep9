// Replaced members on Writable, Stream, Buffer, and process.nextTick must be respected dynamically.
'use strict';

// 0. Pre-import Buffer.isEncoding / Buffer.from hooks (must not be eagerly snapshotted on load)
const { Buffer } = require('node:buffer');
const origPreIsEnc = Buffer.isEncoding;
const origPreFrom = Buffer.from;
const origFromDesc = Object.getOwnPropertyDescriptor(Buffer, 'from');
let preIsEncCalls = 0;
let preFromGets = 0;
Buffer.isEncoding = (enc) => {
  preIsEncCalls++;
  return enc === 'pre-enc' || origPreIsEnc(enc);
};
Object.defineProperty(Buffer, 'from', {
  configurable: true,
  enumerable: true,
  get() {
    preFromGets++;
    return origPreFrom;
  },
});

const Stream = require('node:stream');
const preFromGetsAtLoad = preFromGets;
Object.defineProperty(Buffer, 'from', origFromDesc);
const { Writable, finished, destroy } = Stream;
const out = [];
const log = (...a) => out.push(a.map(String).join(' '));
{
  const wPre = new Writable({ defaultEncoding: 'pre-enc', write(_c, _e, cb) { cb(); } });
  log('pre-import-buffer', preFromGetsAtLoad, preIsEncCalls, wPre._writableState.defaultEncoding);
  Buffer.isEncoding = origPreIsEnc;
}

// 1. Replaced _write, _writev, _final, _destroy, _construct, emit, destroy, uncork
{
  const w = new Writable({
    construct(cb) {
      log('opt-construct');
      cb();
    },
    write(_c, _e, cb) {
      log('opt-write');
      cb();
    },
    final(cb) {
      log('opt-final');
      cb();
    },
    destroy(err, cb) {
      log('opt-destroy', err ? err.message : null);
      cb(err);
    },
  });

  // Replace _construct before constructNT runs
  w._construct = function(cb) {
    log('replaced-construct');
    cb();
  };
  // Replace _write dynamically
  w._write = function(chunk, enc, cb) {
    log('replaced-write', Buffer.isBuffer(chunk) ? chunk.toString() : chunk, enc);
    cb();
  };
  // Replace _writev dynamically
  w._writev = function(chunks, cb) {
    log('replaced-writev', chunks.length, chunks.allBuffers);
    cb();
  };
  // Replace _final dynamically
  w._final = function(cb) {
    log('replaced-final');
    cb();
  };
  // Replace _destroy dynamically
  w._destroy = function(err, cb) {
    log('replaced-destroy', err);
    cb(err);
  };
  // Wrap emit
  const origEmit = w.emit;
  w.emit = function(ev, ...args) {
    if (typeof ev === 'string') log('emit', ev);
    return origEmit.call(this, ev, ...args);
  };
  // Wrap uncork
  const origUncork = w.uncork;
  w.uncork = function() {
    log('replaced-uncork');
    return origUncork.call(this);
  };

  w.cork();
  w.write('a');
  w.write('b');
  w.end('c', () => {
    log('end-cb');
  });
}

// 2. Replaced Buffer.isEncoding & Buffer.from & Stream._isArrayBufferView & Stream._uint8ArrayToBuffer
{
  const origIsEnc = Buffer.isEncoding;
  const origFrom = Buffer.from;
  const origIsAbv = Stream._isArrayBufferView;
  const origU8 = Stream._uint8ArrayToBuffer;

  const seen = [];
  const w = new Writable({
    write(chunk, enc, cb) {
      seen.push(`${enc}:${chunk && chunk.tag ? chunk.tag : String(chunk)}`);
      cb();
    },
  });

  Buffer.isEncoding = (enc) => {
    seen.push(`isEnc:${enc}`);
    return enc === 'custom-enc' || origIsEnc(enc);
  };
  Buffer.from = (chunk, enc) => {
    seen.push(`from:${chunk}:${enc}`);
    return { tag: `B(${chunk},${enc})`, length: 3 };
  };
  w.write('hi', 'custom-enc');

  Stream._isArrayBufferView = (v) => {
    seen.push(`isAbv:${typeof v}`);
    return Boolean(v && v.fakeView) || origIsAbv(v);
  };
  Stream._uint8ArrayToBuffer = (v) => {
    seen.push(`u8:${v.fakeView}`);
    return { tag: `V(${v.fakeView})`, length: 2 };
  };
  w.write({ fakeView: 'ok' });

  Buffer.isEncoding = origIsEnc;
  Buffer.from = origFrom;
  Stream._isArrayBufferView = origIsAbv;
  Stream._uint8ArrayToBuffer = origU8;
  log('replaced-helpers', seen.join('|'));
}

// 3. Replaced process.nextTick
{
  const origNT = process.nextTick;
  const queued = [];
  let ntCalls = 0;
  process.nextTick = function(fn, ...args) {
    ntCalls++;
    queued.push([fn, args]);
  };
  const w = new Writable({
    write(_c, _e, cb) { cb(); },
  });
  let cbCalled = 0;
  w.write('x', () => { cbCalled++; });
  process.nextTick = origNT;
  log('nt-intercepted', ntCalls, cbCalled);
  for (const [fn, args] of queued) fn(...args);
  log('nt-flushed', cbCalled);
}

// 4. Replaced this.destroy called by errorOrDestroy / Stream.destroy / kRejection
{
  const w = new Writable({
    write(_c, _e, cb) { cb(); },
  });
  let destroyCalls = [];
  w.destroy = function(err) {
    destroyCalls.push(err ? (err.code || err.message) : 'none');
    return Writable.prototype.destroy.call(this, err);
  };
  w.on('error', () => {});
  w.pipe();
  log('destroy-via-pipe', destroyCalls.join(','));

  const w2 = new Writable({ write(_c, _e, cb) { cb(); } });
  let d2 = [];
  w2.destroy = function(err) {
    d2.push(err ? err.name : 'none');
    return Writable.prototype.destroy.call(this, err);
  };
  w2.on('error', () => {});
  destroy(w2);
  log('destroy-via-static', d2.join(','));
}

// 5. eos with custom stream.on / stream.removeListener
{
  const calls = [];
  const fake = {
    _writableState: { finished: false, destroyed: false, autoDestroy: true, emitClose: true, closed: false },
    write() {},
    on(ev, fn) { calls.push(`on:${ev}`); this['_' + ev] = fn; },
    removeListener(ev) { calls.push(`off:${ev}`); },
  };
  const cleanup = finished(fake, () => calls.push('done'));
  cleanup();
  log('eos-custom', calls.join(','));
}

setImmediate(() => {
  console.log(out.join('\n'));
});
