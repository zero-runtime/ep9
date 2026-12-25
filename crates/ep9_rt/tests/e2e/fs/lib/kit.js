// The helper of the programs of this folder: a folder of its own for each program, and texts with no
// path, number or order that a system has for itself.
'use strict';
const fs = require('fs'), os = require('os'), path = require('path');
module.exports = (name) => {
  const dir = path.join(fs.realpathSync(os.tmpdir()), `ep9 ${name} ${process.pid}`);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir);
  process.on('exit', () => fs.rmSync(dir, { recursive: true, force: true }));
  const p = (...a) => path.join(dir, ...a);
  // (Windows: the errors have full paths, and the name of the folder for temporary files has a short form)
  const long = fs.realpathSync.native(dir);
  const clean = (v) => String(v).replaceAll('\\\\?\\', '').replaceAll(long, '<dir>').replaceAll(dir, '<dir>').replaceAll(process.cwd() + path.sep, '').replaceAll('\\', '/');
  const err = (e) => [e.name, e.code, e.syscall ?? '-', e.path === undefined ? '-' : clean(e.path), e.dest === undefined ? '-' : clean(e.dest), clean(e.message)].join(' | ');
  const show = (v) => {
    if (v instanceof Error) return err(v);
    if (Buffer.isBuffer(v)) return `Buffer ${clean(v)}`;
    if (typeof v === 'bigint') return `${v}n`;
    if (Array.isArray(v)) return `[${v.map(show).join(', ')}]`;
    if (v !== null && typeof v === 'object') return `${v.constructor?.name} {${Object.keys(v).join()}}`;
    return clean(v);
  };
  const say = (...a) => console.log(...a.map(show));
  const t = (label, f) => { try { say(label, '=>', f()); } catch (e) { say(label, 'threw', e); } };
  const pr = async (label, f) => { try { say(label, '->', await f()); } catch (e) { say(label, 'rejected', e); } };
  // The callback form of `fs[k]`: how many arguments, before or after the call returned.
  const cb = (label, k, ...a) => new Promise((done) => {
    let sync = true;
    try {
      const r = fs[k](...a, (...v) => { say(label, sync ? 'sync!' : 'later', v.length, ...v); done(); });
      if (r !== undefined) say(label, 'returned', r);
    } catch (e) { say(label, 'threw', e); done(); }
    sync = false;
  });
  // The tree below a folder: `name/`, `name=text`, `name->target`.
  const tree = (d, base = d) => fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1)).flatMap((e) => {
    const at = path.join(d, e.name), name = path.relative(base, at);
    if (e.isDirectory()) return [`${name}/`, ...tree(at, base)];
    return [e.isSymbolicLink() ? `${name}->${fs.readlinkSync(at)}` : `${name}=${fs.readFileSync(at, 'latin1')}`];
  });
  return { cb, clean, dir, p, pr, say, t, tree };
};
