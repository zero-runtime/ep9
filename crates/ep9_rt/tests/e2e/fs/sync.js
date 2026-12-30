// The sync forms of node:fs: access, appendFile, chmod, copyFile, link, symlink, readlink, mkdtemp, rename,
// rm, rmdir, truncate, utimes, the calls on an open file.
// node: 24.22.1
// stress-every: 15
'use strict';
const fs = require('fs'), path = require('path');
const { clean, p, say, t, tree } = require('./lib/kit')('fs sync');
const C = fs.constants, win = process.platform === 'win32';
fs.writeFileSync(p('a'), 'hello'); fs.mkdirSync(p('d', 'e'), { recursive: true });
t('access', () => fs.accessSync(p('a'))); t('access rw', () => fs.accessSync(p('a'), C.R_OK | C.W_OK)); t('access none', () => fs.accessSync(p('zz'))); t('access URL', () => fs.accessSync(require('url').pathToFileURL(p('a'))));
t('append', () => fs.appendFileSync(p('a'), ' world')); t('append hex', () => fs.appendFileSync(p('a'), '2121', 'hex')); t('text', () => fs.readFileSync(p('a'), 'utf8'));
t('copy', () => fs.copyFileSync(p('a'), p('b'))); t('copy over', () => { fs.writeFileSync(p('b'), 'a longer text than that of a'); fs.copyFileSync(p('a'), p('b')); return fs.readFileSync(p('b'), 'utf8'); });
t('copy excl', () => fs.copyFileSync(p('a'), p('b'), C.COPYFILE_EXCL)); t('copy excl new', () => fs.copyFileSync(p('a'), p('b2'), C.COPYFILE_EXCL)); t('copy clone', () => { fs.copyFileSync(p('a'), p('c'), C.COPYFILE_FICLONE); return fs.readFileSync(p('c'), 'utf8'); });
t('copy itself', () => { fs.copyFileSync(p('a'), p('a')); return fs.readFileSync(p('a'), 'utf8'); }); t('copy none', () => fs.copyFileSync(p('zz'), p('y'))); t('copy to none', () => fs.copyFileSync(p('a'), p('zz', 'y'))); t('copy mode 8', () => fs.copyFileSync(p('a'), p('b'), 8));
t('link', () => fs.linkSync(p('a'), p('h'))); t('links', () => fs.statSync(p('a')).nlink); t('link again', () => fs.linkSync(p('a'), p('h'))); t('link none', () => fs.linkSync(p('zz'), p('h2')));
t('symlink', () => fs.symlinkSync('a', p('s'))); t('readlink', () => fs.readlinkSync(p('s'))); t('readlink Buffer', () => fs.readlinkSync(p('s'), 'buffer')); t('readlink hex', () => fs.readlinkSync(p('s'), { encoding: 'hex' })); t('readlink none', () => fs.readlinkSync(p('zz'))); t('symlink again', () => fs.symlinkSync('b', p('s')));
t('symlink folder', () => fs.symlinkSync('d', p('sd'), 'dir')); t('is link', () => [fs.lstatSync(p('s')).isSymbolicLink(), fs.statSync(p('s')).isFile(), fs.statSync(p('sd')).isDirectory()]); t('symlink type', () => fs.symlinkSync('a', p('q'), 'other')); t('realpath', () => fs.realpathSync(p('s'))); t('native', () => fs.realpathSync.native(p('sd', 'e')));
t('mkdtemp', () => { const d = fs.mkdtempSync(p('tmp-')); const r = [path.basename(d).length, /^tmp-[A-Za-z0-9]{6}$/.test(path.basename(d)), fs.statSync(d).isDirectory()]; fs.rmdirSync(d); return r; }); t('mkdtemp none', () => fs.mkdtempSync('zz/zz/x-'));
t('mkdtempDisposable', () => { const d = fs.mkdtempDisposableSync(p('tmp-')); fs.writeFileSync(path.join(d.path, 'f'), 'x'); const r = [Object.keys(d).join(), fs.existsSync(d.path)]; d.remove(); r.push(fs.existsSync(d.path)); d[Symbol.dispose](); return r; });
t('rename', () => fs.renameSync(p('b2'), p('b3'))); t('rename over', () => { fs.renameSync(p('b3'), p('c')); return fs.existsSync(p('b3')); }); t('rename none', () => fs.renameSync(p('zz'), p('y'))); t('rename folder', () => { fs.renameSync(p('d'), p('d2')); return fs.existsSync(p('d2', 'e')); });
t('truncate', () => { fs.truncateSync(p('b'), 4); return fs.readFileSync(p('b'), 'utf8'); }); t('truncate longer', () => { fs.truncateSync(p('b'), 6); return fs.readFileSync(p('b')).toString('hex'); }); t('truncate 0', () => { fs.truncateSync(p('b')); return fs.statSync(p('b')).size; }); t('truncate none', () => fs.truncateSync(p('zz')));
t('utimes', () => { fs.utimesSync(p('b'), 1000, new Date(2500)); const s = fs.statSync(p('b')); return [s.atimeMs, s.mtimeMs, s.mtime.toISOString()]; }); t('utimes text', () => { fs.utimesSync(p('b'), '7', 8.25); return fs.statSync(p('b')).mtimeMs; }); t('lutimes', () => { fs.lutimesSync(p('s'), 5, 6); return [fs.lstatSync(p('s')).mtimeMs, fs.statSync(p('s')).mtimeMs !== 6000]; }); t('utimes none', () => fs.utimesSync(p('zz'), 1, 2));
t('chmod', () => { fs.chmodSync(p('b'), 0o444); const r = [(fs.statSync(p('b')).mode & 0o222) === 0]; fs.chmodSync(p('b'), '666'); r.push((fs.statSync(p('b')).mode & 0o200) !== 0); return r; }); t('chmod none', () => fs.chmodSync(p('zz'), 0o644)); t('chown', () => fs.chownSync(p('b'), win ? 0 : -1, win ? 0 : -1)); t('lchown', () => fs.lchownSync(p('s'), win ? 0 : -1, win ? 0 : -1));
{
  const fd = fs.openSync(p('v'), 'w+'); const two = () => [Buffer.alloc(2, '.'), new Uint8Array(3)];
  t('writev', () => fs.writevSync(fd, [Buffer.from('ab'), new Uint8Array([99, 100]), Buffer.alloc(0)])); t('writev at', () => fs.writevSync(fd, [Buffer.from('XY')], 1)); t('writev none', () => fs.writevSync(fd, []));
  t('readv', () => { const b = two(); return [fs.readvSync(fd, b, 0), b[0], Array.from(b[1]).join()]; }); t('readv end', () => fs.readvSync(fd, two(), 99)); t('readv bad', () => fs.readvSync(fd, [1])); t('writev bad', () => fs.writevSync(fd, 'x'));
  t('ftruncate', () => { fs.ftruncateSync(fd, 3); return fs.fstatSync(fd).size; }); t('ftruncate -1', () => { fs.ftruncateSync(fd, -1); return fs.fstatSync(fd).size; }); t('fsync', () => fs.fsyncSync(fd)); t('fdatasync', () => fs.fdatasyncSync(fd)); t('futimes', () => { fs.futimesSync(fd, 3, 4); return fs.fstatSync(fd).mtimeMs; }); t('fchmod', () => fs.fchmodSync(fd, 0o600)); t('fchown', () => fs.fchownSync(fd, win ? 0 : -1, win ? 0 : -1));
  fs.closeSync(fd); for (const [k, ...a] of [['ftruncateSync'], ['fsyncSync'], ['fdatasyncSync'], ['futimesSync', 1, 2], ['fchmodSync', 0o600], ['readvSync', two()], ['writevSync', two()]]) t(`${k} closed`, () => fs[k](fd, ...a));
}
t('statfs', () => { const s = fs.statfsSync(p()); return [Object.keys(s).join(), s.bsize > 0, s.blocks > 0, typeof fs.statfsSync(p(), { bigint: true }).blocks]; });
t('stat bigint', () => { const s = fs.statSync(p('a'), { bigint: true }); return [s.constructor.name, s.size, s.isFile(), Object.keys(s).join(), s.mtimeNs / 1000000n === s.mtimeMs, s.mtime instanceof Date]; });
t('unlink link', () => fs.unlinkSync(p('s'))); t('rmdir', () => fs.rmdirSync(p('d2', 'e'))); t('rmdir none', () => fs.rmdirSync(p('zz'))); fs.writeFileSync(p('d2', 'x'), ''); t('rmdir full', () => { try { fs.rmdirSync(p('d2')); } catch (e) { return [e.code, e.syscall]; } });
t('rm folder', () => fs.rmSync(p('d2'))); t('rm none', () => fs.rmSync(p('zz'))); t('rm force', () => fs.rmSync(p('zz'), { force: true })); t('rm recursive', () => { fs.rmSync(p('d2'), { recursive: true }); return fs.existsSync(p('d2')); }); t('rm link to a folder', () => { fs.mkdirSync(p('t')); fs.writeFileSync(p('t', 'keep'), ''); fs.unlinkSync(p('sd')); fs.symlinkSync(p('t'), p('sd'), 'junction'); fs.rmSync(p('sd'), { recursive: true }); return [fs.existsSync(p('sd')), fs.existsSync(p('t', 'keep'))]; });
say(tree(p()).join(' ').replaceAll('\0', '0'));
// (a separator at the end of the prefix: the new folder is in it)
t('mkdtemp in a folder', () => { fs.mkdirSync(p('in')); const d = fs.mkdtempSync(p('in') + path.sep); return [path.dirname(d), path.basename(d).length, fs.readdirSync(p('in')).length]; }); say(clean('') === '');
