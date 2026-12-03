// The body of an ES module entry runs in a job, so its promise jobs run before its ticks
// (T1.2 (e)). In a timer callback the ticks come first again.
const K = globalThis[Symbol.for('ep9.rt')];
// ep9rt stage 1 has no process.nextTick: a tick is an entry of the keep table's list.
const tick = K ? (f, ...a) => { K.ticks.push([f, ...a]); } : (f, ...a) => process.nextTick(f, ...a);
tick(print, 'tick');
Promise.resolve().then(() => print('promise'));
print('sync');
setTimeout(() => {
  Promise.resolve().then(() => print('timer promise'));
  tick(print, 'timer tick');
}, 1);
