// Duplex, Transform, and PassThrough runtime semantics: allowHalfOpen, readable/writable:false,
// construct, signal, readableHighWaterMark:0, backpressure (kCallback), _flush, custom _final +
// prefinish, default _transform error, cork/uncork, pipe chains.
'use strict';

const Stream = require('node:stream');
const { Duplex, Transform, PassThrough, Readable, Writable } = Stream;

async function run() {
  // 1. Duplex options: readable:false, writable:false, allowHalfOpen
  const dOff = new Duplex({ readable: false, writable: false, allowHalfOpen: false });
  console.log('d-off', dOff.allowHalfOpen, dOff.readable, dOff.readableEnded, dOff._readableState.ended,
    dOff.writable, dOff.writableEnded, dOff.writableFinished);

  // 2. Duplex construct triggers both _readableState[kOnConstructed] and _writableState[kOnConstructed]
  const cLog = [];
  const dCon = new Duplex({
    construct(cb) {
      cLog.push('construct');
      setImmediate(() => { cLog.push('constructed'); cb(); });
    },
    read() { cLog.push('read'); this.push('R'); this.push(null); },
    write(chunk, _e, cb) { cLog.push('write:' + chunk.toString()); cb(); },
    final(cb) { cLog.push('final'); cb(); },
    destroy(err, cb) { cLog.push('destroy:' + (err ? err.message : 'null')); cb(err); },
  });
  dCon.write('W');
  dCon.end();
  const cChunks = [];
  dCon.on('data', (c) => cChunks.push(c.toString()));
  await new Promise((res) => dCon.on('close', res));
  console.log('d-construct', cChunks.join(','), cLog.join(','));

  // 3. Duplex allowHalfOpen: false auto-ends writable when readable ends
  const halfLog = [];
  const dHalf = new Duplex({
    allowHalfOpen: false,
    read() {},
    write(_c, _e, cb) { cb(); },
  });
  dHalf.on('end', () => halfLog.push('end'));
  dHalf.on('finish', () => halfLog.push('finish'));
  dHalf.on('close', () => halfLog.push('close'));
  dHalf.resume();
  dHalf.push(null);
  await new Promise((res) => dHalf.on('close', res));
  console.log('d-halfopen', halfLog.join(','));

  // 4. Duplex signal abort
  const ac = new AbortController();
  const dSig = new Duplex({ read() {}, write(_c, _e, cb) { cb(); }, signal: ac.signal });
  let sigErr = null;
  dSig.on('error', (e) => { sigErr = e; });
  ac.abort('boom');
  await new Promise((res) => dSig.on('close', res));
  console.log('d-signal', sigErr && sigErr.code, sigErr && sigErr.cause, dSig.destroyed);

  // 5. Duplex writev + cork/uncork + readableObjectMode/writableObjectMode
  const wvSeen = [];
  const dWv = new Duplex({
    readableObjectMode: true,
    writableObjectMode: false,
    readableHighWaterMark: 4,
    writableHighWaterMark: 32,
    read() {},
    writev(chunks, cb) {
      wvSeen.push(chunks.map((c) => c.chunk.toString()).join('+'));
      cb();
    },
  });
  console.log('d-modes', dWv.readableObjectMode, dWv.writableObjectMode, dWv.readableHighWaterMark, dWv.writableHighWaterMark);
  dWv.cork();
  dWv.write('aa');
  dWv.write('bb');
  dWv.uncork();
  console.log('d-writev', wvSeen.join(','));

  // 6. Transform readableHighWaterMark: 0 variants + setDefaultHighWaterMark(false, 0)
  const t0a = new Transform({ readableHighWaterMark: 0 });
  const t0b = new Transform({ readableHighWaterMark: 0, writableHighWaterMark: 64 });
  const t0c = new Transform({ highWaterMark: 0 });
  const prev = Stream.getDefaultHighWaterMark(false);
  Stream.setDefaultHighWaterMark(false, 0);
  const t0d = new Transform();
  const t0e = new Transform({});
  Stream.setDefaultHighWaterMark(false, prev);
  console.log('t-hwm0',
    t0a.readableHighWaterMark, t0a.writableHighWaterMark,
    t0b.readableHighWaterMark, t0b.writableHighWaterMark,
    t0c.readableHighWaterMark, t0c.writableHighWaterMark,
    t0d.readableHighWaterMark, t0d.writableHighWaterMark,
    t0e.readableHighWaterMark, t0e.writableHighWaterMark,
  );

  // 7. Transform backpressure via kCallback + _read resume
  const bp = [];
  const tBp = new Transform({
    objectMode: true,
    highWaterMark: 1,
    transform(chunk, _e, cb) {
      bp.push('t:' + chunk);
      cb(null, chunk.toUpperCase());
    },
  });
  const w1 = tBp.write('a', () => bp.push('cb:a'));
  const w2 = tBp.write('b', () => bp.push('cb:b'));
  bp.push(`mid:${w1},${w2},${tBp.readableLength},${tBp.writableLength}`);
  bp.push('r1:' + tBp.read());
  bp.push('r2:' + tBp.read());
  await new Promise((res) => setImmediate(res));
  console.log('t-bp', bp.join('|'));

  // 8. Transform _transform pushing null delays callback to nextTick + falsy non-null val ('' / 0)
  const fnLog = [];
  const tFalsy = new Transform({
    objectMode: true,
    transform(chunk, _e, cb) {
      if (chunk === 'stop') {
        this.push(null);
        fnLog.push('pushed-null');
        cb();
        fnLog.push('after-cb-sync');
        return;
      }
      cb(null, chunk);
    },
  });
  const gotFalsy = [];
  tFalsy.on('data', (c) => gotFalsy.push(JSON.stringify(c)));
  tFalsy.write(0);
  tFalsy.write('');
  tFalsy.write(false);
  tFalsy.write('stop', () => fnLog.push('stop-cb'));
  await new Promise((res) => setImmediate(res));
  console.log('t-falsy', gotFalsy.join(','), fnLog.join(','));

  // 9. Transform _transform error + _flush error + _flush with data
  const tErr = new Transform({
    transform(_c, _e, cb) { cb(new Error('t-boom')); },
  });
  let te = null;
  tErr.on('error', (e) => { te = e.message; });
  tErr.write('x');
  await new Promise((res) => setImmediate(res));
  console.log('t-err', te, tErr.destroyed);

  const tFlushErr = new Transform({
    transform(c, _e, cb) { cb(null, c); },
    flush(cb) { cb(new Error('flush-boom')); },
  });
  let fe = null;
  tFlushErr.on('error', (e) => { fe = e.message; });
  tFlushErr.resume();
  tFlushErr.end('hi');
  await new Promise((res) => setImmediate(res));
  console.log('t-flush-err', fe, tFlushErr.destroyed);

  // 10. Transform custom _final triggers prefinish -> final.call(this) -> _flush (success & error)
  const cfLog = [];
  const tCustomFinal = new Transform({
    transform(c, _e, cb) { cfLog.push('t:' + c); cb(null, c); },
    flush(cb) { cfLog.push('flush'); cb(null, 'F'); },
    final(cb) { cfLog.push('final'); cb(); },
  });
  tCustomFinal.on('data', (d) => cfLog.push('data:' + d));
  tCustomFinal.on('end', () => cfLog.push('end'));
  tCustomFinal.on('finish', () => cfLog.push('finish'));
  tCustomFinal.end('A');
  await new Promise((res) => tCustomFinal.on('close', res));
  console.log('t-custom-final', cfLog.join(','));

  const tCustomFinalFlushErr = new Transform({
    transform(c, _e, cb) { cb(null, c); },
    flush(cb) { cb(new Error('cf-flush-err')); },
    final(cb) { cb(); },
  });
  let cffe = null;
  tCustomFinalFlushErr.on('error', (e) => { cffe = e.message; });
  tCustomFinalFlushErr.resume();
  tCustomFinalFlushErr.end('B');
  await new Promise((res) => tCustomFinalFlushErr.on('close', res));
  console.log('t-custom-final-err', cffe, tCustomFinalFlushErr.destroyed);

  // 11. Default Transform._transform throws ERR_METHOD_NOT_IMPLEMENTED
  try {
    Transform.prototype._transform();
  } catch (e) {
    console.log('t-default-err', e.name, e.code, e.message);
  }

  // 12. PassThrough byte + objectMode + pipe chain
  const ptChain = [];
  const src = new Readable({ read() {} });
  const pt1 = new PassThrough();
  const pt2 = new PassThrough();
  const dst = new Writable({
    write(c, _e, cb) { ptChain.push(c.toString()); cb(); },
  });
  src.pipe(pt1).pipe(pt2).pipe(dst);
  src.push('hello ');
  src.push(new Uint8Array([119, 111, 114, 108, 100]));
  src.push(null);
  await new Promise((res) => dst.on('finish', res));
  console.log('pt-chain', ptChain.join(''));

  // 13. Throwing prefinish listener on PassThrough routes to error/close/end-cb (does not escape end())
  const pfLog = [];
  const ptThrow = new PassThrough();
  ptThrow.on('prefinish', () => { pfLog.push('prefinish'); throw new Error('pf-boom'); });
  ptThrow.on('error', (e) => pfLog.push('err:' + e.message));
  const pfClosed = new Promise((res) => ptThrow.on('close', () => { pfLog.push('close'); res(); }));
  try {
    ptThrow.end('hi', (e) => pfLog.push('endcb:' + (e && e.message)));
    pfLog.push('end-returned');
  } catch (e) {
    pfLog.push('threw:' + e.message);
  }
  await pfClosed;
  console.log('pt-prefinish-throw', pfLog.join(','));

  // 14. Duplex auto-destroys on finish when ReadableState.prototype.readable === false
  const protoFinLog = [];
  const dProtoFin = new Duplex({ read() {}, write(_c, _e, cb) { cb(); } });
  const protoFinClosed = new Promise((res) => dProtoFin.on('close', () => { protoFinLog.push('close'); res(); }));
  dProtoFin.on('finish', () => {
    protoFinLog.push('finish');
    Readable.ReadableState.prototype.readable = false;
  });
  try {
    dProtoFin.end('x');
    await protoFinClosed;
  } finally {
    delete Readable.ReadableState.prototype.readable;
  }
  console.log('duplex-proto-readable-false', protoFinLog.join(','), dProtoFin.destroyed);

  // 15. Throwing destroy callback on default _destroy is swallowed (matches Node 24.22.1)
  const ptDestThrow = new PassThrough();
  let destThrowSeen = 'swallowed';
  try {
    ptDestThrow.destroy(null, () => { throw new Error('cb-throw'); });
  } catch (e) {
    destThrowSeen = 'propagated:' + e.message;
  }
  console.log('pt-destroy-cb-throw', destThrowSeen, ptDestThrow.destroyed);
}

run().catch((e) => { console.error(e); process.exitCode = 1; });
