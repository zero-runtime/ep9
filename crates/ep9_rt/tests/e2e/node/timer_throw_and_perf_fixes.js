// node-flag: --expose-gc
// stress-every: 100
// Timer throw draining order, ELDHistogram GC probe cleanup, per-probe samplePerIteration, and GC observer.
'use strict';
const { performance, PerformanceObserver, monitorEventLoopDelay } = require('node:perf_hooks');

(async () => {
  // 1. Timer throw drains nextTick/microtasks after next due timer
  {
    const log = [];
    const onU = (e) => { log.push('U:' + e.message); process.nextTick(() => log.push('ntU:' + e.message)); };
    process.on('uncaughtException', onU);
    await new Promise((resolve) => {
      setTimeout(() => {
        log.push('t1');
        process.nextTick(() => log.push('nt1'));
        Promise.resolve().then(() => log.push('p1'));
        setImmediate(() => log.push('imm1'));
        throw new Error('te1');
      }, 5);
      setTimeout(() => {
        log.push('t2');
        setTimeout(resolve, 25);
      }, 5);
      const spin = performance.now() + 15;
      while (performance.now() < spin) {}
    });
    process.off('uncaughtException', onU);
    console.log('timer_throw_1:', log.join(','));
  }

  // 2. Two throwing timers at same delay both run before draining
  {
    const log = [];
    const onU = (e) => { log.push('U:' + e.message); process.nextTick(() => log.push('ntU:' + e.message)); };
    process.on('uncaughtException', onU);
    await new Promise((resolve) => {
      setTimeout(() => {
        log.push('t1');
        process.nextTick(() => log.push('nt1'));
        Promise.resolve().then(() => log.push('p1'));
        setImmediate(() => log.push('imm1'));
        throw new Error('e1');
      }, 5);
      setTimeout(() => {
        log.push('t2');
        process.nextTick(() => log.push('nt2'));
        Promise.resolve().then(() => log.push('p2'));
        setTimeout(resolve, 25);
        throw new Error('e2');
      }, 5);
      const spin = performance.now() + 15;
      while (performance.now() < spin) {}
    });
    process.off('uncaughtException', onU);
    console.log('timer_throw_2:', log.join(','));
  }

  // 3. Dropped enabled ELDHistogram (<32 instances) does not keep waking loop after GC
  {
    const makeAndDrop = () => {
      for (let i = 0; i < 8; i++) {
        const h = monitorEventLoopDelay({ resolution: 5 });
        h.enable();
      }
    };
    makeAndDrop();
    gc();
    gc();
    const c0 = performance.nodeTiming.uvMetricsInfo.loopCount;
    await new Promise((r) => setTimeout(r, 150));
    const c1 = performance.nodeTiming.uvMetricsInfo.loopCount;
    console.log('eld_gc_clean:', c1 - c0 < 10);
  }

  // 4. Per-probe samplePerIteration timestamp
  {
    const h1 = monitorEventLoopDelay({ samplePerIteration: true });
    h1.enable();
    const h2MaxMs = await new Promise((resolve) => {
      setTimeout(() => {
        const end = performance.now() + 60;
        while (performance.now() < end) {}
        const h2 = monitorEventLoopDelay({ samplePerIteration: true });
        h2.enable();
        setTimeout(() => {
          const ms = h2.max / 1e6;
          h1.disable();
          h2.disable();
          resolve(ms);
        }, 10);
      }, 10);
    });
    console.log('eld_per_probe:', h2MaxMs < 40);
  }

  // 5. GC PerformanceObserver delivers entries across multiple gc() rounds
  {
    let seen = 0;
    const obs = new PerformanceObserver((list) => { seen += list.getEntries().length; });
    obs.observe({ type: 'gc' });
    for (let i = 0; i < 10; i++) gc();
    await new Promise((r) => setTimeout(r, 30));
    obs.disconnect();
    console.log('gc_obs_seen:', seen >= 10);
  }
})();
