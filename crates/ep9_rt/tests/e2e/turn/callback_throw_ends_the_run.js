// exit: 1
// stderr: Uncaught TypeError: callback threw
// A timer callback that throws ends the run at once: its jobs and ticks do not run, and no
// later timer runs.
const K = globalThis[Symbol.for('ep9.rt')];
// ep9rt stage 1 has no process.nextTick: a tick is an entry of the keep table's list.
const tick = K ? (f, ...a) => { K.ticks.push([f, ...a]); } : (f, ...a) => process.nextTick(f, ...a);
setTimeout(() => {
  print('callback');
  Promise.resolve().then(() => print('job of the callback'));
  tick(print, 'tick of the callback');
  throw new TypeError('callback threw');
}, 1);
setTimeout(() => print('later timer'), 1);
