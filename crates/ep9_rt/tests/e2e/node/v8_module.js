// node: 24.22.1
// stress-every: 20
// node:v8 beside its serializer: the names, the statistics, the flags, promiseHooks, the calls with a wrong argument.
const v8 = require('v8');
const util = require('util');
const S = (v) => util.inspect(v, { depth: 3, breakLength: Infinity });
const T = (n, f) => {
  try {
    console.log(n, S(f()));
  } catch (e) {
    console.log(n, e?.name, e?.code, e?.message);
  }
};
console.log(Object.keys(v8).join());
for (const k of Object.keys(v8)) {
  if (typeof v8[k] === 'function') {
    console.log(
      k,
      v8[k].length,
      v8[k].name,
      /^[A-Z]/.test(k) ? Object.getOwnPropertyNames(v8[k].prototype).sort().join() : '',
    );
  }
}
T('hs', () => Object.entries(v8.getHeapStatistics()).map(([k, v]) => k + typeof v).join());
T('sp', () => v8.getHeapSpaceStatistics().map((s) => s.space_name + Object.keys(s).length).length > 0);
T('code', () => Object.keys(v8.getHeapCodeStatistics()));
T('tag', () => typeof v8.cachedDataVersionTag());
T('cpp', () => Object.keys(v8.getCppHeapStatistics?.() ?? {}).join());
T('cpp bad', () => v8.getCppHeapStatistics('x'));
T('heap snap', () => {
  const r = v8.getHeapSnapshot();
  const k = r.constructor.name;
  r.destroy();
  return k;
});
for (const a of [[1], [{ exposeInternals: 1 }]]) T('heap snap bad', () => v8.getHeapSnapshot(...a));
T('write snap bad', () => v8.writeHeapSnapshot(5));
T('write snap bad2', () => {
  try {
    v8.writeHeapSnapshot('/nonexistent/x');
  } catch (e) {
    return [e.name, e.code, e.syscall];
  }
});
T('hooks', () => Object.keys(v8.promiseHooks).join());
T('hook bad', () => v8.promiseHooks.onInit(1));
T('hook bad2', () => v8.promiseHooks.createHook({ init: 1 }));
T('hook bad3', () => v8.promiseHooks.createHook());
{
  const ev = [];
  const stop = v8.promiseHooks.createHook({
    init(p, parent) {
      ev.push('i' + (parent !== undefined));
    },
    before() {
      ev.push('b');
    },
    after() {
      ev.push('a');
    },
    settled() {
      ev.push('s');
    },
  });
  const p = new Promise((ok) => ok(1));
  p.then(() => ev.push('cb'));
  (async () => {
    await 1;
    ev.push('aw');
  })();
  setImmediate(() => {
    stop();
    Promise.resolve();
    console.log(ev.join());
  });
}
T('gcp', () => {
  const g = new v8.GCProfiler();
  const a = g.start();
  globalThis.gc?.();
  const r = g.stop();
  return [a, Object.keys(r).join(), typeof r.version, Array.isArray(r.statistics), g.stop()];
});
T('gcp call', () => v8.GCProfiler());
T('isStr', () => [v8.isStringOneByteRepresentation?.('a'), v8.isStringOneByteRepresentation?.('漢')]);
T('isStr bad', () => v8.isStringOneByteRepresentation(1));
T('q3', () => v8.queryObjects(1));
T('q4', () => v8.queryObjects(class {}, { format: 'x' }));
T('cpuprof', () => typeof v8.startCpuProfile);
{
  const h = v8.promiseHooks;
  // Hooks that go in the middle of an event, and hooks that throw.
  const log = [],
    make = (name) => {
      const big = { name };
      return () => {
        log.push(big.name);
      };
    };
  {
    let stops = [];
    const first = () => {
      for (const stop of stops.splice(0)) stop();
      Array.from({ length: 50 }, () => ({}));
      log.push('first');
    };
    stops = [first, make('b'), make('c'), make('d')].map((f) => h.onInit(f));
  }
  Promise.resolve(1);
  Promise.resolve(1);
  console.log(log.join());
  process.on('uncaughtException', (e) => console.log('uncaught', e.message));
  const stop = [1, 2, 3].map((i) =>
    h.onInit(() => {
      throw new Error('hook ' + i);
    })
  );
  Promise.resolve(2);
  stop.forEach((f) => f());
  Promise.resolve(3).then(() => console.log('end'));
}
