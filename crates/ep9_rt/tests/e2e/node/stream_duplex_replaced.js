// Replaced public hooks, fast-path bailouts, and exact Proxy/getter access order for
// Duplex, Transform, PassThrough, and consumers.text compared with Node 24.22.1.
'use strict';

const EventEmitter = require('node:events');
const Stream = require('node:stream');
const { text } = require('node:stream/consumers');
const { Readable, Writable, Duplex, Transform, PassThrough } = Stream;

async function run() {
  // 1. Proxy option get order in new Duplex(opts)
  const dOrder = [];
  const dOpts = new Proxy({
    allowHalfOpen: false,
    readable: true,
    writable: true,
    read() {},
    write(_c, _e, cb) { cb(); },
    writev(_c, cb) { cb(); },
    destroy(_e, cb) { cb(); },
    final(cb) { cb(); },
  }, {
    get(t, p, r) { dOrder.push(String(p)); return Reflect.get(t, p, r); },
  });
  new Duplex(dOpts);
  console.log('duplex-proxy-order', dOrder.join(','));

  // 2. Proxy order in new Transform(opts) with readableHighWaterMark: 0
  const tOrder = [];
  const tOpts = new Proxy({
    readableHighWaterMark: 0,
    writableHighWaterMark: 32,
    transform(c, _e, cb) { cb(null, c); },
    flush(cb) { cb(); },
  }, {
    get(t, p, r) { tOrder.push('get:' + String(p)); return Reflect.get(t, p, r); },
    ownKeys(t) { tOrder.push('ownKeys'); return Reflect.ownKeys(t); },
  });
  const t0 = new Transform(tOpts);
  console.log('transform0-order', tOrder.join(','), t0.readableHighWaterMark, t0.writableHighWaterMark);

  // 3. Proxy order on Duplex.prototype.destroyed get & set
  const destLog = [];
  const dProxy = new Proxy({
    _readableState: {
      get destroyed() { destLog.push('r.get'); return true; },
      set destroyed(v) { destLog.push('r.set:' + v); },
    },
    _writableState: {
      get destroyed() { destLog.push('w.get'); return false; },
      set destroyed(v) { destLog.push('w.set:' + v); },
    },
  }, {
    get(t, p, r) { destLog.push('obj.get:' + String(p)); return Reflect.get(t, p, r); },
  });
  const dDesc = Object.getOwnPropertyDescriptor(Duplex.prototype, 'destroyed');
  console.log('dest-proxy-get', dDesc.get.call(dProxy), destLog.join(','));
  destLog.length = 0;
  dDesc.set.call(dProxy, true);
  console.log('dest-proxy-set', destLog.join(','));

  // 4. Replaced Readable.ReadableState / Writable.WritableState observed by new Duplex / PassThrough
  const origRS = Readable.ReadableState;
  const origWS = Writable.WritableState;
  let rsHits = 0;
  let wsHits = 0;
  Readable.ReadableState = function (...a) { rsHits++; return new origRS(...a); };
  Writable.WritableState = function (...a) { wsHits++; return new origWS(...a); };
  new Duplex();
  new PassThrough();
  Readable.ReadableState = origRS;
  Writable.WritableState = origWS;
  console.log('replaced-states', rsHits, wsHits);

  // 5. Replaced Stream.call / Duplex.call / Transform.call / EventEmitter.init
  const origSCall = Stream.call;
  const origDCall = Duplex.call;
  const origTCall = Transform.call;
  const origInit = EventEmitter.init;
  let sHits = 0;
  let dHits = 0;
  let tHits = 0;
  let iHits = 0;
  Stream.call = function (...a) { sHits++; return origSCall.apply(this, a); };
  Duplex.call = function (...a) { dHits++; return origDCall.apply(this, a); };
  Transform.call = function (...a) { tHits++; return origTCall.apply(this, a); };
  EventEmitter.init = function (...a) { iHits++; return origInit.apply(this, a); };
  new Duplex();
  new Transform();
  new PassThrough();
  Stream.call = origSCall;
  Duplex.call = origDCall;
  Transform.call = origTCall;
  EventEmitter.init = origInit;
  console.log('replaced-ctors', sHits, dHits, tHits, iHits);

  // 6. Replaced Transform.prototype.on observed by new PassThrough()
  const origOn = Transform.prototype.on;
  const onEvents = [];
  Transform.prototype.on = function (ev, fn) {
    onEvents.push(ev);
    return origOn.call(this, ev, fn);
  };
  new PassThrough();
  Transform.prototype.on = origOn;
  console.log('replaced-on', onEvents.join(','));

  // 7. Replaced Object.prototype option getter/setter bails out fast path
  const protoSets = [];
  Object.defineProperty(Object.prototype, 'allowHalfOpen', {
    get() { return false; },
    set(v) { protoSets.push(v); },
    configurable: true,
  });
  Object.defineProperty(Object.prototype, 'writableHighWaterMark', {
    get() { return 123; },
    configurable: true,
  });
  const dProtoOpt = new Duplex({});
  delete Object.prototype.allowHalfOpen;
  delete Object.prototype.writableHighWaterMark;
  console.log('obj-proto-opt', protoSets.join(','), dProtoOpt.writableHighWaterMark);

  // 8. Replaced instance hooks on PassThrough: _transform, _flush, _final, _write, _read, push, destroy, process.nextTick
  const hLog = [];
  const pt = new PassThrough();
  const origPush = pt.push;
  pt.push = function (c, e) {
    hLog.push('push:' + (c === null ? 'null' : c.toString()));
    return origPush.call(this, c, e);
  };
  pt._transform = function (c, _e, cb) {
    hLog.push('tf:' + c.toString());
    cb(null, c.toString().toUpperCase());
  };
  pt._flush = function (cb) {
    hLog.push('flush');
    cb(null, '!');
  };
  const got = [];
  pt.on('data', (c) => got.push(c.toString()));
  pt.write('ab');
  pt.end();
  await new Promise((res) => pt.on('end', res));
  console.log('hooks-pt', got.join(''), hLog.join(','));

  // 9. Replaced process.nextTick observed when Transform._transform pushes null before cb()
  const origNT = process.nextTick;
  let ntCalls = 0;
  const ptNT = new Transform({
    transform(_c, _e, cb) {
      this.push(null);
      process.nextTick = function (...a) { ntCalls++; return origNT.apply(this, a); };
      cb();
      process.nextTick = origNT;
    },
  });
  ptNT.resume();
  ptNT.write('x');
  await new Promise((res) => setImmediate(res));
  console.log('hooks-nt', ntCalls >= 1);

  // 10. Replaced _write & _read on PassThrough
  const wrLog = [];
  const ptWR = new PassThrough();
  ptWR._write = function (c, _e, cb) { wrLog.push('w:' + c.toString()); cb(); };
  ptWR._read = function () { wrLog.push('r'); this.push(null); };
  ptWR.write('z');
  ptWR.read();
  console.log('hooks-wr', wrLog.join(','));

  // 11. Replaced destroy called when custom _final + _flush errors
  let destroySeen = null;
  const tDest = new Transform({
    transform(c, _e, cb) { cb(null, c); },
    flush(cb) { cb(new Error('d-err')); },
    final(cb) { cb(); },
  });
  tDest.destroy = function (err) { destroySeen = err && err.message; return this; };
  tDest.end('a');
  await new Promise((res) => setImmediate(res));
  console.log('hooks-destroy', destroySeen);

  // 12. Replaced TextDecoder.prototype.decode IS observed by consumers.text; globalThis.TextDecoder is NOT
  const OrigTD = globalThis.TextDecoder;
  const origDecode = OrigTD.prototype.decode;
  let tdCtor = 0;
  let tdDecode = 0;
  globalThis.TextDecoder = class FakeTD {
    constructor() { tdCtor++; }
    decode() { return 'FAKE'; }
  };
  OrigTD.prototype.decode = function (...a) {
    tdDecode++;
    return origDecode.apply(this, a);
  };
  const out = await text((async function* () {
    yield Buffer.from('ok');
  })());
  OrigTD.prototype.decode = origDecode;
  globalThis.TextDecoder = OrigTD;
  console.log('hooks-td', out, tdCtor, tdDecode);

  // 13. Mutating PassThrough.prototype.on AFTER new Duplex() still runs on new PassThrough()
  new Duplex();
  const ptOnEvents = [];
  PassThrough.prototype.on = function (ev, fn) {
    ptOnEvents.push(ev);
    return origOn.call(this, ev, fn);
  };
  new PassThrough();
  delete PassThrough.prototype.on;
  console.log('pt-proto-on-after-duplex', ptOnEvents.join(','));

  // 14. Replacing Stream.prototype.on via Stream.prototype swap is observed by new PassThrough()
  const origStreamProto = Stream.prototype;
  const origEeOn = EventEmitter.prototype.on;
  const spEvents = [];
  try {
    Stream.prototype = {
      on(ev, fn) {
        spEvents.push(ev);
        return origEeOn.call(this, ev, fn);
      },
    };
    new PassThrough();
  } finally {
    Stream.prototype = origStreamProto;
  }
  console.log('replaced-stream-proto', spEvents.join(','));

  // 15. Temporarily replacing require('node:buffer').Buffer after stream import does not corrupt writes
  const bufMod = require('node:buffer');
  const origBuf = bufMod.Buffer;
  let fakeBufCalls = 0;
  bufMod.Buffer = {
    from(...a) { fakeBufCalls++; return origBuf.from('FAKE'); },
    isEncoding: origBuf.isEncoding,
    [Symbol.species]: origBuf[Symbol.species],
  };
  const bChunks = [];
  const bw = new Writable({ write(c, _e, cb) { bChunks.push(c.toString()); cb(); } });
  bw.write('first');
  bufMod.Buffer = origBuf;
  bw.write('second');
  console.log('temp-buf-replace', fakeBufCalls, bChunks.join(','));

  // 16. Own Transform.call = Function.prototype.call must not mask a replaced Stream.call
  let maskedSHits = 0;
  Transform.call = Function.prototype.call;
  Stream.call = function (...a) { maskedSHits++; return origSCall.apply(this, a); };
  new PassThrough();
  delete Transform.call;
  Stream.call = origSCall;
  console.log('masked-stream-call', maskedSHits);

  // 17. Self-replacing kCallback getter on Transform._read calls the installed real callback
  const tKcb = new Transform({
    readableHighWaterMark: 1,
    transform(c, _e, cb) { this.push(c); cb(); },
  });
  const kCb = Object.getOwnPropertySymbols(tKcb).find((s) => String(s).includes('kCallback'));
  let kcbDone = false;
  tKcb.write('ab', () => { kcbDone = true; });
  const realCb = tKcb[kCb];
  let kcbGets = 0;
  Object.defineProperty(tKcb, kCb, {
    configurable: true,
    get() {
      kcbGets++;
      Object.defineProperty(this, kCb, { value: realCb, writable: true, enumerable: false, configurable: true });
      return () => {};
    },
  });
  tKcb.read();
  console.log('self-replacing-kcb', kcbGets, kcbDone);

  // 18. Replaced Transform.prototype._final.call observed when a custom _final is installed
  const origTFinal = Transform.prototype._final;
  const origTFinalCall = origTFinal.call;
  const tfOut = [];
  origTFinal.call = function (self, ...a) {
    self.push('trailer');
    return origTFinalCall.call(this, self, ...a);
  };
  const tFinalCall = new Transform({
    transform(c, _e, cb) { cb(null, c); },
    flush(cb) { cb(null, 'flush'); },
    final(cb) { cb(); },
  });
  tFinalCall.on('data', (c) => tfOut.push(c.toString()));
  tFinalCall.end('body');
  await new Promise((res) => tFinalCall.on('end', res));
  delete origTFinal.call;
  console.log('replaced-final-call', tfOut.join(','));
}

run().catch((e) => { console.error(e); process.exitCode = 1; });
