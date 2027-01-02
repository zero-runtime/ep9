// node: 24.22.1
// stress-every: 100
// The histograms of node:perf_hooks: each number that they give, the delay of the loop, the times of the program.
const ph = require('perf_hooks');
const {
  performance,
  PerformanceObserver,
  PerformanceEntry,
  PerformanceMark,
  PerformanceMeasure,
  PerformanceObserverEntryList,
  PerformanceResourceTiming,
  Performance,
  createHistogram,
  monitorEventLoopDelay,
  constants,
  timerify,
  eventLoopUtilization,
} = ph;
const util = require('util');
const S = (v) => util.inspect(v, { depth: 3, breakLength: Infinity }).replace(/\d+\.\d+/g, 'F');
const T = (n, f) => {
  try {
    console.log(n, S(f()));
  } catch (e) {
    console.log(n, e?.name, e?.code, e?.message);
  }
};
const sleep = (n) => new Promise((ok) => setTimeout(ok, n));
(async () => {
  {
    const h = createHistogram();
    console.log(S(h));
    for (const v of [1, 5, 10, 10, 100]) h.record(v);
    console.log(
      h.min,
      h.max,
      h.mean,
      h.stddev,
      h.count,
      h.exceeds,
      h.percentile(50),
      h.percentile(99),
      S(h.percentiles),
      h.minBigInt,
      h.maxBigInt,
      h.countBigInt,
      h.exceedsBigInt,
      h.percentileBigInt(50),
      S(h.percentilesBigInt),
      S(h.toJSON()),
      S(h),
    );
    for (const a of [[], [0], [-1], [1.5], ['1'], [1n], [0n], [2n ** 63n], [2 ** 53]]) {
      T(
        'record ' + S(a),
        () => h.record(...a),
      );
    }
    for (const a of [[], [0], [101], ['5'], [NaN], [100], [0.001]]) {
      T('perc ' + S(a), () => h.percentile(...a));
      T('percB ' + S(a), () => h.percentileBigInt(...a));
    }
    const k = createHistogram();
    k.record(1000);
    h.add(k);
    console.log(h.count, h.max);
    T('add', () => h.add({}));
    T('add0', () => h.add());
    T('delta', () => h.recordDelta());
    T('delta2', () => {
      h.recordDelta();
      return h.count;
    });
    h.reset();
    console.log(h.count, h.min, h.max, h.mean, h.stddev);
    for (
      const a of [
        [null],
        [{}],
        [{ lowest: 0 }],
        [{ lowest: 5, highest: 6 }],
        [{ highest: 1 }],
        [{ figures: 0 }],
        [{ figures: 6 }],
        [{ figures: 5, lowest: 1, highest: 100 }],
        [{ lowest: 1n, highest: 1000n }],
        [{ lowest: 'x' }],
        [1],
      ]
    ) {
      T('create ' + S(a), () => {
        const h = createHistogram(...a);
        h.record(50);
        h.record(5000);
        return [h.count, h.max, h.exceeds];
      });
    }
    console.log(
      Object.getOwnPropertyNames(Object.getPrototypeOf(h)).join(),
      Object.getOwnPropertyNames(Object.getPrototypeOf(Object.getPrototypeOf(h))).join(),
      h.constructor.name,
    );
    const sc = structuredClone(k);
    console.log(S(sc), sc.constructor.name);
    T('ctor', () => new h.constructor());
  }
  {
    for (
      const a of [[], [{ resolution: 0 }], [{ resolution: 'x' }], [{ resolution: 1.5 }], [1], [{ resolution: 5 }], [
        null,
      ]]
    ) T('meld ' + S(a), () => S(monitorEventLoopDelay(...a)).split(' ')[0]);
    const m = monitorEventLoopDelay({ resolution: 2 });
    console.log(m.enable(), m.enable(), m.constructor.name);
    while (m.count === 0) await sleep(5);
    const t = Date.now();
    while (Date.now() - t < 50);
    const n = m.count;
    while (m.count < n + 3) await sleep(5);
    console.log(m.disable(), m.disable(), m.count > 0, m.max > 15e6, m.min > 0);
    m.reset();
    console.log(m.count, m.max);
    T('rec', () => m.record?.(5));
  }
  {
    const n = performance.nodeTiming;
    console.log(
      n.name,
      n.entryType,
      n.startTime,
      n.duration > 0,
      n.nodeStart > 0,
      n.v8Start > 0,
      n.environment > 0,
      n.bootstrapComplete > 0,
      n.loopStart > 0,
      n.loopExit,
      n.idleTime > 0,
      typeof performance.timeOrigin,
      Object.keys(n.uvMetricsInfo),
      n.constructor.name,
    );
  }
  {
    const a = eventLoopUtilization();
    await sleep(30);
    const b = eventLoopUtilization();
    const d = eventLoopUtilization(b, a);
    console.log(Object.keys(d).join(), d.idle > 0, d.utilization < 1, Math.abs(d.idle - (b.idle - a.idle)) < 1e-6);
  }
  { // the functions of statistics: 10 digits of each number
    const near = (v) =>
      JSON.stringify(
        v,
        (_, x) =>
          typeof x === 'number' && !Number.isInteger(x)
            ? Number(x.toPrecision(10))
            : typeof x === 'bigint'
            ? `${x}n`
            : x instanceof Map
            ? [...x]
            : ArrayBuffer.isView(x)
            ? [...x]
            : x,
      );
    const a = createHistogram(), b = createHistogram(), one = createHistogram(), none = createHistogram();
    for (let i = 1; i <= 200; i++) {
      a.record(i * 10);
      b.record(i * 12 + i % 7);
    }
    one.record(5);
    const calls = [
      ['countAt', 10],
      ['countAt', 11],
      ['cdf', 500],
      ['ccdf', 500],
      ['cdf', 0],
      ['percentilesAt', [1, 50, 99.9]],
      ['percentileCI', 50],
      ['percentileCI', 90, { confidence: 0.9 }],
      ['meanCI'],
      ['meanCI', { confidence: 0.5 }],
      ['ksTest', b],
      ['welchTest', b],
      ['mannWhitneyTest', b],
      ['cohensD', b],
      ['cliffsD', b],
      ['linearBuckets', 500],
      ['logBuckets', 10, 4],
      ['burnRate', 500, 0.9],
    ];
    for (const [f, ...args] of calls) {
      for (const [n, h] of [['a', a], ['one', one], ['none', none]]) {
        try {
          console.log(f, n, near(h[f](...args)));
        } catch (e) {
          console.log(f, n, e.name, e.code, e.message);
        }
      }
    }
    for (
      const f of [
        'countAt',
        'cdf',
        'ccdf',
        'percentilesAt',
        'percentileCI',
        'meanCI',
        'ksTest',
        'welchTest',
        'mannWhitneyTest',
        'cohensD',
        'cliffsD',
        'linearBuckets',
        'logBuckets',
        'burnRate',
        'subtract',
        'recordCorrected',
        'qrde',
      ]
    ) {
      for (const args of [[], [-1], ['x'], [{}], [null], [1, 'x'], [1, 0]]) {
        if (f === 'countAt' && args[0] === -1) continue; // (node reads in front of its counts)
        try {
          const v = a[f](...args);
          if (v?.catch) v.catch(() => {});
          else console.log(f, near(args), near(v)?.slice(0, 200));
        } catch (e) {
          console.log(f, near(args), e.name, e.code, e.message);
        }
      }
    }
    for (const k of ['skewness', 'kurtosis', 'mean', 'stddev', 'ewmaMean', 'ewmaStddev', 'ewmaErrorRate']) {
      console.log(
        k,
        near([a[k], one[k], none[k]].map((v) => typeof v === 'number' ? v : typeof v)),
      );
    }
    for (const dequantize of ['none', 'hdr', 'all']) {
      console.log(dequantize, near(await a.qrde({ bins: 4, dequantize })));
    }
    const t = ph.createSlidingWindowHistogram({ chunks: 3, recordsPerChunk: 2 });
    for (const v of [1, 2, 3, 4, 5, 6, 7]) t.record(v);
    console.log(near(t.snapshot?.().toJSON?.() ?? null), t.count, t.min, t.max);
    console.log(Object.getOwnPropertyNames(Object.getPrototypeOf(t)).sort().join(), t.constructor.name);
    const copy = ph.importHistogram(a.export());
    console.log(copy.count === a.count, copy.max === a.max, copy.mean === a.mean);
  }
})();
