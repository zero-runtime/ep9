// stress-every: 3000
// Workers one after the other, then many at once, then ends at many moments of the start.
const { Worker } = require('worker_threads');

const one = (code, after) => new Promise((resolve) => {
  const w = new Worker(code, { eval: true });
  let n = 0;
  w.on('message', () => n++);
  w.on('exit', (code) => resolve([code, n]));
  after?.(w);
});
const text = "require('worker_threads').parentPort.postMessage(1)";
(async () => {
  let good = 0;
  for (let i = 0; i < 20; i++) if (String(await one(text)) === '0,1') good++;
  console.log(good);
  const all = await Promise.all(Array.from({ length: 16 }, () => one(text)));
  console.log(all.filter((r) => String(r) === '0,1').length);
  let ends = 0;
  for (let i = 0; i < 20; i++) {
    const [code, n] = await one(`${text}; for (;;) {}`, (w) => {
      const t = performance.now() + i / 2;
      setImmediate(function wait() { if (performance.now() >= t) w.terminate(); else setImmediate(wait); });
    });
    if ((code === 0 || code === 1) && n <= 1) ends++;
  }
  console.log(ends);
})();
