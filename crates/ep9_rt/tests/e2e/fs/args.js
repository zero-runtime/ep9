// The checks of the arguments of node:fs, and which one comes first.
// node: 24.22.1
// stress-every: 100
'use strict';
const fs = require('fs');
const { say, t, pr } = require('./lib/kit')('fs args');
const none = () => {}, u = undefined;
const lists = [[], [1], [{}], ['a\0b'], ['x'], ['x', {}], ['x', 1.5], ['x', none], ['x', null], ['x', -1], [Symbol('s')], ['x', NaN, 1, none], ['x', 'y', 'z', none], [2 ** 32], [-1, 1, none]];
const names = ['access', 'chmod', 'chown', 'copyFile', 'fchmod', 'fchown', 'ftruncate', 'futimes', 'lchown', 'link', 'lutimes', 'mkdtemp', 'open', 'opendir', 'readlink', 'readv', 'rename', 'rmdir', 'statfs', 'symlink', 'truncate', 'unlink', 'utimes', 'writev', 'cp', 'fsync', 'fdatasync'];
for (const k of names) {
  for (const [i, a] of lists.entries()) {
    // (with a callback, a call may be good: its file `x` is in no folder of this program)
    if (typeof a.at(-1) === 'function') a[0] = a[0] === 'x' ? 'zz/x' : a[0];
    t(`${k} ${i}`, () => fs[k](...a));
  }
}
for (const k of ['accessSync', 'chmodSync', 'copyFileSync', 'fchmodSync', 'fchownSync', 'fsyncSync', 'futimesSync', 'linkSync', 'mkdtempSync', 'opendirSync', 'readlinkSync', 'renameSync', 'rmSync', 'rmdirSync', 'truncateSync', 'unlinkSync', 'utimesSync', 'cpSync']) for (const a of [[], [{}], ['a\0b', 'c'], ['zz', 'zz/x', {}], ['zz', 'zz/x', 1.5]]) t(k, () => fs[k](...a));
t('lengths', () => Object.entries(fs).filter(([k, v]) => typeof v === 'function' && !/^[A-Z_]|lchmod/.test(k)).map(([k, v]) => `${k}:${v.name === k ? '' : v.name}${v.length}`).sort().join(' '));
// (watch has another name on macOS)
t('promises', () => Object.entries(fs.promises).filter(([k]) => k !== 'watch').map(([k, v]) => (typeof v === 'function' ? `${k}:${v.name === k ? '' : v.name}${v.length}` : k)).sort().join(' '));
t('forms', () => ['constants', 'promises', 'F_OK', 'Dir', 'ReadStream'].map((k) => { const d = Object.getOwnPropertyDescriptor(fs, k); return `${k} ${d.enumerable} ${d.configurable}`; }));
t('readlinkSync', () => fs.readlinkSync(5, 'utf8', 'x', 'y'));
t('constants', () => [fs.constants === fs.promises.constants, Object.getPrototypeOf(fs.constants), Object.isFrozen(fs.constants), fs.constants.COPYFILE_EXCL, fs.constants.R_OK, fs.constants.O_RDWR, fs.constants.S_IFMT, 'UV_FS_COPYFILE_FICLONE' in fs.constants]);
(async () => {
  for (const [k, ...a] of [['access'], ['access', 'x', 'y'], ['appendFile', 'zz/x', 5], ['chmod', 'x'], ['chown', 'x', 'y'], ['copyFile', 'x'], ['copyFile', 'x', 'y', 99], ['cp', 'x'], ['link', 'x'], ['mkdtemp'], ['open', 'x', 'nope'], ['opendir', 'x', { bufferSize: 'x' }], ['readlink', {}], ['realpath'], ['rename', 'x'], ['rm', 'x', { force: 1 }], ['rmdir', 1], ['symlink', 'x'], ['truncate', 'x', 'y'], ['unlink'], ['utimes', 'x', 'y', 'z'], ['utimes', 'x', u, 1]]) await pr(`promises.${k}`, () => fs.promises[k](...a));
})();
