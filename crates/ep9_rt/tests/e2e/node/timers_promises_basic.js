'use strict';

const timers = require('node:timers');
const tp = require('node:timers/promises');
const util = require('node:util');

const isC = (f) => {
  try {
    Reflect.construct(Object, [], f);
    return 'C';
  } catch {
    return 'm';
  }
};
const fnSig = (f) =>
  f === undefined
    ? '-'
    : `${f.name}|${f.length}|${isC(f)}|${Object.getPrototypeOf(f) === Function.prototype}`;

console.log('same:', timers.promises === tp);
console.log('keys:', Reflect.ownKeys(tp).map(String).join(','));
for (const k of ['setTimeout', 'setImmediate', 'setInterval']) {
  const d = Object.getOwnPropertyDescriptor(tp, k);
  console.log(
    `tp.${k}:`,
    fnSig(d.value),
    d.writable,
    d.enumerable,
    d.configurable,
  );
}
console.log(
  'setInterval.proto:',
  Object.getPrototypeOf(tp.setInterval).constructor.name,
);
console.log(
  'promisify:',
  util.promisify(timers.setTimeout) === tp.setTimeout,
  util.promisify(timers.setImmediate) === tp.setImmediate,
);

const schedProto = Object.getPrototypeOf(tp.scheduler);
console.log('sched.ctor:', fnSig(tp.scheduler.constructor));
console.log('sched.proto:', Reflect.ownKeys(schedProto).map(String).join(','));
for (const k of ['yield', 'wait']) {
  const d = Object.getOwnPropertyDescriptor(schedProto, k);
  console.log(
    `sched.${k}:`,
    fnSig(d.value),
    d.writable,
    d.enumerable,
    d.configurable,
  );
}
console.log(
  'sched.syms:',
  Object.getOwnPropertySymbols(tp.scheduler).map(String).join(','),
);

(async () => {
  // Basic values, constructibility, thenable unwrapping
  console.log('si-undef:', await tp.setImmediate());
  console.log('si-val:', await tp.setImmediate('hello'));
  console.log('si-new:', await new tp.setImmediate(7));
  console.log('si-thenable:', await tp.setImmediate({ then(r) { r(42); } }));
  console.log('st-undef:', await tp.setTimeout(1));
  console.log('st-val:', await tp.setTimeout(1, 'world'));
  console.log('st-new:', await new tp.setTimeout(1, 8));
  console.log('st-thenable:', await tp.setTimeout(1, { then(r) { r(99); } }));
  console.log('st-zero:', await tp.setTimeout(0, 'z'));
  console.log('st-undef-delay:', await tp.setTimeout(undefined, 'ud'));

  // scheduler.yield & scheduler.wait (also via Object.create(scheduler))
  console.log('yield:', await tp.scheduler.yield());
  console.log('wait:', await tp.scheduler.wait(1));
  console.log('wait-extra:', await tp.scheduler.wait(1, { ref: true }));
  const childSched = Object.create(tp.scheduler);
  console.log('child-yield:', await childSched.yield());
  console.log('child-wait:', await childSched.wait(1));

  // setInterval async generator: yields, return, break cleanup
  const seen = [];
  for await (const v of tp.setInterval(1, 'tick')) {
    seen.push(v);
    if (seen.length === 3) break;
  }
  console.log('interval:', seen.join(','));

  const gen = tp.setInterval(1, 'g');
  const first = await gen.next();
  const ret = await gen.return('done');
  console.log('gen:', first.value, first.done, ret.value, ret.done);

  // ref: false still resolves while another ref'd timer keeps loop alive
  const keepAlive = setTimeout(() => {}, 5000);
  const unrefRes = await Promise.all([
    tp.setImmediate('u-si', { ref: false }),
    tp.setTimeout(1, 'u-st', { ref: false }),
    (async () => {
      for await (const x of tp.setInterval(1, 'u-iv', { ref: false })) return x;
    })(),
  ]);
  clearTimeout(keepAlive);
  console.log('unref:', unrefRes.join(','));

  // Global setTimeout/setImmediate/Promise overrides must not break timers/promises
  const origST = globalThis.setTimeout;
  const origSI = globalThis.setImmediate;
  const origPromise = globalThis.Promise;
  let globalHits = 0;
  globalThis.setTimeout = (...a) => {
    globalHits++;
    return origST(...a);
  };
  globalThis.setImmediate = (...a) => {
    globalHits++;
    return origSI(...a);
  };
  globalThis.Promise = function FakePromise() {
    throw new Error('should not use global Promise');
  };
  try {
    const a = await tp.setTimeout(1, 'gp-st');
    const b = await tp.setImmediate('gp-si');
    let c;
    for await (const x of tp.setInterval(1, 'gp-iv')) {
      c = x;
      break;
    }
    console.log('globals:', globalHits, a, b, c);
  } finally {
    globalThis.setTimeout = origST;
    globalThis.setImmediate = origSI;
    globalThis.Promise = origPromise;
  }
})();
