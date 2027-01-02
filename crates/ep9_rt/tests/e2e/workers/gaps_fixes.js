// stress-every: 200
// Regression tests for worker options, postMessageToThread transferList, pending question rejection, and stdout.destroy().
'use strict';
const { Worker, postMessageToThread } = require('node:worker_threads');
const { spawnSync } = require('node:child_process');

const runWorker = (code, opts) => new Promise((resolve) => {
  try {
    const w = new Worker(code, { eval: true, ...opts });
    let msg = null, err = null;
    w.on('message', (m) => { msg = m; });
    w.on('error', (e) => { err = e.code || e.name; });
    w.on('exit', (code) => resolve({ ok: true, code, msg, err }));
  } catch (e) {
    resolve({ ok: false, sync: true, code: e.code, msg: e.message });
  }
});

(async () => {
  // 1. Worker env.NODE_OPTIONS=--no-warnings without execArgv
  {
    const w = new Worker('process.emitWarning("should-suppress");', {
      eval: true,
      stderr: true,
      env: { ...process.env, NODE_OPTIONS: '--no-warnings' },
    });
    let se = '';
    w.stderr.on('data', (d) => { se += d; });
    const c = await new Promise((r) => w.on('exit', r));
    console.log('nowarn_no_execArgv:', c, se.includes('should-suppress'));
  }

  // 2. Worker env.NODE_OPTIONS=--tls-min-v1.3 without execArgv + split conflict with execArgv
  {
    const r1 = await runWorker(
      'const tls = require("node:tls"); require("node:worker_threads").parentPort.postMessage(tls.DEFAULT_MIN_VERSION);',
      { env: { ...process.env, NODE_OPTIONS: '--tls-min-v1.3' } },
    );
    console.log('tls_min_no_execArgv:', r1.ok, r1.msg);

    const r2 = await runWorker('', {
      env: { ...process.env, NODE_OPTIONS: '--tls-min-v1.3' },
      execArgv: ['--tls-max-v1.2'],
    });
    console.log('split_conflict:', r2.sync, r2.code, r2.msg);
  }

  // 3. Inherited NODE_OPTIONS does not overwrite parent explicit CLI --tls-cipher-list
  {
    const r = spawnSync(
      process.execPath,
      [
        '--tls-cipher-list=NEW_CIPHER',
        '-e',
        'const { Worker } = require("node:worker_threads"); const tls = require("node:tls"); console.log("main:" + tls.DEFAULT_CIPHERS); new Worker("console.log(\\"worker:\\" + require(\\"node:tls\\").DEFAULT_CIPHERS);", { eval: true, execArgv: [] });',
      ],
      { encoding: 'utf8', env: { ...process.env, NODE_OPTIONS: '--tls-cipher-list=OLD_CIPHER' } },
    );
    console.log('cli_vs_env_cipher:', r.status, r.stdout.trim().replaceAll('\r', '').replaceAll('\n', '|'));
  }

  // 4. postMessageToThread mutating transferList during getter must not detach Buffer.pool
  {
    const w = new Worker("process.on('workerMessage', () => {}); setInterval(() => {}, 1000);", { eval: true });
    await new Promise((r) => w.once('online', r));
    const ab1 = new ArrayBuffer(8);
    const poolBuf = Buffer.alloc(16);
    const poolAb = poolBuf.buffer;
    const tl = [ab1];
    const payload = { get x() { tl[0] = poolAb; return ab1; } };
    await postMessageToThread(w.threadId, payload, tl);
    console.log('pmtt_mut_tl:', ab1.detached, poolAb.detached);
    await w.terminate();
  }

  // 5. Pending getHeapStatistics() / cpuUsage() reject with ERR_WORKER_NOT_RUNNING on terminate
  {
    const w = new Worker('while (true) {}', { eval: true });
    const pHeap = w.getHeapStatistics().then(() => 'RES', (e) => 'REJ:' + e.code);
    const pCpu = w.cpuUsage().then(() => 'RES', (e) => 'REJ:' + e.code);
    const code = await w.terminate();
    console.log('pending_q:', code, await pHeap, await pCpu);
  }

  // 6. worker.stdout.destroy() inside 'readable' exits cleanly without hanging
  {
    const w = new Worker("process.stdout.write('hello');", { eval: true, stdout: true });
    w.stdout.on('readable', () => w.stdout.destroy());
    const code = await new Promise((r) => w.on('exit', r));
    console.log('stdout_destroy:', code);
  }
})();
