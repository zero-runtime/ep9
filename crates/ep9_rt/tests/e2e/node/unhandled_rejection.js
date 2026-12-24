// A rejection with no handler goes to the 'unhandledRejection' listeners (reason, promise) after
// the drain; the run goes on. A promise that got its handler in an earlier listener comes too.
const show = (v) => (typeof v === 'object' && v !== null && 'stack' in v ? `${v.name}: ${v.message}` : typeof v === 'symbol' ? 'a symbol' : JSON.stringify(v));
const late = Promise.reject('late');
process.on('exit', (c) => print('exit', c, process.exitCode));
process.on('unhandledRejection', function (reason, p) {
  print('listener', show(reason), p instanceof Promise, this === process, arguments.length);
  if (reason === 'late') {
    second.catch((e) => print('caught late', e));
    Promise.resolve().then(() => print('job of the listener'));
    process.nextTick(() => print('tick of the listener'));
    Promise.reject('from the listener');
  }
});
const second = Promise.reject('second');
Promise.reject(new TypeError('an error'));
Promise.reject(undefined);
Promise.reject(Symbol('s'));
(async () => { throw { code: 1 }; })();
Promise.reject('handled in the drain').then(() => {}, () => {});
queueMicrotask(() => Promise.reject('from a job'));
setTimeout(() => { print('timer'); Promise.reject('from a timer'); }, 1);
print('end of the body');
