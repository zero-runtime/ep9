// An 'uncaughtException' listener takes the throw of a nextTick callback; the ticks behind it
// run, then the promise jobs.
process.on('uncaughtException', (e, origin) => print('caught', e.message, origin));
process.nextTick(() => {
  throw new Error('tick1');
});
process.nextTick(() => print('tick2'));
Promise.resolve().then(() => print('job'));
print('body');
