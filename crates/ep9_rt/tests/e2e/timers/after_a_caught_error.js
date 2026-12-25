// node queues an empty immediate after each error that an uncaughtException listener takes, so one more CHECK
// phase comes: an immediate with no reference runs in it, and it is the last one of the phase before the next.
'use strict';
const busy = (ms) => { for (const t = Date.now(); Date.now() - t < ms;); };
const cases = {
  timer(run) { setTimeout(() => { run(); throw new Error('timer'); }, 1); },
  tick(run) { setTimeout(() => process.nextTick(() => { run(); throw new Error('tick'); }), 1); },
  job(run) { setTimeout(() => queueMicrotask(() => { run(); throw new Error('job'); }), 1); },
  rejection(run) { setTimeout(() => { run(); Promise.reject(new Error('rejection')); }, 1); },
};
const names = Object.keys(cases);
let at = -1;
process.on('uncaughtException', (e) => console.log('caught', e.message));
process.on('beforeExit', () => {
  if (++at < names.length) cases[names[at]](() => setImmediate(() => console.log('  no reference')).unref());
  else if (at === names.length) {
    // The empty one stands behind i1: the immediate of i1 waits for the next phase, behind the timer.
    setTimeout(() => {
      setImmediate(() => { setImmediate(() => console.log('i2')); setTimeout(() => console.log('t2'), 1); busy(4); console.log('i1'); throw new Error('i1'); });
      throw new Error('last');
    }, 1);
  }
});
