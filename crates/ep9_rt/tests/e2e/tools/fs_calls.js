// node:fs for tsc and prettier: descriptors, the callback forms, fs/promises, Dirent and Stats, and
// the codes of errors. The numbers and paths of a system are left out.
// node: 24.22.1
// stress-every: 16
'use strict';
const fs = require('fs'), fsp = require('node:fs/promises'), path = require('path'), os = require('os');
const dir = path.join(fs.realpathSync(os.tmpdir()), `ep9 fs_calls ${process.pid}`);
fs.rmSync(dir, { recursive: true, force: true }); fs.mkdirSync(dir);
const p = (...a) => path.join(dir, ...a);
// (node on Windows gives the first new folder with the prefix of the system)
const clean = (v) => String(v).replace('\\\\?\\', '').replaceAll(dir, '<dir>').replaceAll('\\', '/');
const err = (e) => [e.name, e.code, e.syscall, e.path === undefined ? '-' : clean(e.path), Object.keys(e).join('+'), e.syscall ? clean(e.message) : e.message].join(' | ');
const say = (label, v) => console.log(label, v instanceof fs.Stats ? `Stats ${v.isFile() ? v.size : '-'} ${v.isFile()} ${v.isDirectory()}` : typeof v === 'string' ? clean(v) : v);
const t = (label, f) => { try { say(label, f()); } catch (e) { console.log(label, err(e)); } };
const text = 'h\u00e9llo\n\u20ac';
t('write', () => fs.writeFileSync(p('f'), text)); t('read', () => fs.readFileSync(p('f'))); t('utf8', () => fs.readFileSync(p('f'), 'utf8')); t('is Buffer', () => Buffer.isBuffer(fs.readFileSync(p('f'))));
for (const e of ['latin1', 'hex', 'base64', { encoding: 'ucs2' }, { encoding: null }, 'nope', 5, { flag: 'q' }]) t('read ' + JSON.stringify(e), () => fs.readFileSync(p('f'), e));
for (const k of ['readFileSync', 'statSync', 'lstatSync', 'openSync', 'unlinkSync', 'realpathSync']) t(`${k} missing`, () => fs[k](p('missing')));
t('readFileSync folder', () => fs.readFileSync(dir));
// (a path below a file: unix says ENOTDIR, Windows ENOENT)
const below = process.platform === 'win32' ? 'ENOENT' : 'ENOTDIR';
for (const k of ['readFileSync', 'statSync', 'lstatSync', 'openSync', 'unlinkSync', 'realpathSync']) try { fs[k](p('f', 'x')); console.log('no error'); } catch (e) { console.log(k, 'below a file', e.code === below, e.syscall, clean(e.path)); }
t('mkdir', () => fs.mkdirSync(dir)); t('mkdir', () => fs.mkdirSync(p('a', 'b'))); t('mkdir', () => fs.mkdirSync(p('a', 'b'), { recursive: true }) .endsWith(p('a'))); t('mkdir', () => fs.mkdirSync(p('a', 'b'), { recursive: true }));
t('exists', () => [fs.existsSync(p('a')), fs.existsSync(p('zz')), fs.existsSync(p('f', 'x'))].join()); t('no entry', () => fs.statSync(p('zz'), { throwIfNoEntry: false }));
for (const v of [undefined, 5, {}, 'a\0b']) { t('stat', () => fs.statSync(v)); t('read', () => fs.readFileSync(v === 5 ? null : v)); }
{
  const fd = fs.openSync(p('rw'), 'w+'); const b = Buffer.alloc(8, '.'); const s = (l, f) => t('fd ' + l, f);
  s('w', () => fs.writeSync(fd, 'hello')); s('w', () => fs.writeSync(fd, Buffer.from('world!'), 1, 3)); s('w at 0', () => fs.writeSync(fd, 'XY', 0)); s('w hex', () => fs.writeSync(fd, '4142', null, 'hex')); s('w at 12', () => fs.writeSync(fd, b, 0, 2, 12));
  s('r', () => fs.readSync(fd, b, 0, 8, 0)); s('=', () => b.toString()); s('r', () => fs.readSync(fd, b, { position: 3, length: 2 })); s('=', () => b.toString()); s('end', () => fs.readSync(fd, b, 0, 8, 100));
  for (const a of [[b, 9], [b, 0, 9], [b, -1], [b, 0, 1.5], ['x'], [b, 0, 1, 'x']]) s('bad read', () => fs.readSync(fd, ...a)); for (const a of [[5], [b, 9], [b, 0, 9], [b, -1]]) s('bad write', () => fs.writeSync(fd, ...a));
  s('stat', () => fs.fstatSync(fd)); s('close', () => fs.closeSync(fd)); s('file', () => fs.readFileSync(p('rw'), 'latin1').replaceAll('\0', '0'));
  for (const k of ['closeSync', 'fstatSync']) { s(k, () => fs[k](fd)); for (const v of [undefined, 'x', 1.5, 2 ** 40]) s(k, () => fs[k](v)); }
}
t('dir', () => fs.readdirSync(dir).join()); t('dirent', () => fs.readdirSync(dir, { withFileTypes: true }).map((d) => [d.name, clean(d.parentPath), d.isFile(), d.isDirectory()].join()).join(' ')); t('all', () => clean(fs.readdirSync(dir, { recursive: true }).sort().join())); t('dir', () => fs.readdirSync(p('zz')));
{ const s = fs.statSync(p('f')); console.log(s.size, s.nlink, s.isSymbolicLink(), s.mtime instanceof Date, s.mtimeMs > 1e12, Object.keys(s).join()); }
(async () => {
  const cb = (k, ...a) => new Promise((done) => { let sync = true; const r = fs[k](...a, (e, v) => { console.log('cb', k, sync, e ? err(e) : e); if (!e) say('  =', v); done(); }); sync = false; if (r !== undefined) console.log('returned', r); });
  await cb('stat', p('f')); await cb('stat', p('zz')); await cb('lstat', p('f')); await cb('lstat', p('zz')); await cb('readFile', p('f')); await cb('readFile', p('f'), 'utf8'); await cb('readFile', p('zz'), 'utf8');
  for (const k of ['stat', 'lstat', 'readFile']) t(k, () => fs[k](p('f')));
  const pr = async (k, ...a) => { try { say('promise ' + k, await fsp[k](...a)); } catch (e) { console.log('promise', k, err(e)); } };
  await pr('readFile', p('f'), 'utf8'); await pr('readFile', p('zz')); await pr('writeFile', p('pw'), 'data'); await pr('readFile', p('pw'), { encoding: 'utf8' }); await pr('writeFile', p('no', 'pw'), 'x'); await pr('writeFile', p('pw'), 5); await pr('stat', p('f')); await pr('stat', p('zz')); await pr('lstat', p('a')); await pr('readdir', p('a')); await pr('mkdir', p('pd')); await pr('mkdir', p('pd')); await pr('mkdir', p('pd', 'x', 'y'), { recursive: true }).then(() => {});
  const order = []; await new Promise((done) => { fs.stat(p('f'), () => { order.push('stat'); done(); }); process.nextTick(() => order.push('tick')); Promise.resolve().then(() => order.push('micro')); order.push('sync'); }); console.log(order.join());
  fs.rmSync(dir, { recursive: true, force: true }); console.log(fs.existsSync(dir), fs.promises === fsp);
})();
