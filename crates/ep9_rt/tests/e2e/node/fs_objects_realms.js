// stress-every: 30
// Cross-realm (node:vm) and worker_threads isolation for Dir, FileHandle (+ lazy fs_lines.ts),
// cp, and watchFile.
'use strict';

const fs = require('node:fs');
const fsp = fs.promises;
const os = require('node:os');
const path = require('node:path');
const vm = require('node:vm');
const { Worker, isMainThread, parentPort } = require('node:worker_threads');

async function runSuite(tag) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), `ep9-fs-realm-${tag}-`));
  const out = [];
  const say = (k, ...v) => out.push([k, ...v].map(String).join(' '));
  try {
    fs.writeFileSync(path.join(root, 'a.txt'), 'line1\r\nline2\nline3');

    // 1. VM subclass of fs.Dir + Reflect.construct + cross-realm FileHandle.isFileHandle
    const ctx = vm.createContext({ fs, fsp, root });
    const other = vm.runInContext(
      `({
        Error,
        SubDir: class SubDir extends fs.Dir {
          constructor(h, p, o) { super(h, p, o); this.fromVm = true; }
        },
        bare: function() {},
      })`,
      ctx,
    );
    const fakeH = { read: () => null, close: () => {} };
    const sub = new other.SubDir(fakeH, root);
    say('vm.sub', sub instanceof fs.Dir, sub.fromVm, sub.readSync());
    sub.closeSync();

    const made = Reflect.construct(fs.Dir, [fakeH, root], other.SubDir);
    say('vm.reflect', made instanceof fs.Dir, Object.getPrototypeOf(made) === other.SubDir.prototype);
    made.closeSync();

    // 2. Dir async iteration
    const d = await fsp.opendir(root);
    const entries = [];
    for await (const e of d) entries.push(e.name);
    say('dir.iter', entries.join(','));

    // 3. FileHandle + cross-realm isFileHandle + lazy readLines (fs_lines.ts)
    const fh = await fsp.open(path.join(root, 'a.txt'), 'r');
    const FileHandle = fh.constructor;
    const vmObj = vm.runInContext('({})', ctx);
    say('fh.brand', FileHandle.isFileHandle(fh), FileHandle.isFileHandle(vmObj));
    const lines = [];
    for await (const l of fh.readLines({ highWaterMark: 4 })) lines.push(l);
    say('fh.lines', lines.join('|'), fh.fd);

    // 4. cpSync + async promises.cp with async filter
    const cpSrc = path.join(root, 'src');
    fs.mkdirSync(cpSrc);
    fs.writeFileSync(path.join(cpSrc, 'a.txt'), 'line1\n');
    fs.writeFileSync(path.join(cpSrc, 'skip.txt'), 'skip\n');
    const dst = path.join(root, 'copy');
    await fsp.cp(cpSrc, dst, {
      recursive: true,
      async filter(s) {
        await Promise.resolve();
        return !s.endsWith('skip.txt');
      },
    });
    say('cp.ok', fs.readFileSync(path.join(dst, 'a.txt'), 'utf8').startsWith('line1'), fs.existsSync(path.join(dst, 'skip.txt')));

    // 5. watchFile + unwatchFile
    const w = fs.watchFile(path.join(root, 'a.txt'), { interval: 30, persistent: false }, () => {});
    say('watch.ok', w.constructor.name);
    fs.unwatchFile(path.join(root, 'a.txt'));

    return out;
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

async function main() {
  const mine = await runSuite(isMainThread ? 'main' : 'worker');
  if (!isMainThread) {
    parentPort.postMessage(mine);
    return;
  }
  const workerOut = await new Promise((resolve, reject) => {
    const w = new Worker(__filename);
    w.on('message', resolve);
    w.on('error', reject);
  });
  console.log(mine.join('\n'));
  console.log('worker.same', mine.join('\n') === workerOut.join('\n'));
}

main().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
