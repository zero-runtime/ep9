// node:child_process: replaced public hooks (exports.execFile, ChildProcess.prototype.{spawn,kill,emit},
// process.nextTick, process.stderr.write, _handle.onexit, Buffer.prototype.toString).
// node: 24.22.1
// stress-every: 400
'use strict';
const cp = require('child_process');
const util = require('util');
const prog = require('./lib/program');

(async () => {
  // 1. exports.execFile replaced -> observed by cp.exec AND promisify(cp.exec)
  {
    const orig = cp.execFile;
    let calls = 0;
    cp.execFile = function (...a) { calls++; return orig.apply(this, a); };
    await new Promise((res) => cp.exec('echo hook1', () => res()));
    const r = await util.promisify(cp.exec)('echo hook2');
    cp.execFile = orig;
    console.log('hook execFile:', calls, r.stdout.trim());
  }

  // 2. ChildProcess.prototype.spawn replaced -> observed by cp.spawn with normalized options
  {
    const orig = cp.ChildProcess.prototype.spawn;
    let seen = null;
    cp.ChildProcess.prototype.spawn = function (opts) {
      seen = [typeof opts.file, Array.isArray(opts.args), Array.isArray(opts.envPairs), typeof opts.detached, typeof opts.windowsHide, typeof opts.windowsVerbatimArguments];
      return orig.call(this, opts);
    };
    const c = cp.spawn(process.execPath, [...prog, '-e', '']);
    await new Promise((r) => c.on('close', r));
    cp.ChildProcess.prototype.spawn = orig;
    console.log('hook cp.spawn:', seen.join(','));
  }

  // 3. ChildProcess.prototype.kill replaced -> observed by [Symbol.dispose], timeout, and signal
  {
    const orig = cp.ChildProcess.prototype.kill;
    const calls = [];
    cp.ChildProcess.prototype.kill = function (sig) {
      calls.push(sig === undefined ? 'undef' : sig);
      return orig.call(this, sig);
    };
    const c1 = cp.spawn(process.execPath, [...prog, '-e', 'setTimeout(() => {}, 30000)']);
    await new Promise((r) => c1.on('spawn', r));
    c1[Symbol.dispose]();
    c1[Symbol.dispose](); // already killed -> no second call
    await new Promise((r) => c1.on('close', r));

    const ac = new AbortController();
    const c2 = cp.spawn(process.execPath, [...prog, '-e', 'setTimeout(() => {}, 30000)'], { signal: ac.signal, killSignal: 'SIGKILL' });
    c2.on('error', () => {});
    await new Promise((r) => c2.on('spawn', r));
    ac.abort('bye');
    await new Promise((r) => c2.on('close', r));

    cp.ChildProcess.prototype.kill = orig;
    console.log('hook cp.kill:', calls.length, calls[0], typeof calls[1]);
  }

  // 4. ChildProcess.prototype.emit replaced
  {
    const orig = cp.ChildProcess.prototype.emit;
    const evs = [];
    cp.ChildProcess.prototype.emit = function (ev, ...a) {
      evs.push(ev);
      return orig.call(this, ev, ...a);
    };
    const c = cp.spawn(process.execPath, [...prog, '-e', '']);
    await new Promise((r) => c.on('close', r));
    cp.ChildProcess.prototype.emit = orig;
    console.log('hook cp.emit:', evs.includes('spawn'), evs.includes('exit'), evs.includes('close'));
  }

  // 5. process.nextTick replaced
  {
    const orig = process.nextTick;
    let ntCalls = 0;
    process.nextTick = function (...a) { ntCalls++; return orig.apply(this, a); };
    const c = cp.spawn(process.execPath, [...prog, '-e', '']);
    await new Promise((r) => c.on('close', r));
    process.nextTick = orig;
    console.log('hook nextTick:', ntCalls >= 2);
  }

  // 6. process.stderr.write replaced -> observed by execFileSync / execSync when !options.stdio
  {
    const orig = process.stderr.write;
    const chunks = [];
    process.stderr.write = function (chunk) { chunks.push(chunk.toString()); return true; };
    cp.execFileSync(process.execPath, [...prog, '-e', 'process.stderr.write("err_hook")']);
    cp.execSync(`"${process.execPath}" ${prog.join(' ')} -e "process.stderr.write('err_hook2')"`);
    process.stderr.write = orig;
    console.log('hook stderr.write:', JSON.stringify(chunks));
  }

  // 7. _handle.onexit wrapper observed
  {
    let wrapped = null;
    const c = cp.spawn(process.execPath, [...prog, '-e', 'process.exit(4)']);
    const orig = c._handle.onexit;
    c._handle.onexit = function (code, sig) {
      wrapped = [code, sig];
      return orig.call(this, code, sig);
    };
    await new Promise((r) => c.on('close', r));
    console.log('hook onexit:', JSON.stringify(wrapped));
  }

  // 8. Buffer.prototype.toString replaced -> observed by spawnSync({ encoding: 'utf8' })
  {
    const orig = Buffer.prototype.toString;
    let hits = 0;
    Buffer.prototype.toString = function (...a) { hits++; return 'OVERRIDDEN:' + orig.apply(this, a); };
    const r = cp.spawnSync(process.execPath, [...prog, '-e', 'process.stdout.write("hi")'], { encoding: 'utf8' });
    Buffer.prototype.toString = orig;
    console.log('hook buf.toString:', hits >= 1, r.stdout);
  }

  // 9. _handle.spawn replaced during observable setup (spawnargs setter) is NOT skipped
  const UV_ENOENT = process.platform === 'win32' ? -4058 : -2;
  {
    let hooked = 0;
    Object.defineProperty(cp.ChildProcess.prototype, 'spawnargs', {
      configurable: true,
      set(v) {
        Object.defineProperty(this, 'spawnargs', { value: v, writable: true, enumerable: true, configurable: true });
        if (this._handle) {
          this._handle.spawn = function () {
            hooked++;
            return UV_ENOENT;
          };
        }
      },
    });
    const c = cp.spawn('ep9-hooked-handle-spawn', ['a1'], { stdio: 'ignore' });
    delete cp.ChildProcess.prototype.spawnargs;
    const closed = new Promise((res) => c.on('close', res));
    const err = await new Promise((res) => c.on('error', res));
    await closed;
    console.log('hook handle.spawn:', hooked, err.code);
  }

  // 10. Single-read accessor on _handle.spawn that replaces itself on first read is invoked once
  {
    let reads = 0;
    const c = new cp.ChildProcess();
    const h = c._handle;
    const orig = h.spawn;
    Object.defineProperty(h, 'spawn', {
      configurable: true,
      get() {
        reads++;
        Object.defineProperty(h, 'spawn', { value: orig, writable: true, configurable: true });
        return () => UV_ENOENT;
      },
    });
    const closed = new Promise((res) => c.on('close', res));
    const errP = new Promise((res) => c.on('error', res));
    c.spawn({ file: 'ep9-single-read', args: ['ep9-single-read'], stdio: 'ignore' });
    const err = await errP;
    await closed;
    console.log('hook singleRead spawn:', reads, err.code);
  }
})();
