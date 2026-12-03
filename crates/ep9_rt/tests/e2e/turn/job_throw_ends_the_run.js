// exit: 1
// stderr: Uncaught Error: job threw
// A job that throws ends the run at once: no job, tick or timer behind it runs (T1.2 (b); node
// with no uncaughtException listener).
const K = globalThis[Symbol.for('ep9.rt')];
// ep9rt stage 1 has no process.nextTick: a tick is an entry of the keep table's list.
const tick = K ? (f, ...a) => { K.ticks.push([f, ...a]); } : (f, ...a) => process.nextTick(f, ...a);
setTimeout(() => print('timer'), 1);
queueMicrotask(() => { tick(print, 'tick behind'); throw new Error('job threw'); });
queueMicrotask(() => print('job behind'));
print('main');
