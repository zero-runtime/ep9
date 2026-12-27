// stress-every: 1000
// What a worker gets from its parent, and what the parent sees of it.
const { Worker, isMainThread, threadId, threadName, parentPort, workerData, resourceLimits, setEnvironmentData } = require('worker_threads');
const { show, HEAD } = require('./lib/run.js');

(async () => {
  console.log(isMainThread, threadId, JSON.stringify(threadName), parentPort, workerData, resourceLimits);
  await show('facts', `${HEAD} const w = require('worker_threads');
    p.postMessage([w.isMainThread, w.isInternalThread, w.threadId, w.threadName, w.workerData === undefined, Object.keys(w).length]);`);
  await show('data', `${HEAD} p.postMessage([d.m.get('k'), d.s.has(1), d.d.getTime(), d.r.flags, d.n === d, String(d.b), d.u[1]])`, {
    workerData: (() => {
      const o = { m: new Map([['k', 'v']]), s: new Set([1]), d: new Date(5), r: /x/gi, b: 7n, u: new Uint16Array([1, 2]) };
      o.n = o;
      return o;
    })(),
  });
  await show('argv', `${HEAD} p.postMessage([process.argv.slice(1), __filename, __dirname, require.main === module, module.id])`, {
    argv: [1, 'b', null],
  });
  await show('execArgv', `${HEAD} p.postMessage(process.execArgv)`, { execArgv: ['--no-warnings'] });
  await show('env', `${HEAD} process.env.NEW = 'x'; p.postMessage([Object.keys(process.env).sort(), process.env.A])`, {
    env: { A: 1, B: undefined },
  });
  process.env.EP9_WORKER_TEST = 'parent';
  await show('env copy', `${HEAD} const v = process.env.EP9_WORKER_TEST; process.env.EP9_WORKER_TEST = 'worker'; p.postMessage(v)`);
  console.log(process.env.EP9_WORKER_TEST);
  await show('name', `${HEAD} p.postMessage(require('worker_threads').threadName)`, { name: '  a b ' }, (w) => console.log(w.threadName));
  setEnvironmentData('k', { deep: [1] });
  setEnvironmentData('gone', 1);
  setEnvironmentData('gone', undefined);
  await show('environment data', `${HEAD} const { getEnvironmentData: g } = require('worker_threads'); p.postMessage([g('k'), g('gone') === undefined])`);
  await show('limits', `${HEAD} p.postMessage(require('worker_threads').resourceLimits)`, {
    resourceLimits: { maxYoungGenerationSizeMb: 8, maxOldGenerationSizeMb: 64, codeRangeSizeMb: 5, stackSizeMb: 4 },
  }, (w) => console.log(JSON.stringify(w.resourceLimits)));
  await show('process', `${HEAD}
    const r = [];
    for (const k of ['abort', 'chdir']) { try { process[k]('/'); } catch (e) { r.push(e.name, e.code, e.message, process[k].disabled); } }
    r.push(process.stdin.constructor.name, process.stdout.constructor.name, process.stdout.fd === undefined, process.stdout.writable);
    p.postMessage(r)`);
  await show('stdin has ended', `${HEAD} process.stdin.on('data', () => p.postMessage('data')).on('end', () => p.postMessage('end'))`);

  const w = new Worker(`${HEAD} p.once('message', (m) => { p.postMessage(m.toUpperCase()); })`, { eval: true });
  console.log(w instanceof require('events'), w.threadId > 0, w.threadName, w.stdin, Object.prototype.toString.call(w));
  process.once('worker', (x) => console.log('process event worker', x === w));
  w.postMessage('early');
  w.on('message', (m) => console.log('message', m));
  w.on('exit', (code) => {
    console.log('exit', code, w.threadId, w.threadName, JSON.stringify(w.resourceLimits));
    w.postMessage('late');
    w.ref();
    w.unref();
    w.terminate().then((v) => console.log('terminate after the end', v));
  });
})();
