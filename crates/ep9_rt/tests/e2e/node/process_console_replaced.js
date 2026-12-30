// stress-every: 19
// The console keeps the stream that `process` has at its first write, as node's console does.
const { Writable } = require('stream');
const { get } = Object.getOwnPropertyDescriptor(process, 'stdout');
const seen = [];
const mine = new Writable({
  write(chunk, encoding, cb) {
    seen.push(String(chunk));
    cb();
  },
});
Object.defineProperty(process, 'stdout', { value: mine, configurable: true, writable: true });
console.log('one', { a: 1 });
Object.defineProperty(process, 'stdout', { get, configurable: true });
console.log('two');
console.error(''.padEnd(0));
print(JSON.stringify(seen));
// An error of the stream is not an uncaught one.
mine._write = (chunk, encoding, cb) => cb(new Error('no room'));
console.log('three');
setTimeout(() => print('end', mine.listenerCount('error'), mine.errored && mine.errored.message), 5);
