// Every own key of node:fs and node:fs/promises is a named import; descriptors & fs.promises identity.
// node: 24.22.1
// stress-every: 20
import fs, {
  Dir, Dirent, FileReadStream, FileWriteStream, ReadStream, Stats, Utf8Stream, WriteStream,
  _toUnixTimestamp, access, accessSync, appendFile, appendFileSync, chmod, chmodSync, chown,
  chownSync, close, closeSync, constants, copyFile, copyFileSync, cp, cpSync, createReadStream,
  createWriteStream, exists, existsSync, fchmod, fchmodSync, fchown, fchownSync, fdatasync,
  fdatasyncSync, fstat, fstatSync, fsync, fsyncSync, ftruncate, ftruncateSync, futimes,
  futimesSync, glob, globSync, lchmod, lchmodSync, lchown, lchownSync, link, linkSync, lstat,
  lstatSync, lutimes, lutimesSync, mkdir, mkdirSync, mkdtemp, mkdtempDisposableSync, mkdtempSync,
  open, openAsBlob, openSync, opendir, opendirSync, promises, read, readFile, readFileSync,
  readSync, readdir, readdirSync, readlink, readlinkSync, readv, readvSync, realpath,
  realpathSync, rename, renameSync, rm, rmSync, rmdir, rmdirSync, stat, statSync, statfs,
  statfsSync, symlink, symlinkSync, truncate, truncateSync, unlink, unlinkSync, unwatchFile,
  utimes, utimesSync, watch, watchFile, write, writeFile, writeFileSync, writeSync, writev,
  writevSync,
} from 'node:fs';
import * as allFs from 'fs';
import fsp, {
  access as pAccess, appendFile as pAppendFile, chmod as pChmod, chown as pChown,
  constants as pConstants, copyFile as pCopyFile, cp as pCp, glob as pGlob, lchmod as pLchmod,
  lchown as pLchown, link as pLink, lstat as pLstat, lutimes as pLutimes, mkdir as pMkdir,
  mkdtemp as pMkdtemp, mkdtempDisposable as pMkdtempDisposable, open as pOpen, opendir as pOpendir,
  readFile as pReadFile, readdir as pReaddir, readlink as pReadlink, realpath as pRealpath,
  rename as pRename, rm as pRm, rmdir as pRmdir, stat as pStat, statfs as pStatfs,
  symlink as pSymlink, truncate as pTruncate, unlink as pUnlink, utimes as pUtimes,
  watch as pWatch, writeFile as pWriteFile,
} from 'node:fs/promises';
import * as allP from 'fs/promises';
import { createRequire } from 'node:module';

const fsNames = {
  Dir, Dirent, FileReadStream, FileWriteStream, ReadStream, Stats, Utf8Stream, WriteStream,
  _toUnixTimestamp, access, accessSync, appendFile, appendFileSync, chmod, chmodSync, chown,
  chownSync, close, closeSync, constants, copyFile, copyFileSync, cp, cpSync, createReadStream,
  createWriteStream, exists, existsSync, fchmod, fchmodSync, fchown, fchownSync, fdatasync,
  fdatasyncSync, fstat, fstatSync, fsync, fsyncSync, ftruncate, ftruncateSync, futimes,
  futimesSync, glob, globSync, lchmod, lchmodSync, lchown, lchownSync, link, linkSync, lstat,
  lstatSync, lutimes, lutimesSync, mkdir, mkdirSync, mkdtemp, mkdtempDisposableSync, mkdtempSync,
  open, openAsBlob, openSync, opendir, opendirSync, promises, read, readFile, readFileSync,
  readSync, readdir, readdirSync, readlink, readlinkSync, readv, readvSync, realpath,
  realpathSync, rename, renameSync, rm, rmSync, rmdir, rmdirSync, stat, statSync, statfs,
  statfsSync, symlink, symlinkSync, truncate, truncateSync, unlink, unlinkSync, unwatchFile,
  utimes, utimesSync, watch, watchFile, write, writeFile, writeFileSync, writeSync, writev,
  writevSync,
};
const pNames = {
  access: pAccess, appendFile: pAppendFile, chmod: pChmod, chown: pChown, constants: pConstants,
  copyFile: pCopyFile, cp: pCp, glob: pGlob, lchmod: pLchmod, lchown: pLchown, link: pLink,
  lstat: pLstat, lutimes: pLutimes, mkdir: pMkdir, mkdtemp: pMkdtemp,
  mkdtempDisposable: pMkdtempDisposable, open: pOpen, opendir: pOpendir, readFile: pReadFile,
  readdir: pReaddir, readlink: pReadlink, realpath: pRealpath, rename: pRename, rm: pRm,
  rmdir: pRmdir, stat: pStat, statfs: pStatfs, symlink: pSymlink, truncate: pTruncate,
  unlink: pUnlink, utimes: pUtimes, watch: pWatch, writeFile: pWriteFile,
};

let fsBad = 0;
for (const k of Object.keys(fsNames)) {
  if (fsNames[k] !== fs[k] || fsNames[k] !== allFs[k]) fsBad++;
}
console.log('fs count', Object.keys(fsNames).length, 'bad', fsBad);
console.log('fs missing', Object.keys(fs).filter((k) => !(k in allFs)).join() || 'none');

let pBad = 0;
for (const k of Object.keys(pNames)) {
  if (pNames[k] !== fsp[k] || pNames[k] !== allP[k]) pBad++;
}
console.log('promises count', Object.keys(pNames).length, 'bad', pBad);
console.log('promises missing', Object.keys(fsp).filter((k) => !(k in allP)).join() || 'none');

const req = createRequire(import.meta.url);
console.log('identity', promises === fsp, fsp === req('fs/promises'), fsp === req('node:fs').promises);

const pDesc = Object.getOwnPropertyDescriptor(fs, 'promises');
console.log('promises desc', typeof pDesc.get, pDesc.set, pDesc.enumerable, pDesc.configurable);
const uDesc = Object.getOwnPropertyDescriptor(fs, 'Utf8Stream');
console.log('Utf8Stream desc', typeof uDesc.get, uDesc.set, uDesc.enumerable, uDesc.configurable);
const fDesc = Object.getOwnPropertyDescriptor(fs, 'F_OK');
console.log('F_OK desc', typeof fDesc.get, fDesc.set, fDesc.enumerable, fDesc.configurable);

// Overwriting fs.promises does not change require('fs/promises').
Object.defineProperty(fs, 'promises', { value: 123, configurable: true, enumerable: true });
console.log('after overwrite', fs.promises, req('fs/promises') === fsp);
Object.defineProperty(fs, 'promises', pDesc);
console.log('restored', fs.promises === fsp);
