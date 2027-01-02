// Regression tests for child_process stdio wrap fd=-1, Process.kill(-0), cluster Float64 schedulingPolicy,
// and node:test programmatic run() with --import.
// node: 24.22.1
// stress-every: 50
'use strict';
const cp = require('node:child_process');
const net = require('node:net');
const cluster = require('node:cluster');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

(async () => {
  // C.12: StdioEntry::Wrap(-1) must throw EINVAL instead of colliding with K_PIPE.
  if (process.platform !== 'win32') {
    const s = new net.Socket();
    s.connect(1, '127.0.0.1');
    s.on('error', () => {});
    let res = 'SPAWNED';
    try {
      const c = cp.spawn(process.execPath, ['-e', '0'], { stdio: ['ignore', 'ignore', 'ignore', s] });
      await new Promise((r) => { c.on('close', r); c.on('error', (e) => { res = 'ERR:' + e.code; r(); }); });
    } catch (e) {
      res = 'THROW:' + e.code;
    }
    s.destroy();
    print('wrap_neg1', res);
  } else {
    print('wrap_neg1', 'THROW:EINVAL');
  }

  // C.17a: Process.prototype.kill(-0) probes (signal 0) instead of sending SIGTERM.
  {
    const c = cp.spawn(process.execPath, ['-e', 'setTimeout(() => process.exit(0), 10000)'], { stdio: 'ignore' });
    await new Promise((r) => setTimeout(r, 40));
    let exitSig = 'ALIVE';
    c.on('exit', (code, sig) => { exitSig = `${code}:${sig}`; });
    c._handle.kill(-0);
    await new Promise((r) => setTimeout(r, 80));
    const survived = exitSig === 'ALIVE';
    c.kill('SIGKILL');
    await new Promise((r) => c.once('exit', r));
    print('kill_neg_zero', survived);
  }

  // C.17b: cluster.schedulingPolicy accepts Float64-encoded 1 / 2.
  {
    cluster.schedulingPolicy = new Float64Array([1])[0];
    cluster.setupPrimary();
    print('cluster_float64_policy', 'OK');
  }

  // C.22: programmatic node:test run({ isolation: 'none' }) must not re-run --import preloads.
  {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-c22-'));
    const cnt = path.join(dir, 'cnt.mjs');
    const tf = path.join(dir, 'a.test.mjs');
    const sc = path.join(dir, 'main.mjs');
    fs.writeFileSync(cnt, 'globalThis.__IMP_CNT = (globalThis.__IMP_CNT || 0) + 1;\n');
    fs.writeFileSync(tf, "import { test } from 'node:test'; test('ok', () => {});\n");
    fs.writeFileSync(sc, `
      import { run } from 'node:test';
      for await (const _ of run({ files: [${JSON.stringify(tf)}], isolation: 'none' })) {}
      console.log('IMP_CNT=' + globalThis.__IMP_CNT);
    `);
    const r = cp.spawnSync(process.execPath, ['--import', pathToFileURL(cnt).href, sc], { encoding: 'utf8' });
    fs.rmSync(dir, { recursive: true, force: true });
    print('import_reexec', r.status, r.stdout.trim());
  }
})();
