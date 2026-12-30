// Regression tests for sr-fs-promises review fixes (all 19 defects, cross-platform).
// node: 24.22.1
// stress-every: 30
'use strict';
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

const isWin = process.platform === 'win32';
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-rev-'));
const p = (...parts) => path.join(tmp, ...parts);
const norm = (s) => String(s).split(tmp).join('<TMP>').replace(/\\/g, '/');
const cbWait = (fn) => new Promise((r) => fn((...a) => r(a)));
const nextFd = () => {
  const fd = fs.openSync(p('hello.txt'), 'r');
  fs.closeSync(fd);
  return fd;
};
const catchUncaughtOnce = (trigger) =>
  new Promise((resolve) => {
    const caught = [];
    let settled = false;
    let settleTimer;
    let capTimer;
    const finish = () => {
      clearTimeout(settleTimer);
      clearTimeout(capTimer);
      process.removeListener('uncaughtException', onErr);
      resolve(caught);
    };
    const onErr = (e) => {
      caught.push(e && e.message ? e.message : String(e));
      if (!settled) {
        settled = true;
        setImmediate(() => {
          settleTimer = setTimeout(finish, 20);
        });
      }
    };
    capTimer = setTimeout(finish, 5000);
    process.on('uncaughtException', onErr);
    trigger();
  });

