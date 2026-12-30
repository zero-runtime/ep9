'use strict';

const tp = require('node:timers/promises');
const vm = require('node:vm');
const { Worker, isMainThread, parentPort } = require('node:worker_threads');

if (!isMainThread) {
  (async () => {
    const a = await tp.setImmediate('w-si');
    const b = await tp.setTimeout(1, 'w-st');
    let c;
    for await (const x of tp.setInterval(1, 'w-iv')) {
      c = x;
      break;
    }
    parentPort.postMessage(`${a},${b},${c}`);
  })();
} else {
  (async () => {
    // 1. Validation errors (rejected promises for setTimeout/setImmediate, rejected next() for setInterval)
    for (const [label, fn] of [
      ['st-delay-str', () => tp.setTimeout('1')],
      ['st-opts-null', () => tp.setTimeout(1, 2, null)],
      ['st-opts-arr', () => tp.setTimeout(1, 2, [])],
      ['st-opts-prim', () => tp.setTimeout(1, 2, 1)],
      ['st-bad-sig', () => tp.setTimeout(1, 2, { signal: {} })],
      ['st-bad-ref', () => tp.setTimeout(1, 2, { ref: 1 })],
      ['si-opts-null', () => tp.setImmediate(1, null)],
      ['si-bad-sig', () => tp.setImmediate(1, { signal: 123 })],
      ['si-bad-ref', () => tp.setImmediate(1, { ref: 'yes' })],
      ['iv-delay-str', () => tp.setInterval('1').next()],
      ['iv-opts-null', () => tp.setInterval(1, 2, null).next()],
      ['iv-bad-sig', () => tp.setInterval(1, 2, { signal: {} }).next()],
      ['iv-bad-ref', () => tp.setInterval(1, 2, { ref: 0 }).next()],
    ]) {
      try {
        await fn();
        console.log(label, 'OK');
      } catch (e) {
        console.log(label, e.name, e.code);
      }
    }

    // 2. Options getter evaluation order
    for (const [label, run] of [
      ['st-undef-sig', (o) => tp.setTimeout(1, 'x', o)],
      ['si-undef-sig', (o) => tp.setImmediate('x', o)],
      ['iv-undef-sig', async (o) => { for await (const _ of tp.setInterval(1, 'x', o)) break; }],
    ]) {
      const log = [];
      const opts = {
        get signal() { log.push('signal'); return undefined; },
        get ref() { log.push('ref'); return true; },
      };
      await run(opts);
      console.log(label, log.join(','));
    }

    // 3. Pre-aborted and mid-flight AbortSignal for setTimeout, setImmediate, setInterval, scheduler.wait
    for (const [label, make] of [
      ['pre-st', (signal) => tp.setTimeout(50, 'x', { signal })],
      ['pre-si', (signal) => tp.setImmediate('x', { signal })],
      ['pre-iv', (signal) => tp.setInterval(50, 'x', { signal }).next()],
      ['pre-wait', (signal) => tp.scheduler.wait(50, { signal })],
    ]) {
      const ac = new AbortController();
      ac.abort('pre-' + label);
      try {
        await make(ac.signal);
        console.log(label, 'OK');
      } catch (e) {
        console.log(label, e.name, e.code, e.cause);
      }
    }

    for (const [label, make] of [
      ['mid-st', (signal) => tp.setTimeout(500, 'x', { signal })],
      ['mid-si', (signal) => tp.setImmediate('x', { signal })],
      ['mid-iv', (signal) => tp.setInterval(500, 'x', { signal }).next()],
      ['mid-wait', (signal) => tp.scheduler.wait(500, { signal })],
    ]) {
      const ac = new AbortController();
      const p = make(ac.signal);
      ac.abort('mid-' + label);
      try {
        await p;
        console.log(label, 'OK');
      } catch (e) {
        console.log(label, e.name, e.code, e.cause);
      }
    }

    // 4. Signal cleanup order, throwing removeEventListener, double-abort custom signal
    const order = [];
    const customSig = {
      aborted: false,
      addEventListener(type, fn, opts) {
        order.push(`add:${type}:${Object.getPrototypeOf(opts) === null}:${Object.getOwnPropertySymbols(opts).length}`);
        this._fn = fn;
      },
      removeEventListener(type, fn) {
        order.push(`rem:${type}:${fn === this._fn}`);
      },
    };
    const pSig = tp.setImmediate('ok', { signal: customSig });
    pSig.then((v) => order.push('then:' + v));
    await pSig;
    console.log('sig-order:', order.join(','));

    const throwRemSig = {
      aborted: false,
      addEventListener() {},
      removeEventListener() { throw new Error('rem-boom'); },
    };
    try {
      await tp.setImmediate('v', { signal: throwRemSig });
    } catch (e) {
      console.log('rem-throw:', e.message);
    }

    const throwAddSig = {
      aborted: false,
      addEventListener() { throw new Error('add-boom'); },
    };
    try {
      tp.setImmediate('v', { signal: throwAddSig });
    } catch (e) {
      console.log('add-throw-sync:', e.message);
    }

    let remCnt = 0;
    const dblSig = {
      aborted: false,
      reason: 'twice',
      addEventListener(_t, fn) { this._fn = fn; },
      removeEventListener() { remCnt++; },
    };
    const pDbl = tp.setTimeout(500, 'v', { signal: dblSig });
    dblSig._fn();
    dblSig._fn();
    try {
      await pDbl;
    } catch (e) {
      console.log('dbl-sig:', e.code, e.cause, 'rem:', remCnt);
    }

    // 5. Promise.prototype.then / finally tampering does not break signal cleanup
    const origThen = Promise.prototype.then;
    const origFin = Promise.prototype.finally;
    let thenHits = 0;
    Promise.prototype.then = function (...a) { thenHits++; return origThen.apply(this, a); };
    Promise.prototype.finally = function () { throw new Error('should not call finally'); };
    const acTamper = new AbortController();
    const pTamper = tp.setImmediate('safe', { signal: acTamper.signal });
    Promise.prototype.then = origThen;
    Promise.prototype.finally = origFin;
    console.log('tamper:', thenHits, await pTamper);

    // 6. Scheduler errors (sync throws)
    const Sched = tp.scheduler.constructor;
    for (const [label, fn] of [
      ['new-sched', () => new Sched()],
      ['call-sched', () => Sched()],
      ['yield-bad', () => tp.scheduler.yield.call({})],
      ['wait-bad', () => tp.scheduler.wait.call({}, 1)],
      ['yield-null', () => tp.scheduler.yield.call(null)],
      ['wait-undef', () => tp.scheduler.wait.call(undefined, 1)],
    ]) {
      try {
        fn();
        console.log(label, 'OK');
      } catch (e) {
        console.log(label, e.name, e.code || 'none');
      }
    }

    // 7. Object.prototype pollution does not affect default options = kEmptyObject
    Object.prototype.ref = 'polluted';
    Object.prototype.signal = 'polluted';
    try {
      const a = await tp.setImmediate('clean-si');
      const b = await tp.setTimeout(1, 'clean-st');
      let c;
      for await (const x of tp.setInterval(1, 'clean-iv')) { c = x; break; }
      console.log('proto-clean:', a, b, c);
    } finally {
      delete Object.prototype.ref;
      delete Object.prototype.signal;
    }

    // 8. vm realm + worker thread isolation
    const vmVal = await vm.runInNewContext('tp.setImmediate("vm-ok")', { tp });
    console.log('vm:', vmVal);

    const w = new Worker(__filename);
    const wMsg = await new Promise((res, rej) => {
      w.on('message', res);
      w.on('error', rej);
    });
    await w.terminate();
    console.log('worker:', wMsg);
  })();
}
