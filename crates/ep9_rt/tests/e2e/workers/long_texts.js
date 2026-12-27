// stress-every: 2000
// Evals of long texts in workers and in the main program: a unit has the bytes of the string that its
// eval got, and ends with its worker. One worker is ended while it reads such a text.
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');

const text = (i) => `var salt = ${i}; function big(a) {${'z = 1;\n'.repeat(45000)} return a + ${i}; }
function small(a) { if (a > 1) throw new Error('no ' + a); return (b) => (0, eval)('${i} + ' + (a + b)); } [big, small]`;
const hash = (s) => {
  let h = 0;
  for (let i = 0; i < s.length; i += 97) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0;
  return `${h}:${s.length}:${s.slice(-14)}`;
};
const work = (from) => {
  const made = [];
  for (let k = 0; k < 3; k++) made.push((0, eval)(text(from + k)));
  const garbage = [];
  for (let k = 0; k < 4; k++) garbage.push('y'.repeat(3e5) + k);
  return made.map(([big, small]) => {
    let at;
    try { small(2) } catch (e) { at = `${e.message} ${/:(\d+:\d+)\)?$/m.exec(e.stack)[1]}` }
    return `${hash(big.toString())} ${small.toString().length} ${small(1)(4)} ${at}`;
  }).join(', ');
};

if (isMainThread) {
  const lines = [`main ${work(0)}`];
  const start = (i) => new Promise((done) => {
    const w = new Worker(__filename, { workerData: i });
    w.on('message', (m) => {
      lines.push(`worker ${i} ${m}`);
      if (i === 2) w.terminate();
    });
    w.on('exit', (code) => done(lines.push(`exit ${i} ${code}`)));
  });
  Promise.all([start(0), start(1), start(2)]).then(() => {
    // The units of the main program have their texts still.
    lines.push(`main ${hash(big.toString())} ${small(1)(4)}`);
    console.log(lines.sort().join('\n'));
  });
} else {
  parentPort.postMessage(work(workerData));
  // Its functions read the text until the end of the worker.
  if (workerData === 2) for (let n = 0; ; ) n += big.toString().length;
}
