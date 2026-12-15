// An 'uncaughtException' listener takes the throw of a queueMicrotask job, and the jobs behind
// it still run (H40 rule 2, the listener form).
process.on('uncaughtException', (e, origin) => print('caught', e.message, origin));
queueMicrotask(() => {
  throw new Error('j1');
});
queueMicrotask(() => print('j2'));
Promise.resolve().then(() => print('j3'));
print('body');
