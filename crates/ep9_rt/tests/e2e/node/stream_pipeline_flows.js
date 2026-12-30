'use strict';

const Stream = require('node:stream');
const { Readable, Writable, PassThrough, pipeline } = Stream;
const sp = require('node:stream/promises');

(async () => {
  // 1. Async generator source -> async generator transform -> Writable (pumpToNode + backpressure)
  const out1 = [];
  await sp.pipeline(
    async function* ({ signal }) {
      console.log('src-sig:', signal instanceof AbortSignal, signal.aborted);
      yield 'a';
      yield 'b';
      yield 'c';
    },
    async function* (src, { signal }) {
      console.log('tr-sig:', signal instanceof AbortSignal, signal.aborted);
      for await (const c of src) yield c + c;
    },
    new Writable({
      objectMode: true,
      highWaterMark: 1,
      write(c, _e, cb) {
        out1.push(c);
        setImmediate(cb);
      },
    }),
  );
  console.log('gen-pipe:', out1.join(','));

  // 2. Function destination returning Promise (value passed to promises.pipeline & callback pipeline)
  const valP = await sp.pipeline(
    async function* () { yield 'h'; yield 'i'; },
    async function (src) {
      let s = '';
      for await (const c of src) s += c;
      return s.toUpperCase();
    },
  );
  console.log('fn-dest-promise:', valP);

  await new Promise((res, rej) => {
    const ret = pipeline(
      Readable.from(['x', 'y']),
      async function (src) {
        let s = '';
        for await (const c of src) s += c;
        return s + '!';
      },
      (err, val) => {
        console.log('fn-dest-cb:', err, val, ret instanceof PassThrough);
        err ? rej(err) : res();
      },
    );
  });

  // 3. Promises/A+ single-read `then` getter on destination return value
  let thenReads = 0;
  const onceThenable = {
    get then() {
      thenReads++;
      if (thenReads > 1) throw new Error('read then twice');
      return (onFul) => onFul('once-val');
    },
  };
  const vOnce = await sp.pipeline(
    Readable.from(['1']),
    () => onceThenable,
  );
  console.log('once-then:', thenReads, vOnce);

  // 4. Function destination returning AsyncIterable
  const retIter = await new Promise((res, rej) => {
    const chunks = [];
    const pt = pipeline(
      Readable.from([1, 2, 3]),
      async function* (src) {
        for await (const n of src) yield n * 10;
      },
      (err) => {
        if (err) rej(err);
        else res(chunks.join(','));
      },
    );
    pt.on('data', (c) => chunks.push(c));
  });
  console.log('fn-dest-iter:', retIter);

  // 5. Legacy non-iterable Node stream -> triggers lazy strict-TS `lib/stream_from.ts` (`fromReadable`)!
  const legacy = new Stream();
  legacy.readable = true;
  const legOut = [];
  const pLeg = sp.pipeline(
    legacy,
    async function* (src) {
      for await (const c of src) yield `[${c}]`;
    },
    new Writable({ objectMode: true, write(c, _e, cb) { legOut.push(c); cb(); } }),
  );
  legacy.emit('data', 'L1');
  legacy.emit('data', 'L2');
  legacy.emit('end');
  await pLeg;
  console.log('legacy-fromReadable:', legOut.join(','));

  // 6. pumpToNode error during backpressure triggers AsyncIteratorClose on source iterable!
  let closedSrc = false;
  const closableIter = {
    async *[Symbol.asyncIterator]() {
      try {
        yield 'c1';
        yield 'c2';
        yield 'c3';
      } finally {
        closedSrc = true;
      }
    },
  };
  let wCount = 0;
  const failW = new Writable({
    objectMode: true,
    highWaterMark: 1,
    write(_c, _e, cb) {
      wCount++;
      if (wCount === 1) setImmediate(() => cb(new Error('write-fail')));
      else cb();
    },
  });
  try {
    await sp.pipeline(closableIter, failW);
  } catch (e) {
    console.log('ptn-close-on-err:', e.message, 'closedSrc:', closedSrc);
  }

  // 7. Duck-typed Web WritableStream & TransformStream (`pumpToWeb` normal + abort)
  const webLog = [];
  const duckWebW = {
    getWriter() {
      return {
        ready: Promise.resolve(),
        write(c) { webLog.push('w:' + c); return Promise.resolve(); },
        close() { webLog.push('close'); return Promise.resolve(); },
        abort(e) { webLog.push('abort:' + e.message); return Promise.resolve(); },
      };
    },
    abort() {},
  };
  await sp.pipeline(Readable.from(['a', 'b']), duckWebW);
  console.log('web-ok:', webLog.join(','));

  webLog.length = 0;
  const duckWebTS = {
    readable: Readable.from(['ts1']),
    writable: duckWebW,
  };
  const tsGot = [];
  await sp.pipeline(
    async function* () { yield 'in1'; },
    duckWebTS,
    new Writable({ objectMode: true, write(c, _e, cb) { tsGot.push(c); cb(); } }),
  );
  console.log('web-ts:', webLog.join(','), 'got:', tsGot.join(','));

  webLog.length = 0;
  try {
    await sp.pipeline(
      async function* () { yield 'ok'; throw new Error('web-src-boom'); },
      duckWebW,
    );
  } catch (e) {
    console.log('web-abort:', e.message, 'log:', webLog.join(','));
  }

  // 8. Invalid return values from source / transform / destination functions
  for (const [label, fn] of [
    ['bad-src', () => sp.pipeline(() => 123, new PassThrough())],
    ['bad-tr', () => sp.pipeline(Readable.from([1]), () => [1], new PassThrough())],
    ['bad-dst', () => sp.pipeline(Readable.from([1]), () => 42)],
  ]) {
    try { await fn(); } catch (e) { console.log(label, e.name, e.code); }
  }

  // 9. AbortController.prototype.abort hook observed when user patches it (no unsound elision!)
  let abortHookHits = 0;
  const origAbort = AbortController.prototype.abort;
  AbortController.prototype.abort = function (...a) {
    abortHookHits++;
    return origAbort.apply(this, a);
  };
  try {
    await sp.pipeline(
      Readable.from(['p']),
      new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } }),
    );
    console.log('abort-hook-hits:', abortHookHits);
  } finally {
    AbortController.prototype.abort = origAbort;
  }

  // 10. Mutating a caller-owned stage array in `newListener` passes a usable AbortSignal.
  {
    const srcMut = Readable.from(['mut']);
    let gotSig = false;
    const arr = [srcMut, new Writable({ write(_c, _e, cb) { cb(); } })];
    srcMut.once('newListener', () => {
      arr[1] = async function (iter, { signal }) {
        gotSig = signal instanceof AbortSignal && typeof signal.throwIfAborted === 'function';
        signal.throwIfAborted();
        let s = '';
        for await (const c of iter) s += c;
        return s;
      };
    });
    const valMut = await new Promise((res, rej) => {
      pipeline(arr, (err, val) => (err ? rej(err) : res(val)));
    });
    console.log('mutated-stage:', valMut, gotSig);
  }

  // 11. Patching AbortController.prototype.abort mid-pipeline is still observed on finish.
  {
    let midHits = 0;
    try {
      await new Promise((res, rej) => {
        pipeline(
          Readable.from(['m']),
          new Writable({
            write(_c, _e, cb) {
              AbortController.prototype.abort = function (...a) {
                midHits++;
                return origAbort.apply(this, a);
              };
              cb();
            },
          }),
          (err) => (err ? rej(err) : res()),
        );
      });
    } finally {
      AbortController.prototype.abort = origAbort;
    }
    console.log('mid-patch-abort:', midHits);
  }

  // 12. Readable.from close reads `iterator.throw` once even when `return()` exists.
  {
    let throwReads = 0, retReads = 0, retCalls = 0;
    const r = Readable.from({
      [Symbol.iterator]() {
        return {
          next() { return { value: undefined, done: true }; },
          get throw() {
            throwReads++;
            if (throwReads > 1) throw new Error('read throw twice');
            return undefined;
          },
          get return() {
            retReads++;
            return () => { retCalls++; return { value: undefined, done: true }; };
          },
        };
      },
    });
    await sp.pipeline(r, new Writable({ write(_c, _e, cb) { cb(); } }));
    console.log('from-close-once:', throwReads, retReads, retCalls);
  }

  // 13. finished() one-shot `newListener` replacing `stream.on` applies to later registrations.
  {
    const r = new Readable({ read() {} });
    const seen = [];
    const origOn = Readable.prototype.on;
    r.once('newListener', (ev) => {
      if (ev === 'end') {
        r.on = function (name, fn) {
          seen.push(name);
          return origOn.call(this, name, fn);
        };
      }
    });
    const cleanup = Stream.finished(r, () => {});
    cleanup();
    console.log('eos-on-override:', seen.join(','));
  }

  // 14. Destination `newListener` clearing `src.pipe` reclassifies `src` as AsyncIterable.
  {
    const src = Readable.from(['p1', 'p2']);
    const got = [];
    const dst = new Writable({ objectMode: true, write(c, _e, cb) { got.push(c); cb(); } });
    dst.once('newListener', () => { src.pipe = undefined; });
    await sp.pipeline(src, dst);
    console.log('clear-pipe-reclassify:', got.join(','));
  }

  // 15. Source `newListener` truncating caller-owned stage array stops the loop cleanly.
  {
    const src = Readable.from(['t1']);
    const got = [];
    const dst = new Writable({ objectMode: true, write(c, _e, cb) { got.push(c); cb(); } });
    const arr = [src, dst, undefined];
    src.once('newListener', () => { arr.length = 2; });
    await new Promise((res, rej) => {
      pipeline(arr, (err) => (err ? rej(err) : res()));
    });
    console.log('trunc-stage-array:', got.join(','));
  }

  // 16. Forwarding Proxy whose `getPrototypeOf` trap throws completes `finished()` cleanly.
  {
    const realR = new Readable({ read() {} });
    const pR = new Proxy(realR, {
      get(target, prop) {
        const v = Reflect.get(target, prop, target);
        return typeof v === 'function' ? v.bind(target) : v;
      },
      getPrototypeOf() { throw new Error('proto-trap-boom'); },
    });
    await new Promise((res, rej) => {
      Stream.finished(pR, (err) => (err ? rej(err) : res()));
      realR.push(null);
      realR.resume();
    });
    console.log('eos-proxy-proto-trap: ok');
  }

  // 17. `finished()` reads `options.error` after `end`/`finish` and `options.signal` after `close`.
  {
    const r = new Readable({ read() {} });
    const ac = new AbortController();
    const opts = { error: true };
    let errAdded = false;
    r.on('newListener', (ev) => {
      if (ev === 'finish') opts.error = false;
      if (ev === 'close') opts.signal = ac.signal;
      if (ev === 'error') errAdded = true;
    });
    let gotErr;
    const p = new Promise((res) => {
      Stream.finished(r, opts, (err) => { gotErr = err; res(); });
    });
    ac.abort();
    await p;
    console.log('eos-late-opts:', errAdded, gotErr && gotErr.code);
  }

  // 18. Destination removing its Node shim during error-listener setup reclassifies as Web.
  {
    const webChunks = [];
    const dst = {
      write() {},
      on(ev) {
        if (ev === 'error') {
          delete dst.write;
          delete dst.on;
        }
        return dst;
      },
      getWriter() {
        return {
          ready: Promise.resolve(),
          write(c) { webChunks.push(c); return Promise.resolve(); },
          close() { return Promise.resolve(); },
          abort() { return Promise.resolve(); },
        };
      },
      abort() {},
    };
    await sp.pipeline(Readable.from(['w1', 'w2']), dst, { end: false });
    console.log('reclassify-web-dst:', webChunks.join(','));
  }

  // 19. Patching `AbortSignal.prototype.aborted` during `pipe` triggers teardown.
  {
    const origDesc = Object.getOwnPropertyDescriptor(AbortSignal.prototype, 'aborted');
    const src = new Readable({ read() {} });
    const dst = new Writable({ write(_c, _e, cb) { cb(); } });
    dst.on('pipe', () => {
      Object.defineProperty(AbortSignal.prototype, 'aborted', {
        configurable: true,
        get() { return true; },
      });
    });
    let err;
    try {
      await new Promise((res) => {
        pipeline(src, dst, (e) => { err = e; res(); });
      });
    } finally {
      Object.defineProperty(AbortSignal.prototype, 'aborted', origDesc);
    }
    console.log('pipe-aborted-patch:', err && err.name, src.destroyed, dst.destroyed);
  }

  // 20. Legacy writable setting `aborted = false` during `close` registration receives `aborted`.
  {
    const leg = new Stream();
    leg.writable = true;
    leg.write = () => {};
    leg.on('newListener', (ev) => {
      if (ev === 'close') leg.aborted = false;
    });
    let errCode;
    const p = new Promise((res) => {
      Stream.finished(leg, (err) => { errCode = err && err.code; res(); });
    });
    leg.emit('aborted');
    await p;
    console.log('legacy-late-aborted:', errCode);
  }

  // 21. Restoring `Readable.prototype` after request-listener registration still cleans up `request`.
  {
    Readable.prototype.setHeader = () => {};
    Readable.prototype.abort = () => {};
    const r = Readable.from(['x']);
    const cleanup = Stream.finished(r, () => {});
    delete Readable.prototype.setHeader;
    delete Readable.prototype.abort;
    cleanup();
    console.log('cleanup-after-restore:', r.listenerCount('request'), r.listenerCount('complete'));
  }

  // 22. Post-`pipe` readable transition still attaches `lastStreamCleanup` under `{ end: false }`.
  {
    const dst = new PassThrough({ write(_c, _e, cb) { cb(); } });
    dst.readable = false;
    dst.on('pipe', () => { dst.readable = true; });
    await sp.pipeline(Readable.from(['a']), dst, { end: false });
    console.log('post-pipe-readable-clean:', dst.listenerCount('end'), dst.listenerCount('finish'));
  }

  // 23. Late throwing `AbortController.prototype.signal` getter during `pipe` is not invoked.
  {
    const origSigDesc = Object.getOwnPropertyDescriptor(AbortController.prototype, 'signal');
    let sigHits = 0;
    const out = [];
    const dst = new Writable({ objectMode: true, write(c, _e, cb) { out.push(c); cb(); } });
    dst.on('pipe', () => {
      Object.defineProperty(AbortController.prototype, 'signal', {
        configurable: true,
        get() { sigHits++; throw new Error('late-signal-boom'); },
      });
    });
    try {
      await sp.pipeline(Readable.from(['s1', 's2']), dst);
    } finally {
      Object.defineProperty(AbortController.prototype, 'signal', origSigDesc);
    }
    console.log('late-signal-getter:', out.join(','), sigHits);
  }

  // 24. Plain Writable marked readable by `newListener` during `eos` still cleans up under `{ end: false }`.
  {
    const dst = new Writable({ objectMode: true, write(_c, _e, cb) { cb(); } });
    let armed = false;
    dst.on('pipe', () => { armed = true; });
    dst.on('newListener', (ev) => {
      if (armed && ev === 'end') {
        dst._readableState = { readable: true };
        dst.readable = true;
      }
    });
    await sp.pipeline(Readable.from(['a']), dst, { end: false });
    console.log('late-readable-eos-clean:', dst.listenerCount('end'), dst.listenerCount('finish'));
  }

  // 25. Reentrant `process.emitWarning` installing an own `on` getter routes later `finished()` calls through it.
  {
    const origEmitWarn = process.emitWarning;
    const r = new Readable({ read() {} });
    r.setMaxListeners(1);
    r.on('end', () => {});
    const seen = [];
    const origOn = Readable.prototype.on;
    process.emitWarning = () => {
      Object.defineProperty(r, 'on', {
        configurable: true,
        get() {
          return function (ev, fn) {
            seen.push(ev);
            return origOn.call(this, ev, fn);
          };
        },
      });
    };
    let cleanup;
    try {
      cleanup = Stream.finished(r, () => {});
    } finally {
      process.emitWarning = origEmitWarn;
    }
    cleanup();
    console.log('warn-on-getter:', seen.join(','));
  }

  // 26. Ended source destroyed with error (`autoDestroy: false`) does not finalize destination.
  {
    const src = new Readable({ autoDestroy: false, read() {} });
    src.push(null);
    src.resume();
    await new Promise((r) => src.once('end', r));
    src.on('error', () => {});
    src.destroy(new Error('src-err'));
    let finalized = false;
    const dst = new Writable({
      write(_c, _e, cb) { cb(); },
      final(cb) { finalized = true; cb(); },
    });
    let msg;
    try { await sp.pipeline(src, dst); } catch (e) { msg = e.message; }
    console.log('errored-ended-src:', msg, finalized);
  }

  // 27. `signal?.aborted || outerSignal?.aborted` short-circuits when internal signal is aborted.
  {
    let outerReads = 0;
    const fakeOuter = {
      get aborted() {
        outerReads++;
        if (outerReads > 1) throw new Error('outer-aborted-2nd');
        return false;
      },
      addEventListener() {},
      removeEventListener() {},
    };
    const dst = new Writable({ write(_c, _e, cb) { cb(); } });
    let name;
    try {
      await sp.pipeline(
        async function* ({ signal }) {
          Object.defineProperty(signal, 'aborted', { value: true });
          yield 'x';
        },
        dst,
        { signal: fakeOuter },
      );
    } catch (e) { name = e.name; }
    console.log('short-circuit-outer-aborted:', name, outerReads, dst.destroyed);
  }

  // 28. Final PassThrough flipping `readable = true` during `close` registration runs cleanup.
  {
    const pt = new PassThrough({ write(_c, _e, cb) { cb(); } });
    pt.readable = false;
    pt.once('newListener', (ev) => { if (ev === 'close') pt.readable = true; });
    await sp.pipeline(Readable.from(['a']), pt);
    console.log('destroyer-late-readable-clean:', pt.listenerCount('error'), pt.listenerCount('close'));
  }

  // 29. Reentrant teardown in `pipe` preserves materialized signal for final abort check.
  {
    const origAbort = AbortController.prototype.abort;
    let outerReads = 0;
    const fakeOuter = {
      get aborted() {
        outerReads++;
        if (outerReads > 1) throw new Error('outer-2nd');
        return false;
      },
      addEventListener() {},
      removeEventListener() {},
    };
    const src = new Readable({ read() {} });
    const dst = new Writable({ write(_c, _e, cb) { cb(); } });
    dst.on('pipe', () => {
      AbortController.prototype.abort = function (...a) { return origAbort.apply(this, a); };
      src.emit('error', new Error('reent-src'));
    });
    let msg;
    try {
      await sp.pipeline(src, dst, { signal: fakeOuter });
    } catch (e) {
      msg = e.message;
    } finally {
      AbortController.prototype.abort = origAbort;
    }
    console.log('reent-mat-sig:', msg, outerReads);
  }

  // 30. Ended source with `errorEmitted` (and `errored === null`) still finalizes destination.
  {
    const src = new Readable({ autoDestroy: false, read() {} });
    src.push(null);
    src.resume();
    await new Promise((r) => src.once('end', r));
    const dst = new Writable({ write(_c, _e, cb) { cb(); } });
    dst.on('pipe', () => { src._readableState.errorEmitted = true; });
    await sp.pipeline(src, dst);
    console.log('erremit-null-errored:', dst.writableFinished);
  }

  // 31. `finished()` reads `stream.readable` on `finish` before checking monitored-side flag.
  {
    const pt = new PassThrough();
    let msg;
    const p = new Promise((res) => {
      Stream.finished(pt, (e) => { msg = e && e.message; res(); });
    });
    Object.defineProperty(pt, 'readable', {
      configurable: true,
      get() { pt.destroy(new Error('readable-getter-boom')); return true; },
    });
    pt.end();
    await p;
    console.log('eos-finish-readable-getter:', msg);
  }

  // 32. `finished()` + `destroy()` inside `prefinish` with `emitClose: false` completes cleanly.
  {
    const w = new Writable({ emitClose: false, write(_c, _e, cb) { cb(); } });
    let got = 'pending';
    w.on('prefinish', () => {
      Stream.finished(w, (err) => { got = err ? 'err:' + err.code : 'ok'; });
      w.destroy();
    });
    w.end();
    await new Promise((r) => setTimeout(r, 15));
    console.log('eos-prefinish-destroy:', got);
  }

  // 33. Late abort-controller materialization after sync pipe error does not replay `ac.abort()`.
  {
    const origAbort = AbortController.prototype.abort;
    const r = new Readable({ read() {} });
    const w = new Writable({ write(_c, _e, cb) { cb(); } });
    let syncAbortHits = 0;
    let syncErr = 'none';
    let cbErr = 'pending';
    w.on('pipe', () => {
      r.emit('error', new Error('sync-pipe-boom'));
      AbortController.prototype.abort = () => {
        syncAbortHits++;
        throw new Error('hook-abort');
      };
    });
    const done = new Promise((res) => {
      try {
        pipeline(r, w, (err) => { cbErr = err ? err.message : 'ok'; res(); });
      } catch (e) {
        syncErr = e.message;
        res();
      } finally {
        AbortController.prototype.abort = origAbort;
      }
    });
    await done;
    console.log('late-mat-no-replay:', syncErr, syncAbortHits, cbErr);
  }

  // 34. Inherited `Object.prototype.signal` aborts pipeline even on plain destinations.
  {
    const ac = new AbortController();
    ac.abort(new Error('proto-sig'));
    Object.defineProperty(Object.prototype, 'signal', {
      value: ac.signal,
      configurable: true,
      writable: true,
    });
    let r;
    try {
      await sp.pipeline(['a'], new Writable({ write(_c, _e, cb) { cb(); } }));
      r = 'ok';
    } catch (e) {
      r = e.name + ':' + e.code;
    } finally {
      delete Object.prototype.signal;
    }
    console.log('proto-signal-pipeline:', r);
  }

  // 35. Mutating `Event[Symbol.hasInstance]` after warmed `pipeline()` invalidates AC elision.
  {
    new AbortController().abort();
    await sp.pipeline(Readable.from(['w']), new Writable({ write(_c, _e, cb) { cb(); } }));
    let hits = 0;
    const origDesc = Object.getOwnPropertyDescriptor(Event, Symbol.hasInstance);
    Object.defineProperty(Event, Symbol.hasInstance, {
      configurable: true,
      value() { hits++; return true; },
    });
    try {
      await sp.pipeline(Readable.from(['x']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      if (origDesc) Object.defineProperty(Event, Symbol.hasInstance, origDesc);
      else delete Event[Symbol.hasInstance];
    }
    console.log('event-hasinstance-after-warm:', hits);
  }

  // 36. Mutating `AbortSignal[kIsEventTarget]` or `AbortSignal`'s prototype after warmed `pipeline()`.
  {
    const kET = Symbol.for('nodejs.event_target');
    let etHits = 0;
    Object.defineProperty(AbortSignal, kET, {
      configurable: true,
      get() { etHits++; return true; },
    });
    try {
      await sp.pipeline(Readable.from(['y']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      delete AbortSignal[kET];
    }
    const origProto = Object.getPrototypeOf(AbortSignal);
    let protoErr = 'ok';
    Object.setPrototypeOf(AbortSignal, Function.prototype);
    try {
      await sp.pipeline(Readable.from(['z']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } catch (e) {
      protoErr = e.name;
    } finally {
      Object.setPrototypeOf(AbortSignal, origProto);
    }
    console.log('abortsignal-ctor-after-warm:', etHits, protoErr);
  }

  // 37. `ReadableState.prototype.readable` accessor returning `false` completes `finished(r)`.
  {
    let hits = 0;
    Object.defineProperty(Readable.ReadableState.prototype, 'readable', {
      configurable: true,
      get() { hits++; return false; },
    });
    let got = 'pending';
    try {
      const r = new Readable({ emitClose: false, read() {} });
      await new Promise((res) => {
        Stream.finished(r, (err) => { got = err ? 'err:' + err.code : 'ok'; res(); });
      });
    } finally {
      delete Readable.ReadableState.prototype.readable;
    }
    console.log('rstate-proto-readable-getter:', got, hits);
  }

  // 38. `AbortSignal.prototype[kDependantSignals]` getter after warmed `pipeline()`.
  {
    const s0 = new AbortController().signal;
    AbortSignal.any([s0]);
    const kDep = Object.getOwnPropertySymbols(s0).find((x) => String(x).includes('Dependant'));
    await sp.pipeline(Readable.from(['w2']), new Writable({ write(_c, _e, cb) { cb(); } }));
    let depHits = 0;
    Object.defineProperty(AbortSignal.prototype, kDep, {
      configurable: true,
      get() { depHits++; return undefined; },
    });
    try {
      await sp.pipeline(Readable.from(['d']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      delete AbortSignal.prototype[kDep];
    }
    console.log('abortsignal-dependants-after-warm:', depHits);
  }

  // 39. `Event.prototype[kTarget]` setter after warmed `pipeline()` invalidates AC elision.
  {
    const e0 = new Event('x');
    const kTarget = Object.getOwnPropertySymbols(e0).find((x) => String(x).includes('kTarget'));
    await sp.pipeline(Readable.from(['w3']), new Writable({ write(_c, _e, cb) { cb(); } }));
    let evSetHits = 0;
    Object.defineProperty(Event.prototype, kTarget, {
      configurable: true,
      get() { return undefined; },
      set() { evSetHits++; },
    });
    try {
      await sp.pipeline(Readable.from(['e']), new Writable({ write(_c, _e, cb) { cb(); } }));
    } finally {
      delete Event.prototype[kTarget];
    }
    console.log('event-proto-ktarget-after-warm:', evSetHits);
  }
})();
