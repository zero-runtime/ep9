// exit: 7
// process.exit(7) in an 'exit' listener ends the run with 7 at once; the 'exit' event does not
// run again, and the listeners behind it do not run.
process.on('exit', (code) => {
  print('first', code);
  process.exit(7);
});
process.on('exit', () => print('never: second'));
process.exitCode = 2;
