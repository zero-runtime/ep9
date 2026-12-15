// exit: 5
// stderr: Error: no handler
// A rejection with no handler: the 'exit' event runs with 1, and a listener that sets
// process.exitCode changes the status, as for an uncaught error (node's rule).
process.on('exit', (code) => {
  print('exit', code, process.exitCode);
  process.exitCode = 5;
});
print('body');
Promise.reject(new Error('no handler'));
