// A rejection that gets a handler in a job of the same drain is not reported.
const p = Promise.reject(new Error('late'));
Promise.resolve().then(() => p.catch((e) => print('caught', e.message)));
setTimeout(() => {
  const q = Promise.reject(new Error('in a timer'));
  queueMicrotask(() => q.catch((e) => print('caught', e.message)));
}, 1);
