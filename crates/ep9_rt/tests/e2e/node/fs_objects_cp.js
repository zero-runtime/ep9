// stress-every: 40
// fs.cpSync, fs.cp, fs.promises.cp: Proxy options getter order, sync/async/thenable/throwing
// filters, force/errorOnExist/preserveTimestamps/mode, and error codes.
'use strict';

const fs = require('node:fs');
const fsp = fs.promises;
const os = require('node:os');
const path = require('node:path');

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-cp-'));
const out = [];
const say = (tag, ...vals) => out.push([tag, ...vals].map(String).join(' '));

function listTree(dir, base = dir) {
  const res = [];
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, e.name);
    const rel = path.relative(base, full).replaceAll('\\', '/');
    if (e.isDirectory()) {
      res.push(rel + '/');
      res.push(...listTree(full, base));
    } else {
      res.push(`${rel}=${fs.readFileSync(full, 'utf8')}`);
    }
  }
  return res.sort();
}

async function main() {
  const src = path.join(root, 'src');
  fs.mkdirSync(path.join(src, 'sub'), { recursive: true });
  fs.mkdirSync(path.join(src, 'skip'), { recursive: true });
  fs.writeFileSync(path.join(src, 'a.txt'), 'A');
  fs.writeFileSync(path.join(src, 'sub', 'b.txt'), 'B');
  fs.writeFileSync(path.join(src, 'skip', 'c.txt'), 'C');

  // 1. Options Proxy getter order
  {
    const keys = [];
    const opts = new Proxy(
      { recursive: true, force: true },
      {
        get(t, k, r) {
          keys.push(String(k));
          return Reflect.get(t, k, r);
        },
      },
    );
    const dst = path.join(root, 'p1');
    fs.cpSync(src, dst, opts);
    say('proxy.keys', keys.join(','));
    say('p1.tree', listTree(dst).join(' '));
  }

  // 2. cpSync with custom thenable filter (treated as truthy!) vs native Promise (ERR_INVALID_RETURN_VALUE)
  {
    const dst = path.join(root, 'thenable');
    fs.cpSync(path.join(src, 'a.txt'), dst, {
      filter: () => ({ then() {} }),
    });
    say('sync.thenable', fs.readFileSync(dst, 'utf8'));

    try {
      fs.cpSync(path.join(src, 'a.txt'), path.join(root, 'nativeP'), {
        filter: () => Promise.resolve(true),
      });
      say('sync.promise', 'ok');
    } catch (e) {
      say('sync.promise', e.code);
    }
  }

  // 3. Async promises.cp with async filter (skips subtree & file) + custom thenable filter
  {
    const dst = path.join(root, 'af1');
    const seen = [];
    await fsp.cp(src, dst, {
      recursive: true,
      async filter(s, d) {
        const rel = path.relative(src, s).replaceAll('\\', '/') || '.';
        seen.push(`${rel}->${path.relative(dst, d).replaceAll('\\', '/') || '.'}`);
        await Promise.resolve();
        return !rel.startsWith('skip') && !rel.endsWith('b.txt');
      },
    });
    say('async.filter.seen', seen.sort().join(','));
    say('async.filter.tree', listTree(dst).join(' '));

    const dst2 = path.join(root, 'af2');
    await fsp.cp(src, dst2, {
      recursive: true,
      filter(s) {
        const rel = path.relative(src, s).replaceAll('\\', '/');
        return {
          then(resolve) {
            resolve(rel !== 'skip');
          },
        };
      },
    });
    say('async.thenable.tree', listTree(dst2).join(' '));
  }

  // 4. Async filter rejection & synchronous throw in filter cancel copy and propagate error
  {
    try {
      await fsp.cp(src, path.join(root, 'rej1'), {
        recursive: true,
        async filter() {
          throw new Error('filter-reject');
        },
      });
      say('filter.rej', 'ok');
    } catch (e) {
      say('filter.rej', e.message);
    }
    try {
      await fsp.cp(src, path.join(root, 'throw1'), {
        recursive: true,
        filter() {
          throw new Error('filter-throw');
        },
      });
      say('filter.throw', 'ok');
    } catch (e) {
      say('filter.throw', e.message);
    }
  }

  // 5. Callback fs.cp passes 2 args (null, undefined) on success, 1 arg on error, works with async filter
  {
    const dst = path.join(root, 'cb1');
    const cbRes = await new Promise((resolve, reject) => {
      fs.cp(
        src,
        dst,
        {
          recursive: true,
          async filter(s) {
            await Promise.resolve();
            return !s.endsWith('c.txt');
          },
        },
        function (err, ...rest) {
          if (err) return reject(err);
          resolve(`${arguments.length}:${err}:${rest[0]}`);
        },
      );
    });
    say('cb.cp', cbRes, listTree(dst).join(' '));

    const cbErr = await new Promise((resolve) => {
      fs.cp(src, path.join(root, 'cb_err'), function (err) {
        resolve(`${arguments.length}:${err && err.code}`);
      });
    });
    say('cb.err', cbErr);
  }

  // 6. force: false + errorOnExist, incompatible option pair, same path / subdir errors
  {
    const dFile = path.join(root, 'exist.txt');
    fs.writeFileSync(dFile, 'OLD');
    await fsp.cp(path.join(src, 'a.txt'), dFile, { force: false });
    say('noforce.keep', fs.readFileSync(dFile, 'utf8'));
    try {
      await fsp.cp(path.join(src, 'a.txt'), dFile, { force: false, errorOnExist: true });
      say('eexist', 'ok');
    } catch (e) {
      say('eexist', e.code);
    }
    try {
      fs.cpSync(src, path.join(root, 'bad'), { dereference: true, verbatimSymlinks: true });
      say('incompat', 'ok');
    } catch (e) {
      say('incompat', e.code);
    }
    try {
      await fsp.cp(src, path.join(src, 'nested'), { recursive: true });
      say('subdir', 'ok');
    } catch (e) {
      say('subdir', e.code);
    }
  }

  // 7. Root filter calling process.chdir() (both cpSync and promises.cp resolve after filter)
  {
    const d1 = path.join(root, 'cwd1');
    const d2 = path.join(root, 'cwd2');
    fs.mkdirSync(d1);
    fs.mkdirSync(d2);
    fs.writeFileSync(path.join(d1, 's.txt'), 'FROM_D1');
    fs.writeFileSync(path.join(d2, 's.txt'), 'FROM_D2');
    const origCwd = process.cwd();
    try {
      process.chdir(d1);
      fs.cpSync('s.txt', 'out_sync.txt', {
        filter() {
          process.chdir(d2);
          return true;
        },
      });
      say(
        'chdir.sync',
        fs.existsSync(path.join(d1, 'out_sync.txt')),
        fs.existsSync(path.join(d2, 'out_sync.txt')),
        fs.readFileSync(path.join(d2, 'out_sync.txt'), 'utf8'),
      );

      process.chdir(d1);
      await fsp.cp('s.txt', 'out_async.txt', {
        async filter() {
          await Promise.resolve();
          process.chdir(d2);
          return true;
        },
      });
      say(
        'chdir.async',
        fs.existsSync(path.join(d1, 'out_async.txt')),
        fs.existsSync(path.join(d2, 'out_async.txt')),
        fs.readFileSync(path.join(d2, 'out_async.txt'), 'utf8'),
      );
    } finally {
      process.chdir(origCwd);
    }
  }

  // 8. Multi-MB async cp exercises chunked/threaded non-blocking copy path
  {
    const bigSrc = path.join(root, 'big.bin');
    const bigDst = path.join(root, 'big_copy.bin');
    const bigBuf = Buffer.alloc(2 * 1024 * 1024 + 137, 0x5a);
    bigBuf[0] = 0x11;
    bigBuf[bigBuf.length - 1] = 0x99;
    fs.writeFileSync(bigSrc, bigBuf);
    await fsp.cp(bigSrc, bigDst);
    const copied = fs.readFileSync(bigDst);
    say('big.async', copied.length === bigBuf.length, copied[0] === 0x11, copied[copied.length - 1] === 0x99);
  }

  // 9. Wide directory (> 64 entries) with async filter exercises batched ReadDir streaming + abort cleanup
  {
    const wideSrc = path.join(root, 'wide_src');
    const wideDst = path.join(root, 'wide_dst');
    fs.mkdirSync(wideSrc);
    for (let i = 0; i < 70; i++) {
      fs.writeFileSync(path.join(wideSrc, `f${String(i).padStart(2, '0')}.txt`), String(i));
    }
    await fsp.cp(wideSrc, wideDst, {
      recursive: true,
      async filter(s) {
        if (s === wideSrc) return true;
        await Promise.resolve();
        const base = path.basename(s);
        const n = Number(base.slice(1, 3));
        return n % 2 === 0;
      },
    });
    const wideFiles = fs.readdirSync(wideDst).sort();
    say('wide.async', wideFiles.length, wideFiles[0], wideFiles[wideFiles.length - 1]);

    let seenCount = 0;
    try {
      await fsp.cp(wideSrc, path.join(root, 'wide_abort'), {
        recursive: true,
        async filter(s) {
          if (s === wideSrc) return true;
          seenCount++;
          await Promise.resolve();
          if (seenCount === 40) throw new Error('wide-stop');
          return false;
        },
      });
      say('wide.abort', 'ok');
    } catch (e) {
      say('wide.abort', e.message, seenCount);
    }
  }

  // 10. Filter receiver is merged options object; mutating `this.force = false` preserves dest
  {
    const s = path.join(root, 'mut_s.txt');
    const d1 = path.join(root, 'mut_d1.txt');
    const d2 = path.join(root, 'mut_d2.txt');
    fs.writeFileSync(s, 'NEW');
    fs.writeFileSync(d1, 'OLD1');
    fs.writeFileSync(d2, 'OLD2');

    let keysSync = '';
    fs.cpSync(s, d1, {
      force: true,
      filter() {
        keysSync = Object.keys(this).join(',');
        this.force = false;
        return true;
      },
    });
    let keysAsync = '';
    await fsp.cp(s, d2, {
      force: true,
      async filter() {
        keysAsync = Object.keys(this).join(',');
        await Promise.resolve();
        this.force = false;
        return true;
      },
    });
    say('filter.this', keysSync === keysAsync, fs.readFileSync(d1, 'utf8'), fs.readFileSync(d2, 'utf8'));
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
