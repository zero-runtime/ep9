// stress-every: 1000
// The exit code of a worker: any int32, not its low 8 bits.
const { show, HEAD } = require('./lib/run.js');

(async () => {
  await show('end', '1 + 1');
  await show('exit(3)', `${HEAD} p.postMessage('a'); process.on('exit', (c) => p.postMessage('exit event ' + c)); process.exit(3); p.postMessage('never')`);
  await show('exit(256)', 'process.exit(256)');
  await show('exit(-1)', 'process.exit(-1)');
  await show('exitCode', 'process.exitCode = 300');
  await show('exitCode in exit', `process.on('exit', () => { process.exitCode = 9 })`);
  await show('exitCode after an error', `process.on('exit', () => { process.exitCode = 9 }); throw new Error('x')`);
  await show('error', `throw new TypeError('x')`);
  await show('rejection', `Promise.reject(new RangeError('r'))`);
  await show('rejection of a number', `Promise.reject(5)`);
  await show('error in a timer', `${HEAD} setTimeout(() => { null.x }, 1); process.on('exit', (c) => p.postMessage(['exit event', c, process.exitCode]))`);
  await show('listener', `${HEAD} process.on('uncaughtException', (e, o) => p.postMessage([e.message, o])); setTimeout(() => { p.postMessage('goes on') }, 1); throw new Error('taken')`);
  await show('rejection listener', `${HEAD} process.on('unhandledRejection', (r) => p.postMessage(['taken', r])); Promise.reject(1)`);
  await show('listener throws', `${HEAD} process.on('exit', (c) => p.postMessage('no exit event')); process.on('uncaughtException', () => { throw new RangeError('second') }); throw new Error('first')`);
  await show('exit listener throws', `process.on('exit', () => { throw new Error('in exit') }); throw new Error('first')`);
  await show('beforeExit', `${HEAD} let n = 0; process.on('beforeExit', (c) => { p.postMessage('beforeExit ' + c); if (n++ < 2) setImmediate(() => p.postMessage('more')) })`);
})();
