// exit: 0
// process.exit() with no code in a timer: status 0 (process.exitCode is not set), and the
// interval stops with the run.
let n = 0;
const iv = setInterval(() => {
  n += 1;
  print('tick', n);
  if (n === 3) process.exit();
}, 1);
process.on('exit', (code) => print('exit', code, typeof iv));
