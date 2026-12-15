// An 'uncaughtException' listener takes the throws of the entry and of a timer; the run goes
// on and ends with status 0.
process.on('uncaughtException', (e, origin) => print('caught', e.message, origin));
process.on('exit', (code) => print('exit', code));
setTimeout(() => {
  throw new Error('t1');
}, 1);
setTimeout(() => print('t2'), 2);
throw new Error('entry');
