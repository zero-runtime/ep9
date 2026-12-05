// exit: 1
// stderr: Error: x
// After an unhandled rejection no job and no tick runs after the 'exit' event (Codex rt-s3
// F5): the job that would set exitCode 9 does not run; the status is 1.
process.on('exit', (c) => {
  print('exit', c);
  Promise.resolve().then(() => {
    print('job');
    process.exitCode = 9;
  });
  process.nextTick(() => print('tick'));
});
Promise.reject(new Error('x'));
