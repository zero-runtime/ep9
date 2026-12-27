// stress-every: 2000
// Evals of long texts that end early: a text that is not valid, one that is too deep, one that throws at once,
// and one that ends its worker. The unit borrows the bytes of the string, and another thread of the compiler
// could still read them then, if it did not stop with the pass that needs it (rule A8 of `ahead.rs`).
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

const functions = (n) => `f = function (a) {${'a = b + 1;\n'.repeat(1200)} return a };\n`.repeat(n);
const starts = {
  valid: '0',
  syntax: 'a b',
  middle: functions(2) + 'a b',
  deep: functions(1) + 'g = ' + '('.repeat(26000),
  throws: 'throw new RangeError("early")',
  reads: 'null.x',
};
const text = (start, i) => `${start}; var f, salt = ${i}; /*${'-'.repeat(25e4)}*/\n${functions(3)}`;
const work = (from) => {
  const seen = {};
  for (let k = 0; k < 3; k++) {
    for (const [kind, start] of Object.entries(starts)) {
      let got;
      try { (0, eval)(text(start, from + k)); got = f.length } catch (e) { got = e.name }
      // The memory of the text is taken again.
      globalThis.garbage = 'y'.repeat(3e5) + k;
      seen[`${kind}: ${got}`] = (seen[`${kind}: ${got}`] ?? 0) + 1;
    }
  }
  return Object.entries(seen).map(([k, n]) => `${k} x${n}`).sort().join('\n');
};

if (isMainThread) {
  const lines = [`main\n${work(0)}`];
  const start = (i) => new Promise((done) => {
    const w = new Worker(__filename, { workerData: i });
    w.on('message', (m) => lines.push(`worker ${i}\n${m}`));
    w.on('exit', (code) => done(lines.push(`exit ${i} ${code}`)));
  });
  Promise.all([start(1), start(2)]).then(() => {
    lines.push(`main again\n${work(20)}`);
    console.log(lines.sort().join('\n'));
  });
} else {
  if (workerData === 1) parentPort.postMessage(work(100));
  else {
    globalThis.end = () => process.exit(3);
    (0, eval)(text('end()', 7));
  }
}
