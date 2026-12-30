// node:child_process: options Proxy/getter order, inherited env prototype keys, NODE_V8_COVERAGE,
// URL/Buffer cwd, maxBuffer: undefined, DEP0190, and AbortSignal edge cases.
// node: 24.22.1
// stress-every: 400
'use strict';
const cp = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { pathToFileURL } = require('url');
const prog = require('./lib/program');

// 1. Proxy trap order on options (spread semantics: own enumerable properties read once, inherited ignored)
{
  const log = [];
  const proto = { shell: true, encoding: 'hex' };
  const target = Object.create(proto);
  target.encoding = 'utf8';
  target.stdio = 'pipe';
  const proxy = new Proxy(target, {
    ownKeys(t) { log.push('ownKeys'); return Reflect.ownKeys(t); },
    getOwnPropertyDescriptor(t, k) { log.push('gopd:' + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); },
    get(t, k, r) { log.push('get:' + String(k)); return Reflect.get(t, k, r); },
  });
  const r = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdout.write("ok")'], proxy);
  console.log('proxy:', r.status, r.stdout, log.join(','));
}

// 2. Options getter runs once; inherited prototype option ignored
{
  let gets = 0;
  const opts = Object.create({ encoding: 'hex' });
  Object.defineProperty(opts, 'encoding', {
    enumerable: true,
    get() { gets++; return 'utf8'; },
  });
  const r = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdout.write("hi")'], opts);
  console.log('getterOnce:', gets, r.stdout);
}

