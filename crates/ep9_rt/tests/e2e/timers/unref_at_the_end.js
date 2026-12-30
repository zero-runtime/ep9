// stress-every: 1000
// The end of the process: the timers run once more after the last immediate, also one with no reference,
// and after the last timer no immediate with no reference runs.
const log = [];
setTimeout(() => log.push('due after the last immediate'), 1).unref();
setImmediate(() => {
  const end = performance.now() + 10;
  while (performance.now() < end);
  log.push('immediate');
});
process.once('beforeExit', () => {
  for (const line of log.sort()) print(line);
  // (not in the first iteration of this run of the loop: there an iteration follows the timers)
  setImmediate(() => {
    setTimeout(() => {
      print('the last timer');
      setImmediate(() => print('never')).unref();
    }, 1);
  });
});
process.on('exit', () => print('exit'));
