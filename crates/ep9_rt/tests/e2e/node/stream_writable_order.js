// Property read order (Proxy options), error codes/messages, prototype setters, and sync/async
// onwrite semantics (including objectMode vs byte mode needTick behavior).
'use strict';

const Stream = require('node:stream');
const { Writable, finished, addAbortSignal, getDefaultHighWaterMark, setDefaultHighWaterMark } = Stream;
const { WritableState } = Writable;
const { ReadableState } = Stream.Readable;

const tried = (f) => {
  try { return `ok:${String(f())}`; } catch (e) { return `${e.name}:${e.code || ''}:${e.message.split('\n')[0]}`; }
};

function traceProxy(base) {
  const reads = [];
  const p = new Proxy(base, {
    get(t, k, r) {
      reads.push(String(k));
      return Reflect.get(t, k, r);
    },
  });
  return [p, reads];
}

// 1. Options read order in Writable, WritableState, ReadableState
{
  const [p, reads] = traceProxy({ highWaterMark: 1024 });
  new Writable(p);
  console.log('writable-opts', reads.join(','));
}
{
  const [p, reads] = traceProxy({ highWaterMark: 1024 });
  new WritableState(p, {}, true);
  console.log('wstate-duplex-opts', reads.join(','));
}
{
  const [p, reads] = traceProxy({});
  new WritableState(p, {}, true);
  console.log('wstate-duplex-empty', reads.join(','));
}
{
  const [p, reads] = traceProxy({});
  new ReadableState(p, {}, true);
  console.log('rstate-duplex-empty', reads.join(','));
}

// 2. Options read order in eos (finished)
{
  const w = new Writable({ write(_c, _e, cb) { cb(); } });
  const [p, reads] = traceProxy({});
  const off = finished(w, p, () => {});
  off();
  console.log('eos-opts', reads.join(','));
}

// 3. Error codes and messages
{
  const w = new Writable({ write(_c, _e, cb) { cb(); } });
  console.log('null-write', tried(() => w.write(null)));
  console.log('bad-chunk', tried(() => w.write(123)));
  console.log('bad-enc-str', tried(() => w.write('hi', 'not-an-enc')));
  console.log('bad-enc-buf', tried(() => w.write('hi', 'buffer')));
  console.log('bad-enc-sym', tried(() => w.setDefaultEncoding(Symbol('s'))));
  console.log('bad-hwm-neg', tried(() => new Writable({ highWaterMark: -1 })));
  console.log('bad-hwm-float', tried(() => new Writable({ highWaterMark: 1.5 })));
  console.log('bad-hwm-str', tried(() => new Writable({ highWaterMark: '8' })));
  console.log('bad-default-hwm', tried(() => setDefaultHighWaterMark(false, -1)));
  console.log('add-abort-null', tried(() => addAbortSignal(null, w)));
  console.log('add-abort-num', tried(() => addAbortSignal(1, w)));
  console.log('add-abort-stream', tried(() => addAbortSignal({ aborted: false }, {})));
  console.log('eos-bad-opts', tried(() => finished(w, 123, () => {})));
  console.log('eos-bad-cb', tried(() => finished(w, {}, 123)));
  console.log('eos-bad-stream', tried(() => finished({}, () => {})));
  console.log('eos-bad-sig', tried(() => finished(w, { signal: {} }, () => {})));
  console.log('not-impl', tried(() => new Writable().write('x')));
}

// 4. Prototype setter on WritableState.prototype must run during new WritableState()
{
  let setHits = 0;
  Object.defineProperty(Object.prototype, '__ep9_unused', { value: 1, configurable: true });
  delete Object.prototype.__ep9_unused;

  const origDesc = Object.getOwnPropertyDescriptor(WritableState.prototype, 'corked');
  Object.defineProperty(WritableState.prototype, 'corked', {
    configurable: true,
    get() { return this._corked; },
    set(v) { setHits++; this._corked = v; },
  });
  const w = new Writable({ write(_c, _e, cb) { cb(); } });
  console.log('proto-setter', setHits, w.writableCorked);
  if (origDesc) Object.defineProperty(WritableState.prototype, 'corked', origDesc);
  else delete WritableState.prototype.corked;
}

