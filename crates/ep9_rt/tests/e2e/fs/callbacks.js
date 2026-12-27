// The callback forms of node:fs: the arguments of the callback, its time, the errors, util.promisify.
// node: 24.22.1
// stress-every: 30
'use strict';
const fs = require('fs'), path = require('path'), { promisify } = require('util');
const { cb, p, say, t } = require('./lib/kit')('fs callbacks');
const none = () => {}, win = process.platform === 'win32', id = win ? 0 : -1;
(async () => {
  fs.writeFileSync(p('a'), 'hello world\nline two'); fs.mkdirSync(p('d'));
  await cb('access', 'access', p('a')); await cb('access mode', 'access', p('a'), 4); await cb('access none', 'access', p('zz')); await cb('exists', 'exists', p('a')); await cb('exists none', 'exists', p('zz')); await cb('exists {}', 'exists', {});
  say('promisify', await promisify(fs.exists)(p('a')), await promisify(fs.access)(p('a')));
  let fd = await new Promise((r) => fs.open(p('a'), (e, n) => { say('open', e, typeof n); r(n); }));
  const text = (label, ...a) => new Promise((r) => { try { fs.read(fd, ...a, (e, n, b) => { say(label, e, n, b && b.length, b && b.toString('latin1', 0, 12).replaceAll('\0', '0')); r(); }); } catch (e) { say(label, 'threw', e); r(); } });
  await text('read'); await text('read options', { position: 0, length: 5 }); await text('read Buffer, options', Buffer.alloc(4), { position: 6 }); await text('read all', Buffer.alloc(9), 1, 4, 2); await text('read bigint', Buffer.alloc(9), 1, 4, 2n); await text('read 0', Buffer.alloc(9), 0, 0, 0); await text('read null', Buffer.alloc(3), 0, 3, null);
  await text('read offset', Buffer.alloc(9), 10, 1, 0); await text('read length', Buffer.alloc(9), 0, 11, 0); await text('read {}', {}, 0, 11, 0); await text('read null buffer', null); await text('read 1', 1); await text('read empty', Buffer.alloc(0), 0, 1, 0);
  say('promisify read', await promisify(fs.read)(fd, Buffer.alloc(3), 0, 3, 0)); say('promisify readv', await promisify(fs.readv)(fd, [Buffer.alloc(3)], 0));
  await cb('readv', 'readv', fd, [Buffer.alloc(2), Buffer.alloc(3)], 0); await cb('readv 1', 'readv', fd, [1], 0); await cb('readv none', 'readv', fd, [], 0); await cb('fstat', 'fstat', fd); await cb('fstat bigint', 'fstat', fd, { bigint: true });
  await cb('close', 'close', fd); await cb('close again', 'close', fd); await cb('fstat closed', 'fstat', fd);
  fd = fs.openSync(p('b'), 'w');
  await cb('write', 'write', fd, 'abc\u00e9'); await cb('write at', 'write', fd, 'XY', 1); await cb('write hex', 'write', fd, '4142', null, 'hex'); await cb('write Buffer', 'write', fd, Buffer.from('0123456'), 2, 3); await cb('write options', 'write', fd, Buffer.from('0123456'), { offset: 5 }); await cb('write at 0', 'write', fd, Buffer.from('Q'), 0, 1, 0);
  await cb('write {}', 'write', fd, {}); await cb('write bad hex', 'write', fd, 'abc', 0, 'hex'); await cb('write offset', 'write', fd, Buffer.alloc(3), 4); await cb('write length', 'write', fd, Buffer.alloc(3), 0, 9); say('promisify write', await promisify(fs.write)(fd, 'zz'));
  await cb('writev', 'writev', fd, [Buffer.from('ab'), Buffer.from('cd')]); await cb('writev none', 'writev', fd, []);
  await cb('ftruncate', 'ftruncate', fd, 12); await cb('fsync', 'fsync', fd); await cb('fdatasync', 'fdatasync', fd); await cb('futimes', 'futimes', fd, 10, new Date(20000)); await cb('fchmod', 'fchmod', fd, 0o600); await cb('fchown', 'fchown', fd, id, id); fs.closeSync(fd);
  say(JSON.stringify(fs.readFileSync(p('b'), 'latin1')), fs.statSync(p('b')).mtimeMs);
  await cb('writeFile', 'writeFile', p('w'), 'data'); await cb('writeFile options', 'writeFile', p('w'), Buffer.from('more'), { flag: 'a', mode: 0o600, flush: true }); await cb('writeFile {}', 'writeFile', p('w'), {}); await cb('writeFile flush', 'writeFile', p('w'), 'x', { flush: 1 }); await cb('writeFile none', 'writeFile', p('zz', 'x'), 'x');
  await cb('appendFile', 'appendFile', p('w'), '+1'); await cb('appendFile hex', 'appendFile', p('w'), '2b32', 'hex'); say(fs.readFileSync(p('w'), 'utf8'));
  { const ac = new AbortController(); ac.abort(); await cb('writeFile aborted', 'writeFile', p('ab'), 'x', { signal: ac.signal }); say(fs.existsSync(p('ab'))); }
  await cb('truncate', 'truncate', p('w'), 3); await cb('truncate 0', 'truncate', p('w')); await cb('truncate none', 'truncate', p('zz')); await cb('truncate bad', 'truncate', p('w'), 'x'); say(fs.statSync(p('w')).size);
  await cb('mkdir', 'mkdir', p('m')); await cb('mkdir again', 'mkdir', p('m')); await cb('mkdir recursive', 'mkdir', p('m', 'x', 'y'), { recursive: true }); await cb('mkdir recursive again', 'mkdir', p('m', 'x', 'y'), { recursive: true }); await cb('mkdir recursive 1', 'mkdir', p('m'), { recursive: 1 });
  await new Promise((r) => fs.mkdtemp(p('t-'), (e, d) => { say('mkdtemp', e, path.basename(d).length, fs.existsSync(d)); fs.rmdirSync(d); r(); })); await new Promise((r) => fs.mkdtemp(p('t-'), 'buffer', (e, d) => { say('mkdtemp', e, Buffer.isBuffer(d)); fs.rmdirSync(d); r(); }));
  await cb('symlink', 'symlink', 'a', p('s')); await cb('symlink type', 'symlink', 'a', p('s2'), 'file'); await cb('symlink bad', 'symlink', 'a', p('s3'), 'xx'); await cb('symlink again', 'symlink', 'a', p('s')); await cb('readlink', 'readlink', p('s')); await cb('readlink hex', 'readlink', p('s'), 'hex'); await cb('readlink bad', 'readlink', p('s'), 'nope'); await cb('readlink none', 'readlink', p('zz'));
  await cb('realpath', 'realpath', p('s')); await cb('realpath Buffer', 'realpath', p('s'), 'buffer'); await cb('realpath native', 'realpath', p('s')); await cb('link', 'link', p('a'), p('l')); await cb('rename', 'rename', p('s2'), p('s4')); await cb('rename none', 'rename', p('zz'), p('s4')); await cb('copyFile', 'copyFile', p('a'), p('c')); await cb('copyFile excl', 'copyFile', p('a'), p('c'), 1);
  await cb('utimes', 'utimes', p('a'), '100', '200.5'); say(fs.statSync(p('a')).atimeMs, fs.statSync(p('a')).mtimeMs); await cb('lutimes', 'lutimes', p('s'), 1, 2); await cb('utimes x', 'utimes', p('a'), 'x', 1); await cb('chmod', 'chmod', p('a'), '600'); await cb('chmod 9', 'chmod', p('a'), '9'); await cb('chown', 'chown', p('a'), id, id); await cb('lchown', 'lchown', p('s'), id, id);
  await cb('statfs', 'statfs', p()); await cb('statfs none', 'statfs', p('zz')); await cb('unlink', 'unlink', p('s')); await cb('unlink none', 'unlink', p('zz'));
  await cb('rmdir', 'rmdir', p('d')); await cb('rmdir none', 'rmdir', p('zz')); await cb('rmdir retries', 'rmdir', p('d'), { maxRetries: -1 }); await cb('rm', 'rm', p('m'), { recursive: true }); await cb('rm none', 'rm', p('zz')); await cb('rm force', 'rm', p('zz'), { force: true }); await cb('rm file', 'rm', p('w')); fs.mkdirSync(p('d')); await cb('rm folder', 'rm', p('d')); await cb('rm 1', 'rm', p('d'), { recursive: 1 });
  const order = []; const done = new Promise((r) => { fs.access(p('a'), () => { order.push('access'); r(); }); }); process.nextTick(() => order.push('tick')); Promise.resolve().then(() => order.push('job')); order.push('sync'); await done; say(order);
  t('no callback', () => fs.unlink(p('a'))); t('no callback', () => fs.close(1, 5)); t('no callback', () => fs.mkdtemp(p('t-'))); say(fs.readdirSync(p()).join(), typeof none);
})();
