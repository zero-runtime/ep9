// stress-every: 300
// process.stdin, process.stdout and process.stderr of a worker: node's classes, with no number of a file and no
// terminal. (The main thread writes only while no worker runs.)
const { show, HEAD } = require('./lib/run.js');

(async () => {
  await show('kinds', `${HEAD} for (const name of ['stdin', 'stdout', 'stderr']) {
      const s = process[name], d = Object.getOwnPropertyDescriptor(process, name);
      p.postMessage([name, s.constructor.name, d.get.name, d.enumerable, s.fd, s.isTTY, s._handle, typeof s.getColorDepth, s === process[name]].join());
    }
    process.stdin.on('data', () => p.postMessage('data')).on('end', () => p.postMessage('the end of stdin'));`);
  await show('write', `${HEAD} const s = process.stdout, log = [];
    s.write('a text\\n', () => log.push('written')); s.write(Buffer.from('a buffer\\n')); s.write('6865780a', 'hex');
    s.write(new Uint8Array([98, 121, 116, 101, 115, 10])); log.push('sync');
    s.end('the end\\n', () => { log.push('ended'); p.postMessage(log); });
    s.on('close', () => { log.push('close'); s.write('more', (e) => p.postMessage([...log, e.code])); }).on('error', (e) => log.push(e.code));`);
  console.log('the main thread writes on');
  await show('console', `console.log('first'); const { write } = process.stdout;
    process.stdout.write = function (text, ...rest) { return write.call(this, '[' + text.trim() + ']\\n', ...rest); };
    console.log('second %d', 2); console.table([[1]]); console.clear(); process.stdout.write('third');`);
  console.log('the console of the main thread is its own');
  const colors = 'console.log({ a: 1 }, process.stdout.hasColors);';
  await show('no color', colors, { env: {} });
  await show('colors', colors, { env: { FORCE_COLOR: '1' } });
  await show('colors, set by the worker', `process.env.FORCE_COLOR = '1'; ${colors}`, { env: {} });
  await show('exit', "process.on('exit', () => console.log('in the exit event')); process.stdout.write('before\\n'); process.exit(3);");
  await show('many', "for (let i = 0; i < 40; i++) i % 2 ? console.log('line', i) : process.stdout.write(`line ${i}\\n`);");
})();
