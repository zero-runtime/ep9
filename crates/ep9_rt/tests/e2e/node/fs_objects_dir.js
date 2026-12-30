// stress-every: 20
// Dir & Dirent shape, opendirSync/opendir/promises.opendir, custom handles, replaced hooks,
// subclassing, concurrent queuing, recursive reading, and DirAsyncIterator edge cases.
'use strict';

const fs = require('node:fs');
const fsp = fs.promises;
const os = require('node:os');
const path = require('node:path');

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-dir-'));
const out = [];
const say = (tag, ...vals) => out.push([tag, ...vals].map(String).join(' '));

function descSummary(obj, key) {
  const d = Object.getOwnPropertyDescriptor(obj, key);
  if (!d) return 'missing';
  const kind = 'value' in d ? `val(${typeof d.value})` : `acc(${typeof d.get},${typeof d.set})`;
  return `${kind}:w=${!!d.writable},e=${!!d.enumerable},c=${!!d.configurable}`;
}

async function main() {
  // 1. Shape & descriptors on fs.Dir and Dir.prototype
  say('fs.Dir', descSummary(fs, 'Dir'));
  const protoKeys = Reflect.ownKeys(fs.Dir.prototype).map((k) =>
    typeof k === 'symbol' ? k.toString() : k,
  );
  say('Dir.proto.keys', protoKeys.join(','));
  say('iter===entries', fs.Dir.prototype[Symbol.asyncIterator] === fs.Dir.prototype.entries);
  say('Dir.len', fs.Dir.length, 'read.len', fs.Dir.prototype.read.length, 'close.len', fs.Dir.prototype.close.length);

  // Build test tree
  fs.mkdirSync(path.join(root, 'sub', 'deep'), { recursive: true });
  fs.writeFileSync(path.join(root, 'a.txt'), 'A');
  fs.writeFileSync(path.join(root, 'sub', 'b.txt'), 'B');
  fs.writeFileSync(path.join(root, 'sub', 'deep', 'c.txt'), 'C');

  // 2. opendirSync + Dir instance shape + readSync + closeSync + Symbol.dispose
  {
    const d = fs.opendirSync(root, { bufferSize: 1 });
    say('inst.keys', Reflect.ownKeys(d).length, d instanceof fs.Dir, d.path === root);
    const names = [];
    for (let e; (e = d.readSync()) !== null; ) {
      names.push(`${e.name}:${e.isDirectory() ? 'd' : 'f'}`);
    }
    say('sync.entries', names.sort().join(','));
    d.closeSync();
    // Closed errors: readSync throws, read(undefined) throws sync, read() rejects, dispose is no-op
    for (const [label, fn] of [
      ['closed.readSync', () => d.readSync()],
      ['closed.closeSync', () => d.closeSync()],
      ['closed.read(undef)', () => d.read(undefined)],
    ]) {
      try {
        fn();
        say(label, 'ok');
      } catch (e) {
        say(label, e.code);
      }
    }
    try {
      await d.read();
      say('closed.read()', 'ok');
    } catch (e) {
      say('closed.read()', e.code);
    }
    try {
      await d.close();
      say('closed.close()', 'ok');
    } catch (e) {
      say('closed.close()', e.code);
    }
    d[Symbol.dispose]();
    await d[Symbol.asyncDispose]();
    say('closed.dispose', 'ok');
  }

  // 3. Recursive opendirSync + buffer encoding
  {
    const d = fs.opendirSync(root, { recursive: true, bufferSize: 2 });
    const got = [];
    for (let e; (e = d.readSync()) !== null; ) {
      const rel = path.relative(root, path.join(e.parentPath, e.name)).replaceAll('\\', '/');
      got.push(`${rel}:${e.isDirectory() ? 'd' : 'f'}`);
    }
    d[Symbol.dispose]();
    say('recursive.sync', got.sort().join(','));

    const dBuf = fs.opendirSync(root, { encoding: 'buffer' });
    const first = dBuf.readSync();
    say('buf.enc', Buffer.isBuffer(first.name), Buffer.isBuffer(first.parentPath));
    dBuf.closeSync();
  }

  // 4. Custom Dir handle + subclass + replaced hooks (processReadResult, readSyncRecursive, close, closeSync)
  {
    const log = [];
    let reads = 0;
    const fakeHandle = {
      read(enc, bs) {
        log.push(`h.read:${enc}:${bs}`);
        reads++;
        if (reads === 1) return ['x', 1, 'y', 2];
        return null;
      },
      close() {
        log.push('h.close');
      },
    };
    class SubDir extends fs.Dir {
      constructor(h, p, o) {
        super(h, p, o);
        this.tag = 'sub';
      }
      processReadResult(p, res) {
        log.push(`prr:${res.length}`);
        return super.processReadResult(p, res);
      }
      readSyncRecursive(dirent) {
        log.push(`recur:${dirent.name}`);
      }
      closeSync() {
        log.push('sub.closeSync');
        return super.closeSync();
      }
    }
    const sd = new SubDir(fakeHandle, root, { bufferSize: 4, recursive: true });
    say('sub.inst', sd instanceof fs.Dir, sd instanceof SubDir, sd.tag);
    const e1 = sd.readSync();
    const e2 = sd.readSync();
    const e3 = sd.readSync();
    sd[Symbol.dispose]();
    say('sub.got', e1.name, e1.isFile(), e2.name, e2.isDirectory(), e3);
    say('sub.log', log.join('|'));
  }

  // 5. Overridden Dir.prototype.close (captured at construction) invoked by asyncDispose
  {
    const closedLog = [];
    const origProtoClose = fs.Dir.prototype.close;
    fs.Dir.prototype.close = function (cb) {
      closedLog.push('proto.close:' + typeof cb);
      return origProtoClose.call(this, cb);
    };
    let d;
    try {
      d = await fsp.opendir(root);
    } finally {
      fs.Dir.prototype.close = origProtoClose;
    }
    await d[Symbol.asyncDispose]();
    // Mutating instance .close AFTER construction does not affect bound closePromisified
    const d2 = await fsp.opendir(root);
    d2.close = () => {
      closedLog.push('late');
    };
    await d2[Symbol.asyncDispose]();
    say('asyncDispose.hook', closedLog.join(','));
  }

  // 6. Concurrent async read + queued read + queued close + sync refusal during active read
  {
    const d = await fsp.opendir(root, { bufferSize: 1 });
    const p1 = d.read();
    let syncErr = 'none';
    try {
      d.readSync();
    } catch (e) {
      syncErr = e.code;
    }
    let closeSyncErr = 'none';
    try {
      d.closeSync();
    } catch (e) {
      closeSyncErr = e.code;
    }
    const p2 = d.read();
    const pc = d.close();
    const [r1, r2] = await Promise.all([p1, p2, pc]);
    say('concurrent', syncErr, closeSyncErr, [r1 && r1.name, r2 && r2.name].filter(Boolean).sort().join(','));
  }

  // 7. DirAsyncIterator edge cases:
  //    a) return() BEFORE first next() does NOT close dir
  //    b) return() AFTER first next() DOES close dir
  //    c) throw() mid-iteration closes dir and rejects with thrown value
  //    d) concurrent next() calls serialized FIFO
  {
    const d = await fsp.opendir(root, { bufferSize: 1 });
    const it = d[Symbol.asyncIterator]();
    const asyncIterProto = Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}.prototype));
    say('it.proto', asyncIterProto.isPrototypeOf(it));
    const earlyRet = await it.return('early');
    say('it.earlyRet', earlyRet.value, earlyRet.done);
    // Dir must STILL be open!
    const stillOpen = d.readSync();
    say('it.stillOpen', stillOpen !== null);
    d.closeSync();
  }
  {
    const d = await fsp.opendir(root, { bufferSize: 1 });
    const it = d[Symbol.asyncIterator]();
    const first = await it.next();
    const midRet = await it.return('mid');
    const afterRet = await it.next();
    let closedAfter = 'open';
    try {
      d.readSync();
    } catch (e) {
      closedAfter = e.code;
    }
    say('it.midRet', !first.done, midRet.value, midRet.done, afterRet.done, closedAfter);
  }
  {
    const d = await fsp.opendir(root, { bufferSize: 1 });
    const it = d[Symbol.asyncIterator]();
    await it.next();
    let caught = 'none';
    try {
      await it.throw(new Error('boom'));
    } catch (e) {
      caught = e.message;
    }
    let closedAfter = 'open';
    try {
      d.readSync();
    } catch (e) {
      closedAfter = e.code;
    }
    say('it.throw', caught, closedAfter);
  }
  {
    const d = await fsp.opendir(root, { bufferSize: 1 });
    const it = d[Symbol.asyncIterator]();
    const all = await Promise.all([it.next(), it.next(), it.next(), it.next()]);
    const got = all.filter((r) => !r.done).map((r) => r.value.name).sort();
    const doneFlags = all.map((r) => r.done).join(',');
    say('it.fifo', got.join(','), doneFlags);
  }
  {
    // it.return(Promise) awaits promise before settling / closing (AsyncGeneratorAwaitReturn)
    const d1 = await fsp.opendir(root);
    const it1 = d1[Symbol.asyncIterator]();
    const r1 = await it1.return(Promise.resolve('p-early'));
    say('it.retP.early', r1.value, r1.done, d1.readSync() !== null);
    d1.closeSync();

    const d2 = await fsp.opendir(root);
    const it2 = d2[Symbol.asyncIterator]();
    await it2.next();
    const r2 = await it2.return(Promise.resolve('p-mid'));
    let c2 = 'open';
    try { d2.readSync(); } catch (e) { c2 = e.code; }
    say('it.retP.mid', r2.value, r2.done, c2);

    const d3 = await fsp.opendir(root);
    const it3 = d3[Symbol.asyncIterator]();
    await it3.next();
    let e3 = 'none';
    try { await it3.return(Promise.reject(new Error('ret-rej'))); } catch (e) { e3 = e.message; }
    let c3 = 'open';
    try { d3.readSync(); } catch (e) { c3 = e.code; }
    say('it.retP.rej', e3, c3);
  }

  // 8. Validation errors (bad bufferSize)
  for (const bs of [0, -1, 1.5, 'x']) {
    try {
      fs.opendirSync(root, { bufferSize: bs });
      say(`bs.${bs}`, 'ok');
    } catch (e) {
      say(`bs.${bs}`, e.code);
    }
  }
  try {
    await fsp.opendir(root, { encoding: 'not-an-encoding' });
    say('promise.badenc', 'ok');
  } catch (e) {
    say('promise.badenc', e.code);
  }

  // 9. Callback fs.opendir
  await new Promise((resolve, reject) => {
    fs.opendir(root, { bufferSize: 1 }, (err, dir) => {
      if (err) return reject(err);
      dir.read((e2, ent) => {
        if (e2) return reject(e2);
        say('cb.opendir', dir instanceof fs.Dir, ent !== null);
        dir.close((e3) => (e3 ? reject(e3) : resolve()));
      });
    });
  });

  // 10. Throwing inside dir.read callback at EOF propagates once as uncaughtException (no double cb)
  {
    const single = path.join(root, 'one_dir');
    fs.mkdirSync(single);
    const d = fs.opendirSync(single);
    let cbCalls = 0;
    const uncaught = await new Promise((resolve) => {
      process.once('uncaughtException', (e) => resolve(e.message));
      d.read((err, ent) => {
        cbCalls++;
        if (err) return;
        if (ent === null) throw new Error('dir-eof-throw');
      });
    });
    await new Promise((r) => setTimeout(r, 20));
    d.closeSync();
    say('cb.throw.eof', cbCalls, uncaught);
  }

  // 11. Failed Dir construction (throwing getter on Dir.prototype.close) cleans up OS dir handle
  {
    const origDesc = Object.getOwnPropertyDescriptor(fs.Dir.prototype, 'close');
    Object.defineProperty(fs.Dir.prototype, 'close', {
      configurable: true,
      get() {
        throw new Error('close-getter-boom');
      },
    });
    let errs = 0;
    try {
      for (let i = 0; i < 8; i++) {
        try {
          fs.opendirSync(root);
        } catch (e) {
          if (e.message === 'close-getter-boom') errs++;
        }
      }
    } finally {
      Object.defineProperty(fs.Dir.prototype, 'close', origDesc);
    }
    say('ctor.throw.cleanup', errs);
  }

  // 12. Public new Dir(1, root) must NOT alias native directory handle #1
  {
    const real = fs.opendirSync(root);
    const fake = new fs.Dir(1, root);
    let fakeErr = 'none';
    try {
      fake.readSync();
    } catch (e) {
      fakeErr = e.name;
    }
    let fakeCloseErr = 'none';
    try {
      fake.closeSync();
    } catch (e) {
      fakeCloseErr = e.name;
    }
    // Real dir must STILL be open and readable!
    const ent = real.readSync();
    real.closeSync();
    say('no.alias', fakeErr, fakeCloseErr, ent !== null);
  }

  // 13. Recursive opendirSync / opendir with bufferSize: 1 across > 40 nested subdirs (queue compaction)
  {
    const deep = path.join(root, 'deep_queue');
    fs.mkdirSync(deep);
    let cur = deep;
    for (let i = 0; i < 40; i++) {
      const side = path.join(cur, `s${i}`);
      const next = path.join(cur, `n${i}`);
      fs.mkdirSync(side);
      fs.mkdirSync(next);
      fs.writeFileSync(path.join(side, 'f'), 'x');
      cur = next;
    }
    const dSync = fs.opendirSync(deep, { recursive: true, bufferSize: 1 });
    let countSync = 0;
    while (dSync.readSync() !== null) countSync++;
    dSync.closeSync();

    const dAsync = await fsp.opendir(deep, { recursive: true, bufferSize: 1 });
    let countAsync = 0;
    for await (const _ of dAsync) countAsync++;
    say('deep.queue', countSync, countAsync);
  }

  // 14. On Windows, async opendir('.') after process.chdir() uses call-time cwd (deterministic in
  //     Node's libuv via toNamespacedPath('.')), and opendir('') opens the current cwd.
  if (process.platform === 'win32') {
    const d1 = path.join(root, 'win_d1');
    const d2 = path.join(root, 'win_d2');
    fs.mkdirSync(d1);
    fs.mkdirSync(d2);
    fs.writeFileSync(path.join(d1, 'from_d1.txt'), '1');
    fs.writeFileSync(path.join(d2, 'from_d2.txt'), '2');
    const orig = process.cwd();
    try {
      process.chdir(d1);
      const pDir = fsp.opendir('.');
      const cbDirP = new Promise((res, rej) => fs.opendir('.', (e, d) => (e ? rej(e) : res(d))));
      process.chdir(d2);
      const [dir1, dir2] = await Promise.all([pDir, cbDirP]);
      const e1 = dir1.readSync();
      const e2 = dir2.readSync();
      dir1.closeSync();
      dir2.closeSync();
      if (!e1 || e1.name !== 'from_d1.txt' || !e2 || e2.name !== 'from_d1.txt') {
        throw new Error(`win32 opendir('.') switched cwd: ${e1 && e1.name}, ${e2 && e2.name}`);
      }
      const emptyDir = await fsp.opendir('');
      const eEmpty = emptyDir.readSync();
      emptyDir.closeSync();
      if (!eEmpty || eEmpty.name !== 'from_d2.txt') {
        throw new Error(`win32 opendir('') wrong dir: ${eEmpty && eEmpty.name}`);
      }
    } finally {
      process.chdir(orig);
    }
  }

  // 15. Subclass overriding async read() delegating to super.read() does not recurse infinitely
  {
    let superCalls = 0;
    class WrappedDir extends fs.Dir {
      async read() {
        superCalls++;
        if (superCalls > 5) throw new Error('infinite-recursion');
        return super.read();
      }
    }
    const fakeH = {
      read(enc, bs, cbOrReq) {
        if (typeof cbOrReq === 'function') {
          setImmediate(() => cbOrReq(null, null));
        } else if (cbOrReq && typeof cbOrReq.oncomplete === 'function') {
          setImmediate(() => cbOrReq.oncomplete(null, null));
        } else {
          return null;
        }
      },
      close(cbOrReq) {
        if (typeof cbOrReq === 'function') setImmediate(() => cbOrReq(null));
        else if (cbOrReq && typeof cbOrReq.oncomplete === 'function') setImmediate(() => cbOrReq.oncomplete(null));
      },
    };
    const w = new WrappedDir(fakeH, root);
    const ent = await w.read();
    await w.close();
    say('sub.read', ent, superCalls);
  }

  console.log(out.join('\n'));
}

main()
  .catch((e) => {
    console.error(e);
    process.exitCode = 1;
  })
  .finally(() => {
    fs.rmSync(root, { recursive: true, force: true });
  });