// 5. Sync onwrite pendingcb behavior (byte mode vs objectMode)
{
  const wb = new Writable({ write(_c, _e, cb) { cb(); } });
  wb.write('a');
  console.log('byte-sync-pendingcb', wb._writableState.pendingcb);

  const wo = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
  wo.write('a');
  console.log('obj-sync-pendingcb', wo._writableState.pendingcb);
}

// 6. getDefaultHighWaterMark / setDefaultHighWaterMark roundtrip
{
  const origB = getDefaultHighWaterMark(false);
  const origO = getDefaultHighWaterMark(true);
  setDefaultHighWaterMark(false, 4096);
  setDefaultHighWaterMark(true, 32);
  console.log('hwm-updated', getDefaultHighWaterMark(false), getDefaultHighWaterMark(true));
  const w1 = new Writable({ write(_c, _e, cb) { cb(); } });
  const w2 = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
  console.log('hwm-applied', w1.writableHighWaterMark, w2.writableHighWaterMark);
  setDefaultHighWaterMark(false, origB);
  setDefaultHighWaterMark(true, origO);
}

// 7. write-after-end, double-callback, cork/uncork, errorBuffer on destroy
{
  const events = [];
  const w = new Writable({
    write(chunk, _enc, cb) {
      events.push(`w:${chunk.toString()}`);
      cb();
      cb();
    },
  });
  w.on('error', (e) => events.push(`err:${e.code}`));
  w.write('one');

  const w2 = new Writable({
    write(_c, _e, _cb) { /* never finishes */ },
  });
  w2.on('error', (e) => events.push(`w2err:${e.code}`));
  w2.write('first', () => events.push('first-cb'));
  w2.write('queued', (e) => events.push(`q-cb:${e && e.code}`));
  w2.destroy();

  setImmediate(() => {
    console.log('lifecycle', events.join('|'));
  });
}

