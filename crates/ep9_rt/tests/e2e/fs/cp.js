// fs.cp in its three forms: folders, links, filter, force, errorOnExist, mode, times, the refusals.
// node: 24.22.1
// stress-every: 90
'use strict';
const fs = require('fs'), P = fs.promises, path = require('path');
const { clean, dir, p, pr, say, t, tree } = require('./lib/kit')('fs cp');
let n = 0;
const run = async (label, src, options, prepare) => {
  for (const form of ['sync', 'callback', 'promise']) {
    const to = `o${n++}`, own = (v) => String(v).replaceAll(to, 'O'); if (prepare) prepare(p(to));
    const args = options === undefined ? [p(src), p(to)] : [p(src), p(to), options];
    try { say(label, form, '=>', form === 'sync' ? fs.cpSync(...args) : form === 'promise' ? await P.cp(...args) : await new Promise((a, b) => fs.cp(...args, (e, ...more) => (e ? b(e) : a(more.length))))); } catch (e) { say(label, form, own(`${e.name} ${e.code} ${e.message}`)); }
    let left; try { left = fs.lstatSync(p(to)).isDirectory() ? tree(p(to)).join(' ') : fs.readFileSync(p(to), 'utf8'); } catch (e) { left = e.code; } say('  ', own(left)); fs.rmSync(p(to), { recursive: true, force: true });
  }
};
(async () => {
  fs.mkdirSync(p('a', 's', 't'), { recursive: true }); fs.writeFileSync(p('a', 'f'), 'F'); fs.writeFileSync(p('a', 's', 'g'), 'G'); fs.writeFileSync(p('a', 's', 't', 'h'), 'H'); fs.cpSync(p('a'), p('links'), { recursive: true }); fs.symlinkSync('f', p('links', 'lf'));
  await run('file', 'a/f'); await run('no recursive', 'a'); await run('folder', 'a', { recursive: true }); await run('links', 'links', { recursive: true, verbatimSymlinks: true }); await run('none', 'zz');
  await run('filter', 'a', { recursive: true, filter: (s) => !s.endsWith('g') }); await run('filter none', 'a', { recursive: true, filter: () => false }); await run('filter 1', 'a', { recursive: true, filter: 1 });
  { const seen = []; fs.cpSync(p('a'), p('x'), { recursive: true, filter: (s, d) => { seen.push(clean(`${path.relative(dir, s)}>${path.relative(dir, d)}`)); return true; } }); say(seen.sort()); }
  { const filter = async (s) => !s.endsWith('h'); await P.cp(p('a'), p('y'), { recursive: true, filter }); say(tree(p('y'))); t('async filter', () => fs.cpSync(p('a'), p('y2'), { recursive: true, filter })); }
  const old = (d) => { fs.mkdirSync(path.join(d, 's'), { recursive: true }); fs.writeFileSync(path.join(d, 'f'), 'old'); fs.writeFileSync(path.join(d, 'keep'), 'K'); }, file = (d) => fs.writeFileSync(d, 'x');
  await run('over', 'a', { recursive: true }, old); await run('no force', 'a', { recursive: true, force: false }, old); await run('file over', 'a/f', undefined, file); await run('file no force', 'a/f', { force: false }, file); await run('file errorOnExist', 'a/f', { force: false, errorOnExist: true }, file); await run('mode excl', 'a/f', { mode: 1 }, file); await run('mode 99', 'a/f', { mode: 99 });
  await run('folder on file', 'a', { recursive: true }, file); await run('file on folder', 'a/f', undefined, (d) => fs.mkdirSync(d));
  fs.utimesSync(p('a', 'f'), 1000, 2000); for (const preserveTimestamps of [true]) { fs.cpSync(p('a'), p('k'), { recursive: true, preserveTimestamps }); await P.cp(p('a'), p('k2'), { recursive: true, preserveTimestamps }); say(preserveTimestamps, fs.statSync(p('k', 'f')).mtimeMs === 2000000, fs.statSync(p('k2', 'f')).mtimeMs === 2000000); fs.rmSync(p('k'), { recursive: true }); fs.rmSync(p('k2'), { recursive: true }); }
  t('options 1', () => fs.cpSync('a', 'b', 1)); t('both', () => fs.cpSync('a', 'b', { dereference: true, verbatimSymlinks: true })); t('recursive 1', () => fs.cpSync('a', 'b', { recursive: 1 })); await pr('both', () => P.cp('a', 'b', { dereference: true, verbatimSymlinks: true }));
  await pr('itself', () => P.cp(p('a'), p('a'), { recursive: true })); await pr('below itself', () => P.cp(p('a'), p('a', 's', 'x'), { recursive: true })); t('itself', () => { try { fs.cpSync(p('a'), p('a'), { recursive: true }); } catch (e) { return e.code; } }); t('below itself', () => { try { fs.cpSync(p('a'), p('a', 's', 'x'), { recursive: true }); } catch (e) { return e.code; } });
  say(tree(p('a')));
})();
