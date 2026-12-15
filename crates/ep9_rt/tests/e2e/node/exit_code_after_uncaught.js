// exit: 5
// stderr: Error: boom
// An uncaught error with no listener: the 'exit' event runs with 1, and a listener that sets
// process.exitCode changes the status (node's rule: the status is the low 8 bits of exitCode).
process.on('exit', (code) => {
  print('exit', code, process.exitCode);
  process.exitCode = 5;
});
print('body');
throw new Error('boom');
