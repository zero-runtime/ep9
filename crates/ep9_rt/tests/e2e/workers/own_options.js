// stress-every: 20
// The options of node in a worker: those of its parent, or those of its own `execArgv` and NODE_OPTIONS. The options of
// the whole process stay.
// node: 24.22.1
'use strict';
const { Worker, isMainThread, workerData } = require('worker_threads'), { spawnSync } = require('child_process');
const X = './lib/pre_x.cjs', Y = './lib/pre_y.mjs';
const run = (code, options) => new Promise((done) => {
  const w = new Worker(code, options);
  w.on('message', (m) => console.log('message', m)); w.on('error', (e) => console.log('error', e.name, e.message.slice(0, 40))); w.on('exit', done);
});
if (!isMainThread) {
  console.log(workerData, JSON.stringify(process.execArgv), Error.stackTraceLimit, process.noDeprecation, process._preload_modules);
  new Promise((_, no) => no(new Error('nobody has me')));
} else if (process.argv[2] !== 'inner') {
  const args = ['--stack-trace-limit=5', '--no-deprecation', '-r', X, '--unhandled-rejections=none', __filename, 'inner'];
  const r = spawnSync(process.execPath, args, { cwd: __dirname, encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '' } });
  print(r.status, r.stdout.replaceAll('\r', ''), r.stderr);
} else {
  (async () => {
    const env = { ...process.env }, rows = {
      plain: {}, env: { env }, 'NODE_OPTIONS': { env: { ...env, NODE_OPTIONS: '--unhandled-rejections=throw' } }, none: { execArgv: [] },
      own: { execArgv: ['--no-deprecation', '--import', Y, '--unhandled-rejections=warn', '--no-warnings'] },
      both: { env: { ...env, NODE_OPTIONS: `-r ${X}` }, execArgv: ['--unhandled-rejections=none'] },
    };
    for (const [name, o] of Object.entries(rows)) console.log('exit', await run(__filename, { ...o, workerData: name }));
    const quiet = '--no-warnings', esm = "import { parentPort } from 'worker_threads'; const a: string = 'es'; parentPort.postMessage(a);";
    const cjs = "const { parentPort } = require('worker_threads'); const a: string = 'common'; parentPort.postMessage(a);";
    for (const code of [esm, cjs]) for (const kind of [[], ['--input-type=module-typescript'], ['--input-type=commonjs-typescript'], ['--input-type=commonjs'], ['--no-strip-types']]) {
      if (code === cjs && kind[0]?.includes('module-')) continue;
      console.log(kind.join(), 'exit', await run(code, { eval: true, execArgv: [quiet, ...kind] }));
    }
  })();
}
