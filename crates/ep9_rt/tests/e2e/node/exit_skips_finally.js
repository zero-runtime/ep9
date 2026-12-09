// exit: 3
// process.exit stops the JS at once: a finally block around the call does not run.
process.on('exit', (code) => print('exit', code));
try {
  print('try');
  process.exit(3);
} finally {
  print('never: finally');
}
