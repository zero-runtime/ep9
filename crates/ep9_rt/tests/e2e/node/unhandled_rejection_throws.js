// exit: 7
// stderr: Error: in the second listener
// A listener that throws: the throw is an uncaught exception (origin 'uncaughtException'). A
// listener of 'uncaughtException' that throws ends the run with 7.
let n = 0;
process.on('exit', (c) => print('exit', c));
process.on('unhandledRejection', (r) => {
  print('rejection', r);
  throw new Error('in the listener ' + r);
});
process.on('uncaughtException', (e, origin) => {
  print('uncaught', e.message, origin);
  if (++n === 2) throw new Error('in the second listener');
});
Promise.reject(1);
setTimeout(() => Promise.reject(2), 1);
setTimeout(() => print('never'), 20);
