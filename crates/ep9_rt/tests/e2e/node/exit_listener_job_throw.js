// exit: 1
// stderr: Error: x
// The control of exit_listener_job.js: the same 'exit' listener after an uncaught throw.
process.on('exit', (c) => {
  print('exit', c);
  Promise.resolve().then(() => {
    print('job');
    process.exitCode = 9;
  });
  process.nextTick(() => print('tick'));
});
throw new Error('x');
