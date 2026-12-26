// exit: 3
// stress-every: 11
// What the package signal-exit does: its own process.emit and process.reallyExit, which process.exit() and
// the end of the program call, with exitCode set.
const { emit, reallyExit } = process;
process.emit = function (name, ...args) {
  if (name === 'exit') {
    console.log('emit', name, args[0], process.exitCode, process._exiting);
    if (args[0] !== undefined) process.exitCode = args[0];
  }
  return emit.call(this, name, ...args);
};
process.reallyExit = function (code) {
  console.log('reallyExit', code, process.exitCode, this === process);
  process.exitCode = code || 0;
  return reallyExit.call(process, process.exitCode);
};
process.on('exit', (code) => {
  console.log('exit', code);
  if (code === 0) process.exitCode = 3;
});
const signals = ['SIGHUP', 'SIGINT', 'SIGTERM', 'SIGALRM', 'SIGABRT', 'SIGVTALRM', 'SIGXCPU', 'SIGXFSZ', 'SIGUSR2', 'SIGTRAP', 'SIGSYS', 'SIGQUIT', 'SIGIOT'];
let count = 0;
for (const s of signals) {
  try {
    process.on(s, () => {});
    count++;
  } catch {
    // Not on this system.
  }
}
for (const s of signals) process.removeAllListeners(s);
console.log(count === signals.length, typeof process.listeners('exit')[0]);
setTimeout(() => process.exit(), 1);
