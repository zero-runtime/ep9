// stress-every: 300
// What a worker shares with the process and what is its own: the folder, the title, the environment, the time zone.
const { Worker } = require('worker_threads');
const os = require('os');
const path = require('path');

const from = process.cwd();
const node = JSON.stringify([...require('../node/lib/program'), '-e']);
const code = `const { parentPort: p } = require('worker_threads');
  const { spawnSync } = require('child_process'), path = require('path');
  const node = ${node};
  const child = (code) => String(spawnSync(process.execPath, [...node, 'console.log(' + code + ')']).stdout).trim();
  const refused = (f) => { try { f(); return 'no error'; } catch (e) { return e.code + ' ' + e.message; } };
  const hour = new Date(0).getHours();
  p.once('message', (folder) => {
    p.postMessage(['folder', process.cwd() === folder, path.resolve('x') === path.join(folder, 'x'), child('process.cwd()') === folder]);
    process.title = 'of the worker';
    p.postMessage(['title', process.title]);
    process.env.EP9_A = 'worker'; delete process.env.EP9_B; process.env.TZ = 'Asia/Tokyo';
    p.postMessage(['env', process.env.EP9_A, process.env.EP9_B, process.env.EP9_C, child('[process.env.EP9_A, process.env.EP9_B].join()')]);
    p.postMessage(['zone', new Date(0).getHours() === hour]);
    for (const f of [() => process.chdir('/'), () => process.umask(0), () => process.abort()]) p.postMessage(refused(f));
    p.postMessage([process.umask() === process.umask(), typeof process.kill, process.kill(process.pid, 0)]);
  });
  p.postMessage('ready');`;

process.title = 'of the program';
process.env.EP9_A = 'main';
process.env.EP9_B = 'main';
const w = new Worker(code, { eval: true });
w.on('message', (m) => {
  if (m !== 'ready') return console.log(m);
  // (after the start of the worker)
  process.chdir(os.tmpdir());
  process.env.EP9_C = 'late';
  w.postMessage(process.cwd());
});
w.on('exit', (c) => {
  console.log('exit', c, process.title, process.env.EP9_A, process.env.EP9_B, process.cwd() === from);
  process.chdir(from);
  new Worker("require('worker_threads').parentPort.postMessage(process.cwd())", { eval: true })
    .on('message', (folder) => console.log(folder === path.resolve(from)));
});
