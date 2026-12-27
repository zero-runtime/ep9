// stress-every: 1000
// exit: 3
// terminate() of a loop whose body is one long call of a builtin: such a call takes no unit of the budget
// of the interpreter, so the loop must not go on until 10,000 of them have run.
const { Worker } = require('worker_threads');
const fs = require('fs');
const { show } = require('./lib/run.js');

const file = require('path').join(require('os').tmpdir(), `ep9-late-${process.pid}`);
fs.writeFileSync(file, 'x'.repeat(4e6));
process.on('exit', () => fs.unlinkSync(file));

const soon = (name) => (w) => w.on('online', () => setTimeout(async () => {
  const start = performance.now();
  await w.terminate();
  const ms = performance.now() - start;
  console.log(name, ms < 5000 ? 'ends soon' : `ends after ${ms} ms`);
}, 20));
const loops = {
  'fs.readFileSync': `const fs = require('fs'); for (;;) fs.readFileSync(${JSON.stringify(file)})`,
  'Array.prototype.join': "const a = Array(2e5).fill('ab'); for (;;) a.join()",
  'TextDecoder': 'const b = new Uint8Array(4e6).fill(200), t = new TextDecoder(); for (;;) t.decode(b)',
  'a hash': "const c = require('crypto'), b = Buffer.alloc(4e6); for (;;) c.createHash('sha256').update(b).digest()",
  'a constructor': 'const s = Array.from({ length: 2e5 }, (_, i) => i); for (;;) new Set(s)',
  'a callback': "const a = Array(2e5).fill('ab'), f = a.join.bind(a); for (;;) [1, 2, 3].forEach(() => f())",
  'promise jobs': "const a = Array(2e5).fill('ab'); (async () => { for (;;) { await null; a.join() } })()",
  'spread': 'const a = Array(1e6).fill(1); for (;;) [...a]',
};
(async () => {
  for (const [name, code] of Object.entries(loops)) await show(name, code, {}, soon(name));
  // The end of the main thread stops such a worker too.
  new Worker(loops['Array.prototype.join'], { eval: true }).on('online', () => process.exit(3));
})();