// 8. Re-entrant Buffer.length getter during write(), throwing _writev on single-chunk uncork,
//    eos short-circuit before reading pipe, double-read options getters, and ReadableState 3-read encoding.
{
  const reLog = [];
  const wr = new Writable({
    write(chunk, _e, cb) {
      reLog.push('start:' + chunk.toString());
      setImmediate(() => {
        reLog.push('end:' + chunk.toString());
        cb();
      });
    },
  });
  const b = Buffer.from('outer');
  let fired = false;
  Object.defineProperty(b, 'length', {
    get() {
      if (!fired) {
        fired = true;
        reLog.push('reenter');
        wr.write(Buffer.from('inner'), (e) => reLog.push('cb-inner:' + e));
      }
      return 5;
    },
  });
  wr.write(b, (e) => reLog.push('cb-outer:' + e));
  wr.end(() => console.log('reentrant-len', reLog.join('|')));

  // Single-chunk cork/uncork must not touch _writev
  const wc = new Writable({ write(_c, _e, cb) { cb(); } });
  Object.defineProperty(wc, '_writev', { get() { throw new Error('boom-writev'); } });
  wc.cork();
  wc.write('one');
  wc.uncork();
  console.log('single-uncork-ok', wc.writableLength);

  // eos checks willEmitClose before side classification
  let pipeReads = 0;
  const we = new Writable({ autoDestroy: false, write(_c, _e, cb) { cb(); } });
  Object.defineProperty(we, 'pipe', {
    get() {
      if (++pipeReads > 1) throw new Error('boom-pipe');
      return Writable.prototype.pipe;
    },
  });
  finished(we, { readable: false, writable: true }, (e) => {
    console.log('eos-short-circuit', e || 'ok', pipeReads);
  });
  we.end();

  // Writable option getter read twice (guard + install)
  let wReads = 0;
  const wg = new Writable({
    get write() {
      wReads++;
      return wReads === 1
        ? function probe(_c, _e, cb) { console.log('opt-write-wrong'); cb(); }
        : function real(_c, _e, cb) { console.log('opt-write-real'); cb(); };
    },
  });
  wg.write('z');

  // ReadableState options.encoding read three times (guard + decoder + state.encoding)
  const encSeq = ['utf8', 'latin1', 'ascii'];
  let encIdx = 0;
  const re = new Stream.Readable({
    get encoding() { return encSeq[encIdx++]; },
    read() { this.push(Buffer.from([0xe9])); this.push(null); },
  });
  let gotEnc = '';
  re.on('data', (c) => { gotEnc += c; });
  re.on('end', () => console.log('rstate-enc-3reads', re.readableEncoding, gotEnc.charCodeAt(0)));

  // Missing / primitive _writableState edge cases on Writable.prototype getters
  const gLen = Object.getOwnPropertyDescriptor(Writable.prototype, 'writableLength').get;
  const gHwm = Object.getOwnPropertyDescriptor(Writable.prototype, 'writableHighWaterMark').get;
  const gCork = Object.getOwnPropertyDescriptor(Writable.prototype, 'writableCorked').get;
  console.log(
    'missing-ws',
    gLen.call({ _writableState: null }),
    gLen.call({ _writableState: '' }),
    gHwm.call({ _writableState: undefined }),
    gCork.call({ _writableState: false }),
  );

  // Callback receivers for batched _writev callbacks (this === entry) and end() callbacks (this === array)
  const wv = new Writable({
    writev(_chunks, cb) { cb(); },
  });
  const cbThis = [];
  wv.cork();
  wv.write('aa', function() { cbThis.push('wv1:' + (this && this.encoding)); });
  wv.write('bb', function() { cbThis.push('wv2:' + (this && this.encoding)); });
  wv.end(function() {
    cbThis.push('end:' + Array.isArray(this));
    console.log('cb-receivers', cbThis.join('|'));
  });

  // 9. Audit regressions: stale bits across nextTick / Proxy getPrototypeOf / Buffer.isEncoding /
  //    _final getter / er.stack getter / buffered.push, subclass WritableState/ReadableState
  //    objectMode getter, Unicode setDefaultEncoding, and non-object Writable.prototype.
  {
    const origNT = process.nextTick;
    const wNt = new Writable({ write(_c, _e, cb) { cb(); } });
    process.nextTick = (fn, ...a) => { wNt.destroy(); return origNT(fn, ...a); };
    wNt.write('a', () => {});
    process.nextTick = origNT;
    console.log('nt-destroy-bits', wNt.destroyed);

    let proxyWrote = false;
    const wPrx = new Writable({ write(_c, _e, cb) { proxyWrote = true; cb(); } });
    wPrx.on('error', () => {});
    const pBuf = new Proxy(Buffer.from('a'), {
      getPrototypeOf(t) { wPrx.destroy(); return Reflect.getPrototypeOf(t); },
    });
    wPrx.write(pBuf);
    console.log('proxy-buf-bits', proxyWrote, wPrx.destroyed);

    const origIsEnc = Buffer.isEncoding;
    let encGot = '';
    const wEnc = new Writable({ write(c, _e, cb) { encGot = typeof c; cb(); } });
    Buffer.isEncoding = (e) => { wEnc._writableState.decodeStrings = false; return origIsEnc(e); };
    wEnc.write('hi', 'latin1');
    Buffer.isEncoding = origIsEnc;
    console.log('isenc-decode-bits', encGot);

    let finCalled = false;
    const wFin = new Writable({ write(_c, _e, cb) { cb(); } });
    Object.defineProperty(wFin, '_final', {
      get() { wFin.destroy(); return (cb) => { finCalled = true; cb(); }; },
    });
    wFin.end();
    console.log('final-destroy-bits', finCalled, wFin.destroyed);

    const wStack = new Writable({ autoDestroy: false, write(_c, _e, cb) { cb(stackErr); } });
    wStack.on('error', () => {});
    const stackErr = {};
    Object.defineProperty(stackErr, 'stack', { get() { wStack.cork(); return ''; } });
    wStack.write('a');
    console.log('stack-cork-bits', wStack.writableCorked);

    const wPush = new Writable({ write(_c, _e, cb) { cb(); } });
    wPush.cork();
    wPush._writableState.buffered = { push() { wPush.destroy(); } };
    const pushRet = wPush.write('a');
    console.log('push-destroy-bits', pushRet, wPush.destroyed);

    class SubWS extends WritableState { get objectMode() { return true; } }
    class SubRS extends ReadableState { get objectMode() { return true; } }
    console.log('sub-state-hwm', new SubWS({}).highWaterMark, new SubRS({}).highWaterMark);

    console.log('unicode-enc', tried(() => new Writable().setDefaultEncoding('Ü')));

    const savedProto = Writable.prototype;
    Writable.prototype = null;
    console.log('bad-proto-new', tried(() => new Writable()));
    Writable.prototype = savedProto;
  }

  // 10. Second-reader regressions: Array.prototype.push / [0] setter / own push / SubArr / max len,
  //     mid-constructor option prototype mutation order, and non-numeric afterWriteTickInfo.count.
  {
    const origPush = Array.prototype.push;
    let pushes = 0;
    const wp = new Writable({ write(_c, _e, cb) { setImmediate(cb); } });
    wp.cork();
    Array.prototype.push = function(...a) { pushes++; return origPush.apply(this, a); };
    wp.write('a');
    wp.end(() => {});
    const s = new Stream();
    s.on('x', () => {});
    const en = s.eventNames();
    Array.prototype.push = origPush;
    console.log('array-push-patched', pushes, en.join(','));

    let set0 = 0;
    Object.defineProperty(Array.prototype, '0', {
      configurable: true,
      set(v) {
        set0++;
        Object.defineProperty(this, '0', { value: v, writable: true, enumerable: true, configurable: true });
      },
      get() { return undefined; },
    });
    const w0 = new Writable({ write(_c, _e, cb) { setImmediate(cb); } });
    w0.cork();
    w0.write('a');
    w0.end(() => {});
    const en0 = s.eventNames();
    delete Array.prototype[0];
    console.log('array-proto-0', set0, en0.join(','));

    let ownCalled = 0;
    const wOwn = new Writable({ write(_c, _e, cb) { cb(); } });
    wOwn.cork();
    const ownArr = [];
    ownArr.push = function(...a) { ownCalled++; wOwn.destroy(); return origPush.apply(this, a); };
    wOwn._writableState.buffered = ownArr;
    const ownRet = wOwn.write('a');
    console.log('own-arr-push', ownCalled, ownRet, wOwn.destroyed);

    class SubArr extends Array {
      push(...a) { subPush++; return super.push(...a); }
    }
    let subPush = 0;
    const wSub = new Writable({ write(_c, _e, cb) { cb(); } });
    wSub.cork();
    wSub._writableState.buffered = new SubArr();
    wSub.write('a');
    wSub.uncork();
    const wFull = new Writable({ write(_c, _e, cb) { cb(); } });
    wFull.cork();
    wFull._writableState.buffered = new Array(0xffffffff);
    console.log('sub-and-full-arr', subPush, tried(() => wFull.write('a')));

    const mLog = [];
    new WritableState({
      get objectMode() {
        Object.defineProperty(Object.prototype, 'highWaterMark', {
          configurable: true,
          set(v) { mLog.push(`set-hwm:${v === Stream.getDefaultHighWaterMark(false)}:dec=${this.decodeStrings}`); },
          get() { return 0; },
        });
        return false;
      },
      get decodeStrings() { mLog.push('get-dec'); return true; },
    }, {}, false);
    delete Object.prototype.highWaterMark;
    const lateRo = tried(() => new WritableState({
      get defaultEncoding() {
        Object.defineProperty(Object.prototype, 'highWaterMark', {
          configurable: true, value: 1, writable: false,
        });
        return 'utf8';
      },
    }, {}, false).length);
    delete Object.prototype.highWaterMark;
    const rLog = [];
    new ReadableState({
      get objectMode() {
        Object.defineProperty(Object.prototype, 'buffer', {
          configurable: true,
          set() { rLog.push('set-buf'); },
          get() { return []; },
        });
        return false;
      },
      get emitClose() { rLog.push('get-emitClose'); return true; },
    }, {}, false);
    delete Object.prototype.buffer;
    console.log('mid-ctor-order', mLog.join(','), lateRo, rLog.join(','));

    const wTick = new Writable({ write(_c, _e, cb) { cb(); } });
    let tickCalls = 0;
    wTick.write('a', () => {
      tickCalls++;
      console.log('tick-count-str', tickCalls, wTick._writableState.pendingcb);
    });
    wTick._writableState.afterWriteTickInfo.count = '1';
  }

  // 11. Closing-review regressions: clearBuffer throwing entry getter leaves slot intact for destroy,
  //     writeOrBuffer re-reads state.length after JS in highWaterMark, and afterWriteTick fractional /
  //     { valueOf } count runs after 'drain'.
  {
    const wClr = new Writable({ write(_c, _e, cb) { cb(); } });
    let clrErr = null;
    wClr.cork();
    wClr.write('a', (e) => { clrErr = e ? e.code : 'ok'; });
    const entry = wClr._writableState.buffered[0];
    let firstChunkRead = true;
    Object.defineProperty(entry, 'chunk', {
      configurable: true,
      get() {
        if (firstChunkRead) { firstChunkRead = false; throw new Error('boom-chunk'); }
        return Buffer.from('a');
      },
    });
    const uncorkRes = tried(() => wClr.uncork());
    const slotIntact = wClr._writableState.buffered[0] === entry;
    wClr.destroy();
    console.log('clear-buf-throw', uncorkRes, slotIntact);

    let done1 = null;
    const wHwm1 = new Writable({ highWaterMark: 4, write(_c, _e, cb) { done1 = cb; } });
    Object.defineProperty(wHwm1._writableState, 'highWaterMark', {
      configurable: true,
      get() { if (done1) { const fn = done1; done1 = null; fn(); } return 1; },
    });
    const rHwm1 = wHwm1.write('1234');
    const ndHwm1 = wHwm1._writableState.needDrain;

    let done2 = null;
    const wHwm2 = new Writable({ highWaterMark: 4, write(_c, _e, cb) { done2 = cb; } });
    wHwm2._writableState.highWaterMark = {
      valueOf() { if (done2) { const fn = done2; done2 = null; fn(); } return 1; },
    };
    const rHwm2 = wHwm2.write('1234');
    const ndHwm2 = wHwm2._writableState.needDrain;
    console.log('hwm-reenter-drain', rHwm1, ndHwm1, rHwm2, ndHwm2);

    const wFrac = new Writable({ write(_c, _e, cb) { cb(); } });
    let fracCalls = 0;
    wFrac.write('a', () => { fracCalls++; });
    wFrac._writableState.afterWriteTickInfo.count = 0.5;

    const tickOrd = [];
    const wOrd = new Writable({ highWaterMark: 1, write(_c, _e, cb) { cb(); } });
    wOrd.on('drain', () => tickOrd.push('drain'));
    wOrd.cork();
    wOrd.write('ab', () => tickOrd.push('cb'));
    wOrd.uncork();
    wOrd._writableState.afterWriteTickInfo.count = {
      valueOf() { tickOrd.push('valueOf'); return 1; },
    };

    setImmediate(() => {
      console.log('tick-count-frac-order', fracCalls, tickOrd.join(','), clrErr);
    });
  }
}