(async () => {
  fs.writeFileSync(p('hello.txt'), 'hello world');
  fs.mkdirSync(p('sub/deep'), { recursive: true });
  fs.writeFileSync(p('sub/a.txt'), 'a');
  fs.writeFileSync(p('sub/deep/b.txt'), 'b');

  // 1. Callback throwing is delivered ONCE (never caught and re-delivered).
  {
    const counts = [];
    for (const [name, run] of [
      ['stat', (cb) => fs.stat(p('hello.txt'), cb)],
      ['readFile', (cb) => fs.readFile(p('hello.txt'), 'utf8', cb)],
      ['exists', (cb) => fs.exists(p('hello.txt'), cb)],
      ['writeFile', (cb) => fs.writeFile(p('cb1.txt'), 'x', cb)],
      ['access', (cb) => fs.access(p('hello.txt'), cb)],
    ]) {
      let n = 0;
      const errs = await catchUncaughtOnce(() => {
        run(() => {
          n++;
          throw new Error('boom-' + name);
        });
      });
      counts.push(`${name}:${n}:${errs.length}`);
    }
    console.log('1 cb-throw-once:', counts.join(' '));
  }

  // 2. Frozen Error in async rejection (capture_stack_trace must not leave pending exception).
  {
    const orig = Buffer.prototype.toString;
    const frozen1 = Object.freeze(new Error('frozen-rf'));
    let r1;
    Buffer.prototype.toString = () => { throw frozen1; };
    try {
      await fsp.readFile(p('hello.txt'), 'hex');
      r1 = 'OK';
    } catch (e) {
      r1 = (e === frozen1) + ':' + e.message;
    } finally {
      Buffer.prototype.toString = orig;
    }

    const f2 = p('frozen-wf.txt');
    const frozen2 = Object.freeze(new Error('frozen-wf'));
    let reads = 0;
    const sig = { get aborted() { if (++reads >= 2) throw frozen2; return false; } };
    const fd0 = nextFd();
    let r2;
    try {
      await fsp.writeFile(f2, 'x', { signal: sig });
      r2 = 'OK';
    } catch (e) {
      r2 = (e === frozen2) + ':' + e.message;
    }
    const fd1 = nextFd();
    fs.unlinkSync(f2);
    console.log('2 frozen-err:', r1, r2, isWin || fd1 === fd0);
  }

  // 3. Array.prototype[2..9] OOB getters/setters never hit by internal state records.
  {
    const fd = fs.openSync(p('hello.txt'), 'r');
    const ac = new AbortController();
    const d1 = p('ap-');
    const f3 = p('ap-iter.txt');
    const miss3 = p('ap-missing');
    const hello3 = p('hello.txt');
    let mk1, mk2, r1, r2, r3, r4;
    Object.defineProperty(Array.prototype, 2, { configurable: true, get() { throw new Error('g2'); } });
    Object.defineProperty(Array.prototype, 3, { configurable: true, get() { throw new Error('g3'); } });
    Array.prototype[4] = 'hex';
    Object.defineProperty(Array.prototype, 6, { configurable: true, get() { return 'P6'; }, set() { throw new Error('s6'); } });
    Object.defineProperty(Array.prototype, 7, { configurable: true, get() { return 'P7'; }, set() { throw new Error('s7'); } });
    Array.prototype[8] = false;
    Array.prototype[9] = 'P9';
    try {
      mk1 = await new Promise((r, j) => fs.mkdtemp(d1, (e, v) => (e ? j(e) : r(v))));
      mk2 = await fsp.mkdtemp(d1);
      r1 = await new Promise((r) => fs.readFile(fd, (e, d) => r(e ? e.code : d.toString('utf8'))));
      const pr = fsp.readFile(hello3, { encoding: 'utf8', signal: ac.signal });
      ac.abort('stop');
      r2 = await pr.then(() => 'OK', (e) => e.name + ':' + e.cause);
      r3 = await fsp.writeFile(f3, (async function* () { yield 'ok'; })()).then(() => 'OK', (e) => e.message);
      r4 = await fsp.stat(miss3).then(() => 'OK', (e) => e.code);
    } finally {
      for (const k of [2, 3, 4, 6, 7, 8, 9]) delete Array.prototype[k];
      fs.closeSync(fd);
    }
    fs.rmSync(mk1, { recursive: true, force: true });
    fs.rmSync(mk2, { recursive: true, force: true });
    fs.rmSync(f3, { force: true });
    console.log('3 array-proto:', mk1.startsWith(d1), mk2.startsWith(d1), r1, r2, r3, r4);
  }

  // 4. process.reallyExit intercepting exit while async promise/callback ops are pending.
  {
    const origRE = process.reallyExit;
    let intercepted = false;
    let pStat, exVal, rdVal;
    process.reallyExit = () => { intercepted = true; };
    try {
      const p1 = fsp.stat(p('hello.txt'));
      const p2 = new Promise((r) => fs.exists(p('hello.txt'), r));
      const fd = fs.openSync(p('hello.txt'), 'r');
      const p3 = new Promise((r) =>
        fs.read(fd, Buffer.alloc(5), 0, 5, 0, (e, n, b) => {
          fs.closeSync(fd);
          r(e ? e.code : n + ':' + b.toString('utf8'));
        }),
      );
      process.exit(0);
      pStat = (await p1).size;
      exVal = await p2;
      rdVal = await p3;
    } finally {
      process.reallyExit = origRE;
      process._exiting = false;
    }
    console.log('4 reallyExit:', intercepted, pStat, exVal, rdVal);
  }

  // 5. WriteIterableFlow: sync next() throw FD leak, empty+sync throw (no spurious return), throw undefined.
  {
    const f1 = p('it1.txt');
    function* g1() { yield 'first'; throw new Error('sync-next-2'); }
    const fd0 = nextFd();
    const r1 = await fsp.writeFile(f1, g1()).then(() => 'OK', (e) => e.message);
    const fd1 = nextFd();
    fs.unlinkSync(f1);

    const f2 = p('it2.txt');
    let retCalled = false;
    let step = 0;
    const it2 = {
      [Symbol.asyncIterator]() { return this; },
      next() {
        if (++step === 1) return Promise.resolve({ value: '', done: false });
        throw new Error('after-empty');
      },
      return() { retCalled = true; return Promise.resolve({ value: undefined, done: true }); },
    };
    const r2 = await fsp.writeFile(f2, it2).then(() => 'OK', (e) => e.message);
    const fd2 = nextFd();
    fs.unlinkSync(f2);

    const f3 = p('it3.txt');
    async function* g3() { yield 'a'; throw undefined; }
    const r3 = await fsp.writeFile(f3, g3()).then(() => 'RESOLVED', (e) => 'REJECTED:' + String(e));
    fs.unlinkSync(f3);

    console.log('5 iter-flow:', r1, r2, retCalled, r3, isWin || (fd1 === fd0 && fd2 === fd0));
  }

  // 6. Post-open readFile / writeFile signal throw closes fd cleanly.
  {
    const f = p('sig-leak.txt');
    fs.writeFileSync(f, 'abc');
    let n1 = 0;
    const s1 = { get aborted() { if (++n1 >= 2) throw new Error('rf-abort'); return false; } };
    const fd0 = nextFd();
    const r1 = await fsp.readFile(f, { signal: s1 }).then(() => 'OK', (e) => e.message);
    const fd1 = nextFd();
    let n2 = 0;
    const s2 = { get aborted() { return ++n2 >= 2; }, get reason() { throw new Error('wf-reason'); } };
    const r2 = await fsp.writeFile(f, 'xyz', { signal: s2 }).then(() => 'OK', (e) => e.message);
    const fd2 = nextFd();
    fs.unlinkSync(f);
    console.log('6 post-open-fd:', r1, r2, isWin || (fd1 === fd0 && fd2 === fd0));
  }

  // 7. BigInt position > MAX_SAFE_INTEGER in FileHandle.read (no f64 truncation).
  {
    const fh = await fsp.open(p('hello.txt'), 'r');
    const pos = 2n ** 54n + 1n;
    const res = await fh.read(Buffer.alloc(4), 0, 4, pos);
    await fh.close();
    console.log('7 bigint-pos:', res.bytesRead);
  }

  // 8. Array-shaped URL in fsp.readdir({ recursive: true }) does not corrupt input array.
  {
    const u = pathToFileURL(p('sub'));
    const arrUrl = ['KEEP'];
    arrUrl.href = u.href;
    arrUrl.protocol = u.protocol;
    arrUrl.hostname = u.hostname;
    arrUrl.pathname = u.pathname;
    const entries = await fsp.readdir(arrUrl, { recursive: true });
    console.log('8 array-url-readdir:', arrUrl.length, arrUrl[0], entries !== arrUrl, entries.map(norm).sort().join(','));
  }

  // 9. Post-warm Buffer.prototype.toString & Buffer.from replacement (no stale cache).
  {
    // Warm fast paths first
    await fsp.readFile(p('hello.txt'), 'utf8');
    await fsp.writeFile(p('warm.txt'), 'hi');

    const origToStr = Buffer.prototype.toString;
    let toStrHit = 0;
    Buffer.prototype.toString = function (enc) {
      toStrHit++;
      return origToStr.call(this, enc) + '!';
    };
    let rfVal;
    try {
      rfVal = await fsp.readFile(p('hello.txt'), 'utf8');
    } finally {
      Buffer.prototype.toString = origToStr;
    }

    const origFrom = Buffer.from;
    let fromHit = 0;
    Buffer.from = function (...args) {
      fromHit++;
      return origFrom.apply(this, args);
    };
    try {
      await fsp.writeFile(p('warm.txt'), 'hey');
    } finally {
      Buffer.from = origFrom;
    }
    console.log('9 buffer-patch:', rfVal, toStrHit > 0, fromHit > 0);
  }

  // 10. Replaced fs.write gets 6 args (with null position) & getter-time fs.* replacement works.
  {
    const origWrite = fs.write;
    const origOpen = fs.open;
    let writeArgc = 0;
    let posIsNull = false;
    fs.write = function (...a) {
      writeArgc = a.length;
      posIsNull = a[4] === null;
      return origWrite.apply(this, a);
    };
    try {
      await cbWait((cb) => fs.writeFile(p('rep-w.txt'), Buffer.from('ab'), cb));
    } finally {
      fs.write = origWrite;
    }

    let openHit = 0;
    let writeHit = 0;
    const opts = {
      get encoding() {
        fs.open = function (...a) {
          openHit++;
          return origOpen.apply(this, a);
        };
        return 'utf8';
      },
      get mode() {
        fs.write = function (...a) {
          writeHit++;
          return origWrite.apply(this, a);
        };
        return 0o666;
      },
    };
    try {
      await cbWait((cb) => fs.writeFile(p('rep-g.txt'), 'cd', opts, cb));
    } finally {
      fs.open = origOpen;
      fs.write = origWrite;
    }

    const origFtrunc = fs.ftruncateSync;
    let ftruncHit = 0;
    const ftrFile = p('rep-tr.txt');
    fs.writeFileSync(ftrFile, '123456');
    const u = pathToFileURL(ftrFile);
    const urlObj = new Proxy(u, {
      get(t, k) {
        if (k === 'href') {
          fs.ftruncateSync = function (...a) {
            ftruncHit++;
            return origFtrunc.apply(this, a);
          };
        }
        const v = Reflect.get(t, k, t);
        return typeof v === 'function' ? v.bind(t) : v;
      },
    });
    try {
      fs.truncateSync(urlObj, 2);
    } finally {
      fs.ftruncateSync = origFtrunc;
    }
    console.log('10 replaced-args-getters:', writeArgc, posIsNull, openHit, writeHit, ftruncHit, fs.readFileSync(ftrFile, 'utf8'));
  }

  // 11. rm with URL passes string path to replaced fs.lstat; non-callable isDirectory rejects (never hangs).
  {
    const origLstat = fs.lstat;
    let seenType = '';
    const f = p('rm-url.txt');
    fs.writeFileSync(f, 'x');
    fs.lstat = function (arg, cb) {
      seenType = typeof arg;
      return origLstat.call(this, arg, cb);
    };
    try {
      await fsp.rm(pathToFileURL(f));
    } finally {
      fs.lstat = origLstat;
    }

    const f2 = p('rm-badstat.txt');
    fs.writeFileSync(f2, 'x');
    fs.lstat = function (_arg, cb) { cb(null, { isDirectory: 123 }); };
    let badErr;
    try {
      badErr = await fsp.rm(f2).then(() => 'OK', (e) => e.name);
    } finally {
      fs.lstat = origLstat;
    }
    fs.rmSync(f2, { force: true });
    console.log('11 rm-url-lstat:', seenType, badErr);
  }

  // 12. FileHandle private brand survives mutating FileHandle.isFileHandle; nextTick patch honored.
  {
    const fh = await fsp.open(p('hello.txt'), 'r');
    const origCheck = fh.constructor.isFileHandle;
    fh.constructor.isFileHandle = () => false;
    let fhText;
    try {
      fhText = await fsp.readFile(fh, 'utf8');
    } finally {
      fh.constructor.isFileHandle = origCheck;
      await fh.close();
    }

    const origNT = process.nextTick;
    let ntHit = 0;
    process.nextTick = function (...a) {
      ntHit++;
      return origNT.apply(this, a);
    };
    const fd = fs.openSync(p('hello.txt'), 'r');
    try {
      await cbWait((cb) => fs.read(fd, Buffer.alloc(4), 0, 0, 0, cb));
    } finally {
      process.nextTick = origNT;
      fs.closeSync(fd);
    }
    console.log('12 fh-brand-nt:', fhText, ntHit > 0);
  }

  // 13. Proxy(Array) ToLength, Utf8Stream(), StatFs Reflect.construct, _toUnixTimestamp, symlink 4-arg, Windows fchown/chdir.
  {
    const fd = fs.openSync(p('hello.txt'), 'r');
    const prx1 = new Proxy([123], {
      get(t, k, r) { return k === 'length' ? '1' : Reflect.get(t, k, r); },
    });
    const prx2 = new Proxy([], {
      get(t, k, r) { return k === 'length' ? Symbol('s') : Reflect.get(t, k, r); },
    });
    let prxErr1, prxErr2;
    try { fs.readvSync(fd, prx1, 0); prxErr1 = 'OK'; } catch (e) { prxErr1 = e.code; }
    try { fs.readvSync(fd, prx2, 0); prxErr2 = 'OK'; } catch (e) { prxErr2 = e.name; }
    fs.closeSync(fd);

    let utf8Err;
    try { fs.Utf8Stream(); utf8Err = 'OK'; } catch (e) { utf8Err = e.name; }

    const sfs = fs.statfsSync(tmp);
    const fakeNT = Object.assign(function () {}, { prototype: 123 });
    const inst = Reflect.construct(sfs.constructor, [1, 2, 3, 4, 5, 6, 7, 8], fakeNT);

    const ts = fs._toUnixTimestamp(100, Symbol('ignored'));

    let symErr;
    try { fs.symlink(123, 456, 'file', 'not-a-fn'); symErr = 'OK'; }
    catch (e) { symErr = e.code + ':' + e.message.includes('"target"'); }

    let fchownOk;
    try { fs.fchownSync(999999, 0, 0); fchownOk = isWin; }
    catch (e) { fchownOk = !isWin && e.code === 'EBADF'; }

    // Async relative ops across process.chdir (realpath on all OSes; readdir on Windows)
    const origCwd = process.cwd();
    const other = p('other-cwd');
    fs.mkdirSync(other);
    process.chdir(p('sub'));
    let rpOk, rdOk;
    try {
      const rpProm = cbWait((cb) => fs.realpath('a.txt', cb));
      const rdProm = isWin ? fsp.readdir('.') : Promise.resolve([]);
      const rdCbProm = isWin ? cbWait((cb) => fs.readdir('.', cb)) : Promise.resolve([null, []]);
      process.chdir(other);
      const [rpE, rpVal] = await rpProm;
      const rootReal = fs.realpathSync('/');
      const [rpRootE, rpRootVal] = await cbWait((cb) => fs.realpath.native('/', cb));
      const rpPromRoot = await fsp.realpath('/');
      rpOk = !rpE && rpVal.endsWith('a.txt') && !rpRootE && rpRootVal === rootReal && rpPromRoot === rootReal;
      const rdRes = await rdProm;
      const [rdCbE, rdCbRes] = await rdCbProm;
      rdOk = !isWin || (
        rdRes.slice().sort().join(',') === 'a.txt,deep' &&
        !rdCbE && rdCbRes.slice().sort().join(',') === 'a.txt,deep'
      );
    } finally {
      process.chdir(origCwd);
    }

    console.log(
      '13 edges:',
      prxErr1,
      prxErr2,
      utf8Err,
      Object.getPrototypeOf(inst) === Object.prototype,
      ts,
      symErr,
      fchownOk,
      rpOk,
      rdOk,
    );
  }

  // 14. Early-mode detached DataView & rimraf deferral, plus fsp.writeFile post-open options.signal/encoding.
  {
    const ab = new ArrayBuffer(4);
    const dv = new DataView(ab);
    let exitSeen = false;
    let reallySeen = false;
    let cbHit = 0;
    const unc = [];
    const origRE = process.reallyExit;
    const onExit = () => { exitSeen = true; };
    const done1 = new Promise((resolve) => {
      let settled = false;
      const onUnc = (e) => {
        unc.push((exitSeen && reallySeen) + ':' + e.name);
        if (!settled) {
          settled = true;
          setImmediate(() =>
            setTimeout(() => {
              process.removeListener('uncaughtException', onUnc);
              resolve();
            }, 20)
          );
        }
      };
      process.on('uncaughtException', onUnc);
    });
    process.on('exit', onExit);
    process.reallyExit = () => { reallySeen = true; };
    fs.writeFile(p('early-dv.txt'), dv, () => { cbHit++; });
    ab.transfer();
    process.exit(0);
    process.reallyExit = origRE;
    process.removeListener('exit', onExit);
    await done1;

    const dir = p('early-rm');
    fs.mkdirSync(dir);
    fs.writeFileSync(path.join(dir, 'k.txt'), 'k');
    let existedAtExit = false;
    const origLstat = fs.lstat;
    const origRE2 = process.reallyExit;
    let triggered = false;
    fs.lstat = (target, cb) => origLstat(target, (e, st) => {
      cb(e, st);
      if (!triggered) {
        triggered = true;
        process.reallyExit = () => { existedAtExit = fs.existsSync(path.join(dir, 'k.txt')); };
        process.exit(0);
        process.reallyExit = origRE2;
      }
    });
    try {
      await new Promise((r, j) => fs.rm(dir, { recursive: true }, (e) => (e ? j(e) : r())));
    } finally {
      fs.lstat = origLstat;
      process.reallyExit = origRE2;
    }

    const ac = new AbortController();
    ac.abort(new Error('late-abort'));
    const fd0 = nextFd();
    let lateSigHit = false;
    const optsSig = {
      get signal() { return lateSigHit ? ac.signal : undefined; },
      get mode() { lateSigHit = true; return 0o666; },
    };
    const rSig = await fsp.writeFile(p('late-sig.txt'), Buffer.from('abc'), optsSig)
      .then(() => 'OK', (e) => e.name + ':' + (e.cause && e.cause.message));
    const fd1 = nextFd();

    let lateIterHit = false;
    const optsIter = {
      get signal() { return lateIterHit ? ac.signal : undefined; },
      get mode() { lateIterHit = true; return 0o666; },
    };
    const rIter = await fsp.writeFile(p('late-iter.txt'), ['abc'], optsIter)
      .then(() => 'OK', (e) => e.name + ':' + (e.cause && e.cause.message));
    const fd2 = nextFd();

    let postEnc = false;
    const optsEnc = {
      get encoding() { if (postEnc) throw new Error('enc-after-open'); return 'utf8'; },
      get mode() { postEnc = true; return 0o666; },
    };
    const rEnc = await fsp.writeFile(p('late-enc.txt'), Buffer.from('abc'), optsEnc)
      .then(() => 'OK', (e) => e.message);

    let postIterEnc = false;
    const optsIterEnc = {
      get encoding() { if (postIterEnc) throw new Error('iter-enc-after-open'); return 'utf8'; },
      get mode() { postIterEnc = true; return 0o666; },
    };
    const rIterEnc = await fsp.writeFile(p('late-ienc.txt'), ['abc'], optsIterEnc)
      .then(() => 'OK', (e) => e.message);

    console.log(
      '14 codex-review:',
      exitSeen,
      reallySeen,
      cbHit,
      unc.join(','),
      existedAtExit,
      fs.existsSync(dir),
      rSig,
      isWin || fd1 === fd0,
      rIter,
      isWin || fd2 === fd0,
      rEnc,
      rIterEnc,
    );
  }

  fs.rmSync(tmp, { recursive: true, force: true });
})();
