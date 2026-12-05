// exit: 3
// process.exitCode is the exit status; 'beforeExit' and 'exit' see it; an 'exit' listener
// that sets it again changes the status (node's rule).
process.on('beforeExit', (code) => print('beforeExit', code));
process.on('exit', (code) => {
  print('exit', code);
  process.exitCode = 3;
});
process.exitCode = 9;
print('body');
