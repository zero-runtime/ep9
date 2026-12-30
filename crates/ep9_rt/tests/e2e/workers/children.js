// stress-every: 300
// Child processes of a worker: their events, and what stays of them after the end of the worker.
const { show, HEAD } = require('./lib/run.js');
const node = JSON.stringify([...require('../node/lib/program'), '-e']);

const KIT = `${HEAD} const cp = require('child_process'), node = ${node};
  const child = (code) => cp.spawn(process.execPath, [...node, code]);
  const wait = "process.stdin.on('data', (t) => console.log('got ' + t)).on('end', () => console.log('end'));";`;

(async () => {
  await show('events', `${KIT} const c = child(wait); let out = '';
    c.stdout.on('data', (t) => { out += t; }); c.on('exit', (...a) => p.postMessage(a)).on('close', (...a) => p.postMessage([...a, out]));
    c.stdin.write('one'); c.stdout.once('data', () => c.stdin.end());`);
  await show('blocking', `${KIT} const r = cp.spawnSync(process.execPath, [...node, wait], { input: 'all' }); p.postMessage([r.status, String(r.stdout)]);`);
  await show('streams of the process', `${KIT} cp.spawnSync(process.execPath, [...node, "console.log('the child')"], { stdio: 'inherit' }); console.log('the worker');`);
  // The worker ends, its child runs on until its stdin closes.
  const after = (w) => w.once('message', () => w.terminate());
  await show('terminate', `${KIT} child(wait).on('spawn', () => p.postMessage('runs')).on('exit', () => p.postMessage('never'));`, {}, after);
  await show('exit', `${KIT} child(wait).on('spawn', () => process.exit(7)).on('exit', () => p.postMessage('never'));`);
  await show('error', `${KIT} child(wait).on('spawn', () => { throw new TypeError('of the worker'); });`);
  await show('unref', `${KIT} const c = child(wait); c.unref(); for (const s of c.stdio) s.unref();`);
})();
