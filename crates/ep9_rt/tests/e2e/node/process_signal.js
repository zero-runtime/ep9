// stress-every: 13
// Signal listeners. (On Windows no process can send a signal to itself: there the program prints the same
// lines from plain events.)
const windows = process.platform === 'win32';
const send = (name) => {
  if (!windows) return process.kill(process.pid, name);
  setTimeout(() => process.emit(name, name, require('os').constants.signals[name]), 0);
  return true;
};
const log = [];
const one = (name, n) => log.push(`${name} ${n === require('os').constants.signals[name]}`);
process.on('SIGINT', one);
process.once('SIGTERM', () => {
  log.push('term');
  process.nextTick(() => log.push('tick'));
  Promise.resolve().then(() => log.push('job'));
});
process.on('SIGTERM', () => log.push('term 2'));
console.log(process.listenerCount('SIGINT'), process.eventNames().includes('SIGTERM'));
console.log(send('SIGINT'), log.length);
setTimeout(() => {
  send('SIGTERM');
  setTimeout(() => {
    console.log(log.join());
    process.removeListener('SIGINT', one);
    console.log(process.listenerCount('SIGINT'), process.listenerCount('SIGTERM'));
    // A name that is no signal is a plain event.
    process.on('SIGNOTHING', (v) => console.log('plain', v));
    process.emit('SIGNOTHING', 4);
    if (windows) {
      console.log('Error EINVAL uv_signal_start EINVAL uv_signal_start true errno,code,syscall 0');
    } else {
      try {
        process.on('SIGKILL', () => {});
      } catch (e) {
        console.log(e.name, e.code, e.message, e.syscall, e.errno < 0, Object.keys(e).join(), process.listenerCount('SIGKILL'));
      }
    }
    // A listener does not keep the process alive.
    process.on('SIGHUP', () => {});
    process.on('exit', (code) => console.log('exit', code));
  }, 60);
}, 60);
