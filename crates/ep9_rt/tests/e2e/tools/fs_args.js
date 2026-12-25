// node:fs sync functions with less usual arguments: places of a write, encodings, options that are no
// plain objects, the first directory of a recursive mkdir, errors of rmSync, standard streams.
// node: 24.22.1
// stress-every: 18
'use strict';
const fs = require('fs'), path = require('path'), os = require('os');
const dir = path.join(fs.realpathSync.native(os.tmpdir()), `ep9 fs_args ${process.pid}`);
fs.rmSync(dir, { recursive: true, force: true }); fs.mkdirSync(dir);
const p = (...a) => path.join(dir, ...a); const windows = process.platform === 'win32';
const clean = (v) => typeof v === 'string' ? v.replace('\\\\?\\', '').replaceAll(dir, '<dir>').replaceAll(process.cwd(), '<cwd>').replaceAll('\\', '/') : v;
const t = (label, f) => { try { console.log(label, clean(f())); } catch (e) { console.log(label, [e.name, e.code, e.syscall, clean(e.path) ?? '-', clean(e.message)].join(' | ')); } };
// (what only unix does)
const unix = (label, f, want) => { let v; if (!windows) try { v = f(); } catch (e) { v = `${e.code} ${e.errno > 0} ${e.syscall} ${clean(e.message)}`; } console.log(label, windows || v === want || v); };
{ // The place of a write: only a safe integer is one; for a read a BigInt is one too.
  const fd = fs.openSync(p('w'), 'w+'); fs.writeSync(fd, '0123456789');
  for (const at of [2, 2n, 1.5, 2 ** 53, '3', -1, null, undefined, true, NaN, -0]) for (const data of ['ab', Buffer.from('cd')]) {
    t(`write at ${typeof at} ${String(at)}`, () => typeof data === 'string' ? fs.writeSync(fd, data, at) : fs.writeSync(fd, data, 0, 2, at));
  }
  console.log(JSON.stringify(fs.readFileSync(p('w'), 'latin1'))); const b = Buffer.alloc(4);
  for (const at of [2, 2n, 1.5, 2 ** 53, '3', -1, -2, null, NaN]) t(`read at ${typeof at} ${String(at)}`, () => fs.readSync(fd, b, 0, 4, at) + b.toString('latin1'));
  fs.closeSync(fd);
}
{ // Encodings, and options with accessors, a prototype, or values that are not the usual ones.
  fs.writeFileSync(p('f'), 'h\u00e9\ufefft'); const seen = [];
  const spy = (o) => Object.defineProperties({}, Object.fromEntries(Object.keys(o).map((k) => [k, { enumerable: true, get() { seen.push(k); return o[k]; } }])));
  for (const o of ['buffer', 'UTF8', 'utf-8', '', 'latin1', { encoding: 'buffer' }, { encoding: 'Hex' }, { encoding: 5 }, { flag: 'a+' }, { flag: 'r', encoding: 'ascii' }, spy({ encoding: 'utf8', flag: 'r' }), spy({ encoding: 'latin1', flag: 'r' }), Object.create({ encoding: 'hex' }), [], new Date(0), () => {}, 5, true, Symbol('s')]) t(typeof o === 'object' ? `read ${JSON.stringify(o)}` : `read ${String(o)}`, () => fs.readFileSync(p('f'), o));
  for (const o of ['latin1', 'hex', { mode: 0o600 }, { mode: '600' }, { mode: -1 }, { flag: 'wx' }, { flag: 'r' }, { flush: true }, { flush: 5 }, spy({ mode: 0o600, flag: 'a' }), Object.create({ flag: 'a' }), Object.freeze({ encoding: 'utf8' })]) { t(`write ${JSON.stringify(o)}`, () => fs.writeFileSync(p('o'), 'abcd', o)); t('  append', () => fs.appendFileSync(p('o'), new Uint8Array([48]), o)); t('  =', () => fs.readFileSync(p('o'), 'latin1')); }
  for (const o of [null, 5, spy({ throwIfNoEntry: false }), Object.create({ throwIfNoEntry: false }), { bigint: false }, { bigint: undefined, throwIfNoEntry: true }]) t('stat', () => typeof fs.statSync(p('zz'), o)); console.log(seen.join());
  for (const v of [5, null, {}, [1]]) { t('write', () => fs.writeFileSync(p('o'), v)); t('write', () => fs.writeSync(1, v)); }
  for (const k of ['existsSync', 'readdirSync', 'mkdirSync', 'unlinkSync', 'realpathSync', 'statSync', 'readFileSync']) for (const v of ['', 'a\0b', k === 'readFileSync' ? {} : 5, new URL('http://x/y')]) t(`${k} ${JSON.stringify(v)}`, () => fs[k](v));
  for (const v of [-1, 1.5, -1.5, 2 ** 31, Infinity, NaN, 3n, '3']) { t('close', () => fs.closeSync(v)); t('write', () => fs.writeSync(v, 'x')); } t('read', () => fs.readFileSync(-1, 'utf8')); t('read', () => fs.readFileSync(-1)); t('write', () => fs.writeFileSync(-1, 'x')); t('write', () => fs.writeFileSync(-1, new Uint8Array(1)));
  for (const v of [Buffer.from('a\0'), new Uint8Array([97, 0])]) { t('NUL', () => fs.statSync(v)); t('NUL', () => fs.existsSync(v)); }
  t('Buffer path', () => fs.readFileSync(Buffer.from(p('f')), 'latin1')); t('URL path', () => fs.existsSync(require('url').pathToFileURL(p('f')))); t('fd, flag', () => { const fd = fs.openSync(p('f')); try { return fs.readFileSync(fd, { flag: 'q', encoding: 'hex' }) + fs.readFileSync(fd, { flag: 'q', encoding: 'utf8' }); } finally { fs.closeSync(fd); } }); t('fd', () => { const fd = fs.openSync(p('f')); try { fs.readSync(fd, Buffer.alloc(1)); return fs.readFileSync(fd, 'latin1') + fs.readFileSync(fd, 'utf8').length; } finally { fs.closeSync(fd); } });
}
{ // mkdir: the first directory made, in the form of the path.
  t('mkdir', () => fs.mkdirSync(p('m', 'n', 'o'), { recursive: true })); t('mkdir', () => fs.mkdirSync(p('m', 'n', 'o'), { recursive: true })); t('mkdir', () => fs.mkdirSync(p('m', 'n', 'q'), { recursive: true, mode: 0o700 })); t('mkdir', () => fs.mkdirSync(p('m', 'r'), 0o755));
  const sep = p('u') + path.sep + path.sep + 'v' + path.sep; unix('mkdir', () => fs.mkdirSync(sep, { recursive: true }), p('u') + '/'); unix('mkdir', () => fs.mkdirSync(`${dir}/x1/../y1`, { recursive: true }), `${dir}/x1`);
  t('file', () => fs.mkdirSync(p('f'), { recursive: true })); t('below a file', () => fs.mkdirSync(p('f', 'x', 'y'), { recursive: true })); t('no parent', () => fs.mkdirSync(p('no', 'x')));
  for (const o of [{ recursive: 1 }, { mode: 'x' }, { recursive: null }, 'x', 0o755]) t(`mkdir ${JSON.stringify(o)}`, () => { const r = fs.mkdirSync(p('o' + typeof o), o); fs.rmSync(p('o' + typeof o), { recursive: true }); return r; });
}
{ // rmSync.
  t('rm', () => fs.rmSync(p('m'))); t('rm', () => fs.rmSync(p('no'))); t('rm', () => fs.rmSync(p('no'), { force: true })); t('rm', () => fs.rmSync(p('m'), { recursive: true })); console.log(fs.existsSync(p('m')));
  unix('rm below a file', () => fs.rmSync(p('f', 'x'), { force: true, recursive: true })); unix('rm below a file', () => fs.rmSync(p('f', 'x')), `ENOTDIR false lstat ENOTDIR: not a directory, lstat '<dir>/f/x'`);
}
{ // A name that ends with a dot or a blank is a name of its own (the Windows API drops that end).
  fs.writeFileSync(p('n'), 'n'); for (const k of ['n.', 'n ', 'n. .']) { t('exists', () => fs.existsSync(p(k))); t('unlink', () => fs.unlinkSync(p(k))); t('rm', () => fs.rmSync(p(k))); t('write', () => fs.writeFileSync(p(k), k)); }
  t('names', () => JSON.stringify(fs.readdirSync(dir).filter((v) => v[0] === 'n').map((v) => [v, fs.readFileSync(p(v), 'utf8')]))); for (const k of ['n.', 'n ']) t('unlink', () => fs.unlinkSync(p(k))); t('rm', () => fs.rmSync(p('n. .'))); t('mkdir', () => fs.mkdirSync(p('n.', 'm '), { recursive: true })); t('names', () => JSON.stringify([fs.readFileSync(p('n'), 'utf8'), fs.readdirSync(p('n.'))]));
}
{ // Names in other encodings, and the walk.
  fs.mkdirSync(p('\u00e9', 'k'), { recursive: true });
  for (const o of ['buffer', 'hex', { encoding: 'latin1', recursive: true }, { encoding: 'buffer', withFileTypes: true }]) t(`readdir ${JSON.stringify(o)}`, () => fs.readdirSync(p('\u00e9'), o).map((v) => Buffer.isBuffer(v) ? v.toString('hex') : typeof v === 'object' ? [v.name.toString(), v.isDirectory()] : v).join());
  // (a system that takes `F` for `f`: the name stays as it was written)
  t('realpath', () => !fs.existsSync(p('F')) || [fs.realpathSync(p('F')), fs.realpathSync(p('F'), 'buffer').toString()].every((v) => v === p('F')));
  for (const f of [fs.realpathSync, fs.realpathSync.native]) for (const o of ['buffer', { encoding: 'hex' }, 'utf8', undefined]) t('realpath', () => { const v = f(p('\u00e9', '.', 'k', '..'), o); return Buffer.isBuffer(v) ? v.toString() : o?.encoding ? Buffer.from(v, 'hex').toString() : v; });
}
fs.writeSync(1, 'one\n'); console.log('two'); fs.writeSync(1, Buffer.from('three\n')); process.stdout.write('four\n'); fs.writeFileSync(1, 'five\n'); fs.appendFileSync(1, 'six\n'); console.log('seven');
fs.rmSync(dir, { recursive: true, force: true });
t('performance', () => { const a = performance; const v = [a === performance, typeof performance.now()]; globalThis.performance = 5; return [...v, performance].join(); });