// 3. options.env includes inherited enumerable prototype properties and propagates NODE_V8_COVERAGE
{
  const envProto = { EP9_INHERITED_ENV: 'from_proto' };
  const customEnv = Object.create(envProto);
  customEnv.EP9_OWN_ENV = 'from_own';
  customEnv.EP9_NUM = 42;
  customEnv.EP9_UNDEF = undefined;
  const origCov = process.env.NODE_V8_COVERAGE;
  const covDir = path.resolve(fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-cov-')));
  let r;
  try {
    process.env.NODE_V8_COVERAGE = covDir;
    r = cp.spawnSync(
      process.execPath,
      [...prog, '-e', 'console.log(JSON.stringify([process.env.EP9_OWN_ENV, process.env.EP9_INHERITED_ENV, process.env.EP9_NUM, process.env.EP9_UNDEF ?? null, process.env.NODE_V8_COVERAGE]))'],
      { env: customEnv, encoding: 'utf8' },
    );
  } finally {
    if (origCov === undefined) delete process.env.NODE_V8_COVERAGE;
    else process.env.NODE_V8_COVERAGE = origCov;
    fs.rmSync(covDir, { recursive: true, force: true, maxRetries: 3 });
  }
  const got = JSON.parse(r.stdout.trim());
  got[4] = got[4] === covDir;
  console.log('envProto:', JSON.stringify(got), 'mutatedCov:', customEnv.NODE_V8_COVERAGE === covDir);
}

// 4. cwd as Buffer and URL
{
  const rBuf = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdout.write(process.cwd())'], { cwd: Buffer.from(process.cwd()), encoding: 'utf8' });
  const rUrl = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdout.write(process.cwd())'], { cwd: pathToFileURL(process.cwd()), encoding: 'utf8' });
  console.log('cwd:', rBuf.stdout === process.cwd(), rUrl.stdout === process.cwd());
}

// 5. maxBuffer: undefined disables the default 1 MiB limit; encoding: 'buffer' / null / undefined
{
  const r = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdout.write("x".repeat(1200000))'], { maxBuffer: undefined, encoding: 'utf8' });
  console.log('maxBufUndef:', r.status, r.error, r.stdout.length);
  for (const enc of [undefined, null, 'buffer', 'utf8']) {
    const x = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdout.write("ab")'], { encoding: enc });
    console.log('enc:', String(enc), Buffer.isBuffer(x.stdout), typeof x.stdout);
  }
}

// 6. spawnSync input with Buffer, TypedArray, DataView
{
  const dv = new DataView(new Uint8Array([97, 98, 99]).buffer, 1, 2);
  const r1 = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdin.pipe(process.stdout)'], { input: dv, encoding: 'utf8' });
  const r2 = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdin.pipe(process.stdout)'], { input: new Uint8Array([120, 121]), encoding: 'utf8' });
  console.log('views:', r1.stdout, r2.stdout);
}

// 7. DEP0190 emitted once when passing args with shell: true
{
  const warns = [];
  const onWarn = (w) => { if (w.code === 'DEP0190') warns.push(w.code); };
  process.on('warning', onWarn);
  cp.spawnSync('echo', ['a'], { shell: true });
  cp.spawnSync('echo', ['b'], { shell: true });
  setImmediate(() => {
    process.off('warning', onWarn);
    console.log('dep0190:', warns.join(','));
  });
}

// 8. execFile maxBuffer: null triggers ERR_CHILD_PROCESS_STDIO_MAXBUFFER on stdout & stderr;
//    maxBuffer: undefined disables the limit.
// 9. execFile / promisify(execFile) preserves lone UTF-16 surrogates under encoding: 'utf16le'.
(async () => {
  const { promisify } = require('util');
  const pExecFile = promisify(cp.execFile);

  const outNull = await new Promise((res) => {
    cp.execFile(process.execPath, [...prog, '-e', 'process.stdout.write("abc")'], { maxBuffer: null }, (err, out) => {
      res([err ? err.code : 'OK', out]);
    });
  });
  const errNull = await new Promise((res) => {
    cp.execFile(process.execPath, [...prog, '-e', 'process.stderr.write("xyz")'], { maxBuffer: null }, (err, out, serr) => {
      res([err ? err.code : 'OK', out, serr]);
    });
  });
  const outUndef = await new Promise((res) => {
    cp.execFile(process.execPath, [...prog, '-e', 'process.stdout.write("ok")'], { maxBuffer: undefined }, (err, out) => {
      res([err ? err.code : 'OK', out]);
    });
  });
  console.log('efMaxBuf:', JSON.stringify(outNull), JSON.stringify(errNull), JSON.stringify(outUndef));

  const emitSurr = 'process.stdout.write(Buffer.from([0x00, 0xd8, 0x41, 0x00, 0x00, 0xdc]))';
  const cbUnits = await new Promise((res) => {
    cp.execFile(process.execPath, [...prog, '-e', emitSurr], { encoding: 'utf16le' }, (err, out) => {
      res(err ? err.code : Array.from(out, (_, i) => out.charCodeAt(i).toString(16)).join(','));
    });
  });
  const pRes = await pExecFile(process.execPath, [...prog, '-e', emitSurr], { encoding: 'utf16le' });
  const pUnits = Array.from(pRes.stdout, (_, i) => pRes.stdout.charCodeAt(i).toString(16)).join(',');
  console.log('utf16le:', cbUnits, pUnits);

  // 10. Oversized Proxy args length throws RangeError before iterating
  {
    let errName = 'none';
    try {
      const badArgs = new Proxy([], { get(t, k) { return k === 'length' ? 2 ** 32 : t[k]; } });
      cp.spawnSync(process.execPath, badArgs);
    } catch (e) {
      errName = e.name;
    }
    console.log('oversizedProxy:', errName);
  }

  // 11. Non-shell arg.toString() runs AFTER env snapshot (does not alter child's env)
  {
    delete process.env.EP9_ARG_ORDER_ENV;
    const argObj = { toString() { process.env.EP9_ARG_ORDER_ENV = 'late'; return 'v'; } };
    const r = cp.spawnSync(
      process.execPath,
      [...prog, '-e', 'process.stdout.write(String(process.env.EP9_ARG_ORDER_ENV))', argObj],
      { encoding: 'utf8' },
    );
    const after = process.env.EP9_ARG_ORDER_ENV;
    delete process.env.EP9_ARG_ORDER_ENV;
    console.log('argEnvOrder:', r.stdout, after);
  }
})();
