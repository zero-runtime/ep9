// exit: 7
// stderr: Error: listener threw
// An 'uncaughtException' listener that throws ends the run with node's code 7.
process.on('uncaughtException', () => {
  print('listener');
  throw new Error('listener threw');
});
setTimeout(() => {
  throw new Error('first');
}, 1);
