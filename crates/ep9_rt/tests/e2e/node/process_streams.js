// stress-every: 19
// process.stdout and process.stderr as streams (a pipe, or a file: what both have), and the order of the
// callbacks of writes.
const out = process.stdout;
const { Writable, Duplex } = require('stream');
console.log(out instanceof Writable || out instanceof Duplex, out.fd, out.isTTY, 'isTTY' in out, out._isStdio);
console.log(process.stdout === out, process.stderr.fd, process.stdin === process.stdin);
console.log(typeof out.on, typeof out.write, typeof out.end, out.writable, out.destroyed);
const d = Object.getOwnPropertyDescriptor(process, 'stdout');
console.log(typeof d.get, d.set, d.enumerable, d.configurable);

const log = [];
console.log(out.write('first\n', () => log.push('cb1')), out.write(Buffer.from('second\n'), () => log.push('cb2')));
console.log(out.write('dGhpcmQK', 'base64', () => log.push('cb3')));
process.nextTick(() => log.push('tick'));
Promise.resolve().then(() => log.push('job'));
setImmediate(() => {
  log.push('immediate');
  console.log(log.join());
  // (from here, not from the main script: a timer of a slow main script comes before the immediate)
  setTimeout(replacedAndEnded, 5);
});
try {
  out.write(5);
} catch (e) {
  console.log(e.name, e.code, e.message);
}
try {
  out.write(null);
} catch (e) {
  console.log(e.name, e.code, e.message);
}

function replacedAndEnded() {
  // A program that replaces write sees the texts of the console.
  const { write } = out;
  const seen = [];
  out.write = (text, cb) => {
    seen.push(text, typeof cb);
    return true;
  };
  console.log('caught %d', 1);
  console.info({ a: 1 });
  console.clear();
  process.env.TERM = 'xterm';
  out.isTTY = true;
  console.clear();
  delete out.isTTY;
  out.write = write;
  console.log(JSON.stringify(seen));
  delete out.write;
  console.log(Object.hasOwn(out, 'write'));

  // end() ends the stream for write(), but the file stays open.
  const events = [];
  for (const name of ['finish', 'close', 'error']) out.on(name, (e) => events.push(e ? `${name} ${e.code}` : name));
  out.end('last\n', () => {
    events.push('endcb');
    setTimeout(() => {
      events.push(out.writable, out.destroyed);
      // (a pipe of Windows takes these bytes)
      if (process.platform === 'win32') return print([...events, 'object'].join());
      out.write('', (e) => {
        // (an error for a pipe; null for a file, which takes the text)
        events.push(typeof e);
        print(events.join());
      });
    }, 5);
  });
}
