// An async timer callback: each await goes on in a job, and an await of a timer goes on in a
// later turn. The jobs of one callback run before the next timer.
setTimeout(async () => {
  print('a1');
  await null;
  print('a2');
  // The delay of b: b, set before it, runs first at any speed (each delay starts at its call).
  await new Promise((r) => setTimeout(r, 2));
  print('a3');
  queueMicrotask(() => print('a3 microtask'));
}, 2);
setTimeout(() => {
  print('b1');
  Promise.resolve().then(() => print('b1 job'));
}, 2);
