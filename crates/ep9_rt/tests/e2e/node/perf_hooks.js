// node: 24.22.1
// stress-every: 20
// node:perf_hooks: its classes, marks and measures, the observers and when they hear of an entry, timerify, and the
// entries of resources.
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
// (an observer gets its list in the next turn)
const turn = () => new Promise((ok) => setImmediate(() => setImmediate(ok)));
console.log(Object.keys(ph).join(), S(constants));
for (const k of Object.keys(ph)) {
  if (typeof ph[k] === 'function') {
    console.log(
      k,
      ph[k].length,
      ph[k].name,
      /^P/.test(k) ? Object.getOwnPropertyNames(ph[k].prototype).sort().join() : '',
    );
  }
}
console.log(
  Object.getOwnPropertyNames(Performance.prototype).join(),
  Object.prototype.toString.call(performance),
  performance === globalThis.performance,
  Object.keys(performance.toJSON()).join(),
  Object.keys(performance.nodeTiming).join(),
);
T('new perf', () => new Performance());
T('new entry', () => new PerformanceEntry());
T('new res', () => new PerformanceResourceTiming());
T('new list', () => new PerformanceObserverEntryList());
T('new measure', () => new PerformanceMeasure('a'));
for (
  const a of [
    [],
    ['a'],
    ['a', null],
    ['a', 1],
    ['a', {}],
    ['a', { startTime: 5 }],
    ['a', { startTime: -1 }],
    ['a', { startTime: 'x' }],
    ['a', { detail: { a: 1 } }],
    ['a', { detail: () => 1 }],
    ['a', { startTime: NaN }],
    [Symbol('x')],
    ['nodeStart'],
    [5],
  ]
) {
  T('mark ' + S(a), () => {
    const m = performance.mark(...a);
    return [
      m.name,
      m.entryType,
      typeof m.startTime,
      m.duration,
      m.detail,
      m instanceof PerformanceMark,
      m.toJSON && Object.keys(m.toJSON()),
    ];
  });
  T('new mark ' + S(a), () => S(new PerformanceMark(...a)).replace(/startTime: [^,]+/, ''));
}
performance.mark('b', { startTime: 10 });
performance.mark('c', { startTime: 30 });
for (
  const a of [
    [],
    ['m'],
    ['m', 'b'],
    ['m', 'b', 'c'],
    ['m', 'zz'],
    ['m', 'b', 'zz'],
    ['m', 1, 5],
    ['m', undefined, 'c'],
    ['m', {}],
    ['m', { start: 1 }],
    ['m', { start: 1, end: 4, detail: 'd' }],
    ['m', { start: 1, duration: 5 }],
    ['m', { end: 9, duration: 5 }],
    ['m', { start: 1, end: 2, duration: 1 }],
    ['m', { start: 'b', end: 'c' }],
    ['m', { start: 1 }, 'c'],
    ['m', { duration: 5 }],
    ['m', { detail: 1 }],
    ['m', null],
    ['m', { start: -5 }],
    ['m', 'nodeStart', 'c'],
  ]
) {
  T('measure ' + S(a), () => {
    const m = performance.measure(...a);
    return [
      m.name,
      m.entryType,
      m.detail,
      a.length > 1 && (Number.isInteger(m.startTime) ? m.startTime : 'F'),
      Number.isInteger(m.duration) ? m.duration : 'F',
    ];
  });
}
T(
  'entries',
  () => [
    performance.getEntries().length,
    performance.getEntriesByName('m').length,
    performance.getEntriesByName('m', 'mark').length,
    performance.getEntriesByType('mark').length,
    performance.getEntriesByType('x').length,
  ],
);
for (
  const f of [
    'getEntriesByName',
    'getEntriesByType',
    'clearMarks',
    'clearMeasures',
    'clearResourceTimings',
    'setResourceTimingBufferSize',
    'now',
    'markResourceTiming',
    'timerify',
    'eventLoopUtilization',
  ]
) {
  T(f, () => {
    const r = performance[f]();
    return typeof r;
  });
}
T('detached', () => {
  const { now } = performance;
  return typeof now();
});
T('detached mark', () => {
  const { mark } = performance;
  return typeof mark('x');
});
T('left', () => performance.getEntries().length);
for (const a of [[], [1], [{}], [() => {}]]) T('PO ' + S(a), () => S(new PerformanceObserver(...a)));
T('types', () => PerformanceObserver.supportedEntryTypes);
for (
  const a of [
    [],
    [{}],
    [{ entryTypes: 1 }],
    [{ entryTypes: [] }],
    [{ entryTypes: ['x'] }],
    [{ type: 'x' }],
    [{ type: 'mark', entryTypes: ['mark'] }],
    [{ type: 'mark', buffered: true }],
    [{ type: 1 }],
    [null],
    [{ entryTypes: ['mark', 'x'] }],
  ]
) {
  T('observe ' + S(a), () => {
    const o = new PerformanceObserver(() => {});
    const r = o.observe(...a);
    o.disconnect();
    return r;
  });
}
T('switch', () => {
  const o = new PerformanceObserver(() => {});
  o.observe({ type: 'mark' });
  try {
    o.observe({ entryTypes: ['mark'] });
  } finally {
    o.disconnect();
  }
});
(async () => {
  performance.clearMarks();
  performance.clearMeasures();
  performance.mark('early');
  {
    const got = [];
    const o = new PerformanceObserver(function (l, ob, x) {
      got.push([
        l.getEntries().map((e) => e.name + e.entryType).join(),
        l.getEntriesByName('m1').length,
        l.getEntriesByType('measure').length,
        ob === o,
        this === o,
        x && Object.keys(x),
        l.constructor.name,
      ]);
    });
    o.observe({ entryTypes: ['mark', 'measure'] });
    performance.mark('m1');
    performance.measure('q', 'm1');
    performance.mark('m2');
    got.push('sync');
    await turn();
    performance.mark('m3');
    console.log(S(o.takeRecords().map((e) => e.name)));
    await turn();
    o.disconnect();
    performance.mark('m4');
    await turn();
    console.log(S(got));
    const b = new PerformanceObserver((l) => console.log('buffered', l.getEntries().map((e) => e.name).join()));
    b.observe({ type: 'mark', buffered: true });
    await turn();
    b.disconnect();
  }
  {
    const order = [];
    const o1 = new PerformanceObserver(() => {
      order.push(1);
      performance.mark('in');
      o1.disconnect();
    });
    const o2 = new PerformanceObserver((l) => order.push(2, l.getEntries().length));
    o1.observe({ type: 'mark' });
    o2.observe({ type: 'mark' });
    performance.mark('z');
    process.nextTick(() => order.push('nt'));
    Promise.resolve().then(() => order.push('mt'));
    setImmediate(() => order.push('im'));
    await turn();
    o2.disconnect();
    console.log(order.join());
  }
  {
    const o = new PerformanceObserver((l) => {
      for (const e of l.getEntries()) console.log('fn', e.name, e.entryType, S(e.detail), e.duration >= 0);
    });
    o.observe({ entryTypes: ['function'] });
    const f = timerify(function add(a, b) {
      return a + b;
    });
    console.log(f(1, 2), f.name, f.length);
    class K {
      constructor(x) {
        this.x = x;
      }
    }
    const TK = timerify(K);
    console.log(new TK(5).x, new TK(1) instanceof K);
    const g = timerify(async () => {
      await turn();
      return 7;
    });
    console.log(await g());
    const h = createHistogram();
    const th = timerify(() => {
      throw new Error('tt');
    }, { histogram: h });
    T('throws', () => th());
    timerify(() => 1, { histogram: h })();
    console.log(h.count);
    T('bad tim', () => timerify(1));
    T('bad h', () => timerify(() => {}, { histogram: {} }));
    T('bad o', () => timerify(() => {}, 1));
    T('twice', () => timerify(f) === f);
    await turn();
    o.disconnect();
  }
  {
    performance.addEventListener?.('resourcetimingbufferfull', (e) => console.log('full', e.type));
    performance.setResourceTimingBufferSize(1);
    const ti = {
      startTime: 1,
      endTime: 9,
      postRedirectStartTime: 1,
      finalServiceWorkerStartTime: 0,
      redirectStartTime: 0,
      redirectEndTime: 0,
      finalNetworkRequestStartTime: 2,
      finalNetworkResponseStartTime: 3,
      encodedBodySize: 5,
      decodedBodySize: 6,
      finalConnectionTimingInfo: {
        domainLookupStartTime: 1,
        domainLookupEndTime: 2,
        connectionStartTime: 3,
        connectionEndTime: 4,
        secureConnectionStartTime: 5,
        ALPNNegotiatedProtocol: 'h1',
      },
    };
    const r = performance.markResourceTiming(ti, 'http://a', 'fetch', globalThis, '', {}, 200, '');
    console.log(S(r), S(r.toJSON()));
    performance.markResourceTiming(ti, 'http://b', 'fetch', globalThis, 'local', {}, 200, '');
    await turn();
    console.log(performance.getEntriesByType('resource').map((e) => e.name).join());
    performance.clearResourceTimings();
    console.log(performance.getEntriesByType('resource').length);
  }
})();
