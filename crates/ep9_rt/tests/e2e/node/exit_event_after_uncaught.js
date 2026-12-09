// exit: 1
// stderr: Error: boom
// An uncaught error with no listener: the 'exit' event runs with 1 (process.exitCode is 1
// then), the report follows, and the status is 1.
process.on('exit', (code) => print('exit', code, process.exitCode));
setTimeout(() => {
  print('t');
  throw new Error('boom');
}, 1);
