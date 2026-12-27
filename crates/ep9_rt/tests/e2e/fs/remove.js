// The removal of a folder: a path that rmdir refuses loses nothing, a link is not followed, a timer runs
// between two turns; and a copy into a new folder below the source.
// node: 24.22.1
// stress-every: 30
'use strict';
const fs = require('fs'), path = require('path');
const { cb, p, pr, say, t, tree } = require('./lib/kit')('fs remove');
const win = process.platform === 'win32', linux = process.platform === 'linux';
const o = { recursive: true, force: true };
let n = 0;
// A new folder `w`: w/d/x, w/d/e/y, w/z, and w/link, which leads to w/d.
const fresh = () => {
  const top = p('w' + n++), w = (...a) => path.join(top, ...a);
  fs.mkdirSync(w('d', 'e'), { recursive: true }); fs.writeFileSync(w('d', 'x'), '1'); fs.writeFileSync(w('d', 'e', 'y'), '2'); fs.writeFileSync(w('z'), '3');
  fs.symlinkSync(w('d'), w('link'), 'junction');
  return { top, w, names: () => tree(top).map((s) => s.replace(/->.*/, '->')).join(' ') };
};
const forms = {
  rm: (at) => new Promise((r) => fs.rm(at, o, r)),
  promise: (at) => fs.promises.rm(at, o).then(() => null, (e) => e),
  sync: async (at) => { try { fs.rmSync(at, o); return null; } catch (e) { return e; } },
};
(async () => {
  for (const form in forms) {
    const go = async (label, names, end, skip) => {
      const { top, w, names: all } = fresh();
      // (a path that the other systems read in another way)
      if (skip) return say(form, label, names);
      const e = await forms[form](end(top, w));
      say(form, label, `${e ? 'error' : 'ok'}: ${all()}`);
    };
    const kept = 'd/ d/e/ d/e/y=2 d/x=1 link-> z=3';
    await go('d', 'ok: link-> z=3', (top, w) => w('d'));
    await go('link', 'ok: d/ d/e/ d/e/y=2 d/x=1 z=3', (top, w) => w('link'));
    await go('d/', 'ok: link-> z=3', (top, w) => w('d') + '/');
    // (`d/..`: remove_paths.js. The C++ library behind rmSync takes away what is in each of these.)
    if (form === 'sync') break;
    await go('d/.', `error: ${kept}`, (top) => top + '/d/.', win);
    await go('link/', `ok: ${kept}`, (top) => top + '/link/', !linux);
    await go('link//', `ok: ${kept}`, (top) => top + '/link//', !linux);
  }
  // The rest of the program goes on while a large folder goes away.
  for (const form of ['rm', 'promise']) {
    fs.mkdirSync(p('big', 'a', 'b'), { recursive: true });
    for (let i = 0; i < 1500; i++) fs.writeFileSync(p('big', i % 3 ? 'a' : 'a/b', `f${i}`), '');
    let turns = 0, on = true;
    const next = () => { turns++; if (on) setImmediate(next); };
    setImmediate(next);
    say(form, 'large', await forms[form](p('big'))); on = false;
    say(turns > 2, fs.existsSync(p('big')));
  }
  await cb('rmdir', 'rmdir', p('w0')); await pr('rm file', () => fs.promises.rm(p('w0', 'z'))); await pr('rm none', () => fs.promises.rm(p('w0', 'z')));
  // A new folder below the source, which the filter keeps out.
  fs.mkdirSync(p('src', 'in'), { recursive: true }); fs.writeFileSync(p('src', 'a'), 'A'); fs.writeFileSync(p('src', 'in', 'b'), 'B');
  const filter = (from) => !path.resolve(from).startsWith(p('src', 'dist')), again = p('src') + '/../src';
  // (Windows: the text of the whole path is what counts)
  t('cpSync', () => fs.cpSync(win ? p('src', 'in') : again, p('src', 'dist', 'new'), { recursive: true, filter })); say(win || tree(p('src')).join(' ') === 'a=A dist/ dist/new/ dist/new/a=A dist/new/in/ dist/new/in/b=B in/ in/b=B'); fs.rmSync(p('src', 'dist'), o);
  // (through a link: neither text is below the other)
  fs.symlinkSync(p('src'), p('to src'), 'junction'); await pr('cp through a link', () => fs.promises.cp(p('src'), p('to src', 'dist', 'new'), { recursive: true, filter })); say(tree(p('src')).join(' ')); fs.rmSync(p('src', 'dist'), o); fs.rmSync(p('to src'));
  t('cpSync below its text', () => fs.cpSync(p('src'), p('src', 'dist'), { recursive: true, filter })); await pr('cp below its text', () => fs.promises.cp(p('src'), p('src', 'dist'), { recursive: true, filter }));
  // The arguments of copyFile that are no files.
  fs.writeFileSync(p('f'), 'f');
  for (const [label, from, to, mode] of [['folder', 'src', 'new', 0], ['none', 'zz', 'new', 0], ['excl', 'f', 'src/a', 1]]) {
    const r = await fs.promises.copyFile(p(from), p(to), mode).then(() => 'ok', (e) => `${e.syscall} ${label === 'folder' ? '' : e.code}`);
    say('copyFile', label, r, fs.existsSync(p('new')), fs.readFileSync(p('src', 'a'), 'utf8'));
  }
  // More bytes than one turn copies; the second time over a file.
  const large = Buffer.alloc(20_000_001, 'abcdefg'); fs.writeFileSync(p('large'), large);
  for (let i = 0; i < 2; i++) { await fs.promises.copyFile(p('large'), p('copy')); say('large copy', fs.readFileSync(p('copy')).equals(large)); }
  await cb('copyFile large excl', 'copyFile', p('large'), p('copy'), 1);
  // The number that a link has as its size; a call that is no link.
  say('size of a link', fs.lstatSync(p('w0', 'link')).size > 5); t('readlink of a file', () => fs.readlinkSync(p('f'))); await cb('readlink of a folder', 'readlink', p('src'));
  // A folder at the place of a file, a folder at the place of a folder.
  fs.mkdirSync(p('r1')); fs.mkdirSync(p('r2')); fs.writeFileSync(p('r2', 'x'), '');
  const fails = (f) => { try { return f(); } catch (e) { return `${e.syscall} error`; } };
  say(fails(() => fs.renameSync(p('f'), p('r1'))), fails(() => fs.renameSync(p('r1'), p('r2'))), tree(p('r2')).join(), fs.existsSync(p('f')), fs.existsSync(p('r1')));
  // A folder with the read-only mark (Windows), or with no right for its owner to write to it.
  fs.mkdirSync(p('ro')); fs.chmodSync(p('ro'), 0o444); t('rmdir read-only', () => fs.rmdirSync(p('ro')));
  fs.mkdirSync(p('ro')); fs.chmodSync(p('ro'), 0o444); await cb('rm read-only', 'rm', p('ro'), o); say(fs.existsSync(p('ro')));
  // The mode of a link to nothing (Windows: the link has one).
  fs.symlinkSync(p('zz'), p('lost'), 'junction'); const mode = await fs.promises.chmod(p('lost'), 0o666).then(() => 'ok', (e) => e.code); say(mode === (win ? 'ok' : 'ENOENT'));
})();
