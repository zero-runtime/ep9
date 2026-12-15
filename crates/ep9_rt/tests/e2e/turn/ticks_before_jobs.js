// The nextTick list runs before the promise jobs, after the script and after each callback; a
// tick that a tick adds runs in the same pass, before the jobs (lane L5 T1.2 (a)).
const K = globalThis[Symbol.for('ep9.rt')];
// ep9rt stage 1 has no process.nextTick: a tick is an entry of the keep table's list.
const tick = K ? (f, ...a) => { K.ticks.push([f, ...a]); } : (f, ...a) => process.nextTick(f, ...a);
tick(print, 'tick 0');
Promise.resolve().then(() => print('promise 0'));
setTimeout(() => {
  print('timeout');
  Promise.resolve().then(() => { print('promise'); tick(print, 'tick from a job'); });
  queueMicrotask(() => print('microtask'));
  tick(() => { print('tick'); tick(print, 'tick from a tick'); });
}, 1);
setTimeout(() => print('timeout 2'), 1);
print('main');
