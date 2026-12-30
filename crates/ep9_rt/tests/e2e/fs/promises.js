// node:fs/promises: the results, the errors, constants.
// node: 24.22.1
// stress-every: 30
'use strict';
const fs = require('fs'), path = require('path'), P = require('fs/promises');
const { p, pr, say } = require('./lib/kit')('fs promises');
const id = process.platform === 'win32' ? 0 : -1;
(async () => {
  say(P === fs.promises, P.constants === fs.constants); fs.mkdirSync(p('d'));
  await pr('writeFile', () => P.writeFile(p('a'), 'one')); await pr('appendFile', () => P.appendFile(p('a'), ' two')); await pr('appendFile options', () => P.appendFile(p('n'), 'x', { mode: 0o600, flush: true })); await pr('readFile', () => P.readFile(p('a'), 'utf8')); await pr('appendFile none', () => P.appendFile(p('zz', 'x'), 'x'));
  await pr('writeFile iterator', async () => { await P.writeFile(p('it'), (async function* () { yield 'x'; yield 'y'; })()); return P.readFile(p('it'), 'utf8'); }); await pr('writeFile array', async () => { await P.writeFile(p('it'), ['1', '2']); return P.readFile(p('it'), 'utf8'); });
  await pr('access', () => P.access(p('a'))); await pr('access mode', () => P.access(p('a'), P.constants.R_OK)); await pr('access none', () => P.access(p('zz')));
  await pr('copyFile', () => P.copyFile(p('a'), p('b'))); await pr('copyFile excl', () => P.copyFile(p('a'), p('b'), P.constants.COPYFILE_EXCL)); await pr('copyFile none', () => P.copyFile(p('zz'), p('b')));
  await pr('rename', () => P.rename(p('b'), p('c'))); await pr('rename none', () => P.rename(p('b'), p('c'))); await pr('link', () => P.link(p('a'), p('l'))); await pr('symlink', () => P.symlink('a', p('s'))); await pr('symlink bad', () => P.symlink('a', p('s2'), 'q')); await pr('readlink', () => P.readlink(p('s'))); await pr('readlink Buffer', () => P.readlink(p('s'), 'buffer'));
  await pr('realpath', () => P.realpath(p('s'))); await pr('realpath options', () => P.realpath(p('s'), { encoding: 'buffer' })); await pr('realpath none', () => P.realpath(p('zz')));
  await pr('mkdtemp', async () => { const d = await P.mkdtemp(p('t-')); const r = [path.basename(d).length, fs.existsSync(d)]; await P.rmdir(d); return r; });
  await pr('mkdtempDisposable', async () => { let q; const r = []; { await using d = await P.mkdtempDisposable(p('t-')); q = d.path; r.push(Object.keys(d).join(), fs.existsSync(q)); } r.push(fs.existsSync(q)); return r; });
  await pr('truncate', async () => { await P.truncate(p('c'), 2); return P.readFile(p('c'), 'utf8'); }); await pr('truncate none', () => P.truncate(p('zz'))); await pr('utimes', async () => { await P.utimes(p('c'), 1, new Date(2000)); return (await P.stat(p('c'))).mtimeMs; }); await pr('lutimes', async () => { await P.lutimes(p('s'), 1, 3); return (await P.lstat(p('s'))).mtimeMs; });
  await pr('chmod', () => P.chmod(p('c'), 0o600)); await pr('chown', () => P.chown(p('c'), id, id)); await pr('lchown', () => P.lchown(p('s'), id, id)); await pr('stat bigint', async () => (await P.stat(p('a'), { bigint: true })).size); await pr('lstat bigint', async () => (await P.lstat(p('s'), { bigint: true })).isSymbolicLink()); await pr('statfs', async () => Object.keys(await P.statfs(p())).join());
  await pr('unlink', () => P.unlink(p('l'))); await pr('unlink none', () => P.unlink(p('l'))); await pr('rm none', () => P.rm(p('zz'))); await pr('rm force', () => P.rm(p('zz'), { force: true })); await pr('rm folder', () => P.rm(p('d'))); await pr('rmdir', () => P.rmdir(p('d'))); await pr('rmdir none', () => P.rmdir(p('d')));
  await pr('rm recursive', async () => { fs.mkdirSync(p('r', 's', 't'), { recursive: true }); fs.writeFileSync(p('r', 's', 'f'), ''); await P.rm(p('r'), { recursive: true, maxRetries: 2, retryDelay: 1 }); return fs.existsSync(p('r')); });
  // (all at once: each result comes to its own call)
  say(await Promise.all(Array.from({ length: 20 }, async (_, i) => { await P.writeFile(p(`m${i}`), `${i}`); await P.rename(p(`m${i}`), p(`q${i}`)); const v = await P.readFile(p(`q${i}`), 'utf8'); await P.unlink(p(`q${i}`)); return v; })));
  say(fs.readdirSync(p()).join());
})();
