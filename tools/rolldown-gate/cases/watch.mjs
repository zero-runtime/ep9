// Watching: `watch` of Rolldown, and the chokidar front that rolldown/utils exports. Both watch in the
// library (also the polling), so the events come from the tape; the files are written here all the same.
import { watch } from 'rolldown';
import { chokidar, FSWatcher, Watcher } from 'rolldown/utils';
import { existsSync, mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { step } from './lib.mjs';

const root = join(import.meta.dirname, 'watch-files');
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
rmSync(root, { recursive: true, force: true });
mkdirSync(join(root, 'sub'), { recursive: true });
// See tape.cjs; there is no tape with --native.
const mark = globalThis[Symbol.for('rolldown-gate.mark')] ?? (() => {});
// A file comes into the folder with all its text. (A look of the library between the making of a file and its first
// byte would give one more event.)
const write = (name, code) => {
  writeFileSync(`${root}.next`, code);
  renameSync(`${root}.next`, join(root, name));
  mark(`wrote ${name}`);
};
const remove = (name) => {
  rmSync(join(root, name), { force: true });
  mark(`removed ${name}`);
};
write('a.js', 'import { b } from "./b.js"; console.log(b);');
write('b.js', 'export const b = 1;');
const relative = (p) => (typeof p === 'string' ? p.replaceAll('\\', '/').replace(`${root.replaceAll('\\', '/')}/`, '') : p);

await step('rolldown watch', async () => {
  const seen = [];
  const plugin = {
    name: 'w',
    watchChange(id, change) { seen.push(['watchChange', relative(id), change]); },
    closeWatcher() { seen.push(['closeWatcher']); },
    buildStart() { seen.push(['buildStart', this.meta.watchMode]); },
    transform(code, id) { seen.push(['transform', relative(id), code.length]); },
  };
  const w = watch({ input: join(root, 'a.js'), cwd: root, plugins: [plugin], output: { dir: join(root, 'dist') }, watch: { buildDelay: 20, watcher: { usePolling: true, pollInterval: 30 } } });
  w.on('change', (id, change) => { seen.push(['change', relative(id), change]); });
  w.on('restart', () => { seen.push(['restart']); });
  w.on('close', () => { seen.push(['close']); });
  // One listener for the whole time: a build that ends early finds it too.
  let ends = 0;
  let wake = () => {};
  w.on('event', async (e) => {
    seen.push(['event', e.code, e.output?.map(relative), typeof e.duration, e.error?.message]);
    if (e.code === 'BUNDLE_END' || e.code === 'ERROR') await e.result.close();
    if (e.code !== 'END') return;
    ends++;
    wake();
  });
  const built = async (count) => {
    while (ends < count) await new Promise((done) => { wake = done; });
  };
  await built(1);
  for (const code of ['export const b = 22;', 'export const = ;', 'export const b = 4;']) {
    const count = ends + 1;
    await sleep(150);
    write('b.js', code);
    await built(count);
  }
  await w.close();
  await w.close();
  // Rolldown reads the modules of a build on several threads: transforms that follow each other have no
  // fixed order, in node too.
  const kind = (e) => e?.[0] === 'transform';
  for (let i = 0; i < seen.length; i++) {
    let end = i;
    while (kind(seen[end])) end++;
    if (end > i) seen.splice(i, end - i, ...seen.slice(i, end).sort());
    i = Math.max(i, end);
  }
  return seen;
});

await step('watch with bad options', async () => {
  const seen = [];
  const w = watch([{ input: join(root, 'a.js'), plugins: [{ name: 'x', options() { throw new Error('no'); } }] }]);
  await new Promise((done) => w.on('event', (e) => {
    seen.push([e.code, e.error?.message]);
    if (e.code === 'END') done();
  }));
  await w.close();
  return seen;
});

// chokidar's own form: add, change, unlink, addDir, unlinkDir, ready.
for (const [name, options] of Object.entries({
  polling: { usePolling: true, interval: 30, pollInterval: 30 },
  'polling, no first events': { usePolling: true, pollInterval: 30, ignoreInitial: true, cwd: root, ignored: [/skip/, '**/*.tmp'] },
})) {
  await step(`chokidar, ${name}`, async () => {
    const seen = [];
    const w = chokidar.watch(options.cwd ? '.' : root, options);
    const at = (event, path) => new Promise((done) => {
      const listener = (e, p) => {
        if (e !== event || relative(p) !== path) return;
        w.off('all', listener);
        done();
      };
      w.on('all', listener);
    });
    w.on('all', (event, path, stats) => { seen.push(`${event} ${relative(path)} ${stats === undefined ? '' : stats.isFile()}`); });
    await new Promise((done) => w.on('ready', done));
    seen.push(w instanceof FSWatcher);
    await sleep(120);
    let wait = at('add', 'sub/new.js');
    write('sub/new.js', 'x');
    write('sub/skip.js', 'x');
    write('sub/a.tmp', 'x');
    await wait;
    await sleep(120);
    wait = at('change', 'b.js');
    write('b.js', 'export const b = 12345;');
    await wait;
    wait = at('unlink', 'sub/new.js');
    remove('sub/new.js');
    await wait;
    for (const f of ['sub/skip.js', 'sub/a.tmp']) remove(f);
    await w.close();
    return [[...new Set(seen.map(String))].sort(), w.closed];
  });
}
await step('names of Watcher', () => [Watcher.name, Object.getOwnPropertyNames(Watcher.prototype).sort(), existsSync(root)]);
