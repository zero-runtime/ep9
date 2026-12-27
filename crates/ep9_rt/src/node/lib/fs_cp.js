// Ported for ep9 from Node.js lib/internal/fs/cp/cp.js, lib/internal/fs/cp/cp-sync.js (modified versions
// of the copy and copySync of fs-extra) and validateCpOptions of lib/internal/fs/utils.js. Read from the
// sources in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
//
// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// ep9 changes: no primordials and no internal modules. The parts of cpSync that node has in its binding
// are in node/fs/cp.rs.
//
//   cpSync   check the paths ─► a file, a link ─► here       a folder with no filter ─► m.cpCopyDir
//   cp       one step in the next POLL phase for each call of the system: the loop goes on between them
//
// The completion value is a function (n, checks, m, more) -> { fs, promises }.
(function (n, checks, m, more) {
  'use strict';

  const { errors, getValidatedPath, lazyPath, systemError, validateBoolean, validateInt32 } = checks;
  const { makeCallback, opPromise } = more.inner;
  const { validateFunction, validateObject, makeNodeErrorWithCode, determineSpecificType } = errors();
  const { dirname, isAbsolute, join, parse, resolve, sep } = lazyPath();
  const { chmod, copyFile, readlink, symlink, unlink, utimes } = more.promises;
  const { lstat, mkdir, stat } = n.promises;
  const sync = more.fs;

  const ERR_INCOMPATIBLE_OPTION_PAIR = makeNodeErrorWithCode(TypeError, 'ERR_INCOMPATIBLE_OPTION_PAIR',
    (a, b) => `Option "${a}" cannot be used in combination with option "${b}"`);
  const ERR_INVALID_RETURN_VALUE = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_RETURN_VALUE',
    (input, name, value) => `Expected ${input} to be returned from the "${name}" function but got ` +
                            `${determineSpecificType(value)}.`);

  const kPrefix = {
    ERR_FS_CP_DIR_TO_NON_DIR: 'Cannot overwrite non-directory with directory',
    ERR_FS_CP_EEXIST: 'Target already exists',
    ERR_FS_CP_EINVAL: 'Invalid src or dest',
    ERR_FS_CP_FIFO_PIPE: 'Cannot copy a FIFO pipe',
    ERR_FS_CP_NON_DIR_TO_DIR: 'Cannot overwrite directory with non-directory',
    ERR_FS_CP_SOCKET: 'Cannot copy a socket file',
    ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY: 'Cannot overwrite symlink in subdirectory of self',
    ERR_FS_CP_UNKNOWN: 'Cannot copy an unknown file type',
    ERR_FS_EISDIR: 'Path is a directory',
  };
  // The C numbers of the codes: the same on each system.
  const kErrno = { EEXIST: 17, ENOTDIR: 20, EISDIR: 21, EINVAL: 22 };
  const cpError = (key, code, message, path) =>
    systemError(key, kPrefix[key], { message, path, syscall: 'cp', errno: kErrno[code], code });
  const existsError = (dest) => cpError('ERR_FS_CP_EEXIST', 'EEXIST', `${dest} already exists`, dest);
  const subdirError = (src, dest, path) =>
    cpError('ERR_FS_CP_EINVAL', 'EINVAL', `cannot copy ${src} to a subdirectory of self ${dest}`, path);
  const overwriteError = (dest, src, path) =>
    cpError('ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY', 'EINVAL', `cannot overwrite ${dest} with ${src}`, path);

  const isPromise = (value) => {
    try {
      Promise.prototype.then.call(value, undefined, () => {});
      return true;
    } catch {
      return false;
    }
  };

  const defaultCpOptions = {
    dereference: false,
    errorOnExist: false,
    filter: undefined,
    force: true,
    preserveTimestamps: false,
    recursive: false,
    verbatimSymlinks: false,
  };

  function validateCpOptions(options) {
    if (options === undefined)
      return { ...defaultCpOptions };
    validateObject(options, 'options');
    options = { ...defaultCpOptions, ...options };
    validateBoolean(options.dereference, 'options.dereference');
    validateBoolean(options.errorOnExist, 'options.errorOnExist');
    validateBoolean(options.force, 'options.force');
    validateBoolean(options.preserveTimestamps, 'options.preserveTimestamps');
    validateBoolean(options.recursive, 'options.recursive');
    validateBoolean(options.verbatimSymlinks, 'options.verbatimSymlinks');
    if (options.mode == null) options.mode = 0;
    else validateInt32(options.mode, 'mode', 0, 7);
    if (options.dereference === true && options.verbatimSymlinks === true) {
      throw new ERR_INCOMPATIBLE_OPTION_PAIR('dereference', 'verbatimSymlinks');
    }
    if (options.filter !== undefined) {
      validateFunction(options.filter, 'options.filter');
    }
    return options;
  }

  const normalizePathToArray = (path) => resolve(path).split(sep).filter(Boolean);

  // Return true if dest is a subdir of src, otherwise false.
  // It only checks the path strings.
  function isSrcSubdir(src, dest) {
    const srcArr = normalizePathToArray(src);
    const destArr = normalizePathToArray(dest);
    return srcArr.every((cur, i) => destArr[i] === cur);
  }

  const fileIsNotWritable = (srcMode) => (srcMode & 0o200) === 0;
  const isPlainFile = (stats) => stats.isFile() || stats.isCharacterDevice() || stats.isBlockDevice();

  // ---- cpSync ----

  const statSync = (path, link, bigint) => {
    const numbers = n.stat(path, link, bigint, bigint);
    return numbers && n.statsOf(numbers);
  };

  function shouldCopySync(src, dest, opts) {
    if (!opts.filter) return true;
    const shouldCopy = opts.filter(src, dest);
    if (isPromise(shouldCopy)) {
      throw new ERR_INVALID_RETURN_VALUE('boolean', 'filter', shouldCopy);
    }
    return shouldCopy;
  }

  function cpSyncFn(src, dest, opts) {
    if (!shouldCopySync(src, dest, opts)) return;

    m.cpCheckPaths(src, dest, opts.dereference, opts.recursive, opts.filter !== undefined);

    return copySync(src, dest, opts);
  }

  function copySync(src, dest, opts) {
    const srcStat = statSync(src, !opts.dereference, false);
    const destStat = statSync(dest, !opts.dereference, true);

    if (srcStat.isDirectory() && opts.recursive) {
      return onDirSync(srcStat, destStat, src, dest, opts);
    } else if (isPlainFile(srcStat)) {
      return onFileSync(srcStat, destStat, src, dest, opts);
    } else if (srcStat.isSymbolicLink()) {
      return onLinkSync(destStat, src, dest, opts.verbatimSymlinks);
    }
    // (node: an assertion fails. In a folder with a filter such a file comes here.)
    throw specialError(srcStat, dest) ??
      cpError('ERR_FS_EISDIR', 'EISDIR', `${src} is a directory (not copied)`, src);
  }

  function onFileSync(srcStat, destStat, src, dest, opts) {
    if (!destStat) return copyFileSync(srcStat, src, dest, opts);

    if (opts.force) {
      return m.cpOverrideFile(src, dest, opts.mode, opts.preserveTimestamps);
    }

    if (opts.errorOnExist) throw existsError(dest);
  }

  function copyFileSync(srcStat, src, dest, opts) {
    sync.copyFileSync(src, dest, opts.mode);
    if (opts.preserveTimestamps) {
      // Make sure the file is writable before setting the timestamp
      // otherwise open fails with EPERM when invoked with 'r+'
      // (through utimes call)
      if (fileIsNotWritable(srcStat.mode)) sync.chmodSync(dest, srcStat.mode | 0o200);
      setDestTimestampsSync(src, dest);
    }
    return sync.chmodSync(dest, srcStat.mode);
  }

  function setDestTimestampsSync(src, dest) {
    // The initial srcStat.atime cannot be trusted
    // because it is modified by the read(2) system call
    // (See https://nodejs.org/api/fs.html#fs_stat_time_values)
    const updatedSrcStat = statSync(src, false, false);
    return sync.utimesSync(dest, updatedSrcStat.atime, updatedSrcStat.mtime);
  }

  function onDirSync(srcStat, destStat, src, dest, opts) {
    if (!destStat) return copyDirSync(src, dest, opts, true, srcStat.mode);
    if (opts.errorOnExist && !opts.force) throw existsError(dest);
    return copyDirSync(src, dest, opts);
  }

  function copyDirSync(src, dest, opts, mkDir, srcMode) {
    if (!opts.filter) {
      return m.cpCopyDir(src, dest,
                         opts.force,
                         opts.dereference,
                         opts.errorOnExist,
                         opts.verbatimSymlinks,
                         opts.preserveTimestamps);
    }

    if (mkDir) n.mkdir(dest, 0o777, false);

    const dir = m.openDir(src, false);
    try {
      let list;
      while ((list = m.readDir(dir, 32, false)) !== undefined) {
        for (let i = 0; i < list.length; i += 2) {
          const srcItem = join(src, list[i]);
          const destItem = join(dest, list[i]);
          if (shouldCopySync(srcItem, destItem, opts)) copySync(srcItem, destItem, opts);
        }
      }
    } finally {
      m.closeDir(dir);
      if (opts.preserveTimestamps) setDestTimestampsSync(src, dest);
      if (srcMode !== undefined) sync.chmodSync(dest, srcMode);
    }
  }

  function onLinkSync(destStat, src, dest, verbatimSymlinks) {
    let resolvedSrc = m.readlink(src, false);
    if (!verbatimSymlinks && !isAbsolute(resolvedSrc)) {
      resolvedSrc = resolve(dirname(src), resolvedSrc);
    }
    const srcIsDir = m.isDirectory(src);
    const symlinkType = srcIsDir ? 'dir' : 'file';
    if (!destStat) {
      return sync.symlinkSync(resolvedSrc, dest, symlinkType);
    }
    let resolvedDest;
    try {
      resolvedDest = m.readlink(dest, false);
    } catch (err) {
      // Dest exists and is a regular file or directory,
      // Windows may throw UNKNOWN error. If dest already exists,
      // fs throws error anyway, so no need to guard against it here.
      if (err.code === 'EINVAL' || err.code === 'UNKNOWN') {
        return sync.symlinkSync(resolvedSrc, dest, symlinkType);
      }
      throw err;
    }
    if (!isAbsolute(resolvedDest)) {
      resolvedDest = resolve(dirname(dest), resolvedDest);
    }

    if (srcIsDir && isSrcSubdir(resolvedSrc, resolvedDest)) {
      throw subdirError(resolvedSrc, resolvedDest, dest);
    }
    // Prevent copy if src is a subdir of dest since unlinking
    // dest in this case would result in removing src contents
    // and therefore a broken symlink would be created.
    if (statSync(dest, false, false).isDirectory() && isSrcSubdir(resolvedDest, resolvedSrc)) {
      throw overwriteError(resolvedDest, resolvedSrc, dest);
    }
    n.unlink(dest);
    return sync.symlinkSync(resolvedSrc, dest, symlinkType);
  }

  function specialError(srcStat, dest) {
    if (srcStat.isSocket())
      return cpError('ERR_FS_CP_SOCKET', 'EINVAL', `cannot copy a socket file: ${dest}`, dest);
    if (srcStat.isFIFO())
      return cpError('ERR_FS_CP_FIFO_PIPE', 'EINVAL', `cannot copy a FIFO pipe: ${dest}`, dest);
  }

  // ---- cp ----

  async function cpFn(src, dest, opts) {
    const stats = await checkPaths(src, dest, opts);
    const { srcStat, destStat, skipped } = stats;
    if (skipped) return;
    await checkParentPaths(src, srcStat, dest);
    // (ep9: also through a link; a filter can keep the new folder out of the copy)
    if (srcStat.isDirectory() && !opts.filter && m.cpHolds(src, dest)) throw subdirError(src, dest, dest);
    return checkParentDir(destStat, src, dest, opts);
  }

  async function checkPaths(src, dest, opts) {
    if (opts.filter && !(await opts.filter(src, dest))) {
      return { __proto__: null, skipped: true };
    }
    const { 0: srcStat, 1: destStat } = await getStats(src, dest, opts);
    if (destStat) {
      if (areIdentical(srcStat, destStat)) {
        throw cpError('ERR_FS_CP_EINVAL', 'EINVAL', 'src and dest cannot be the same', dest);
      }
      if (srcStat.isDirectory() && !destStat.isDirectory()) {
        throw cpError('ERR_FS_CP_DIR_TO_NON_DIR', 'EISDIR',
                      `cannot overwrite non-directory ${dest} with directory ${src}`, dest);
      }
      if (!srcStat.isDirectory() && destStat.isDirectory()) {
        throw cpError('ERR_FS_CP_NON_DIR_TO_DIR', 'ENOTDIR',
                      `cannot overwrite directory ${dest} with non-directory ${src}`, dest);
      }
    }

    if (srcStat.isDirectory() && isSrcSubdir(src, dest)) {
      throw subdirError(src, dest, dest);
    }
    return { __proto__: null, srcStat, destStat, skipped: false };
  }

  function areIdentical(srcStat, destStat) {
    return destStat.ino && destStat.dev && destStat.ino === srcStat.ino &&
      destStat.dev === srcStat.dev;
  }

  function getStats(src, dest, opts) {
    const statFunc = opts.dereference ?
      (file) => stat(file, { bigint: true }) :
      (file) => lstat(file, { bigint: true });
    return Promise.all([
      statFunc(src),
      statFunc(dest).then(undefined, (err) => {
        if (err.code === 'ENOENT') return null;
        throw err;
      }),
    ]);
  }

  async function checkParentDir(destStat, src, dest, opts) {
    const destParent = dirname(dest);
    const dirExists = await pathExists(destParent);
    if (dirExists) return getStatsForCopy(destStat, src, dest, opts);
    await mkdir(destParent, { recursive: true });
    return getStatsForCopy(destStat, src, dest, opts);
  }

  function pathExists(dest) {
    return stat(dest).then(
      () => true,
      (err) => (err.code === 'ENOENT' ? false : Promise.reject(err)));
  }

  // Recursively check if dest parent is a subdirectory of src.
  // It works for all file types including symlinks since it
  // checks the src and dest inodes. It starts from the deepest
  // parent and stops once it reaches the src parent or the root path.
  async function checkParentPaths(src, srcStat, dest) {
    const srcParent = resolve(dirname(src));
    const destParent = resolve(dirname(dest));
    if (destParent === srcParent || destParent === parse(destParent).root) {
      return;
    }
    let destStat;
    try {
      destStat = await stat(destParent, { bigint: true });
    } catch (err) {
      if (err.code === 'ENOENT') return;
      throw err;
    }
    if (areIdentical(srcStat, destStat)) {
      throw subdirError(src, dest, dest);
    }
    return checkParentPaths(src, srcStat, destParent);
  }

  async function getStatsForCopy(destStat, src, dest, opts) {
    const statFn = opts.dereference ? stat : lstat;
    const srcStat = await statFn(src);
    if (srcStat.isDirectory() && opts.recursive) {
      return onDir(srcStat, destStat, src, dest, opts);
    } else if (srcStat.isDirectory()) {
      throw cpError('ERR_FS_EISDIR', 'EISDIR', `${src} is a directory (not copied)`, src);
    } else if (isPlainFile(srcStat)) {
      return onFile(srcStat, destStat, src, dest, opts);
    } else if (srcStat.isSymbolicLink()) {
      return onLink(destStat, src, dest, opts);
    }
    throw specialError(srcStat, dest) ??
      cpError('ERR_FS_CP_UNKNOWN', 'EINVAL', `cannot copy an unknown file type: ${dest}`, dest);
  }

  async function onFile(srcStat, destStat, src, dest, opts) {
    if (destStat) {
      if (!opts.force) {
        if (opts.errorOnExist) throw existsError(dest);
        return;
      }
      await unlink(dest);
    }
    await copyFile(src, dest, opts.mode);
    if (opts.preserveTimestamps) {
      // Make sure the file is writable before setting the timestamp
      // otherwise open fails with EPERM when invoked with 'r+'
      // (through utimes call)
      if (fileIsNotWritable(srcStat.mode)) {
        await chmod(dest, srcStat.mode | 0o200);
      }
      await setDestTimestamps(src, dest);
    }
    return chmod(dest, srcStat.mode);
  }

  async function setDestTimestamps(src, dest) {
    // The initial srcStat.atime cannot be trusted
    // because it is modified by the read(2) system call
    // (See https://nodejs.org/api/fs.html#fs_stat_time_values)
    const updatedSrcStat = await stat(src);
    return utimes(dest, updatedSrcStat.atime, updatedSrcStat.mtime);
  }

  async function onDir(srcStat, destStat, src, dest, opts) {
    if (destStat && opts.errorOnExist && !opts.force) throw existsError(dest);
    if (!destStat) await mkdir(dest);
    await copyDir(src, dest, opts);
    if (opts.preserveTimestamps) {
      await setDestTimestamps(src, dest);
    }
    if (!destStat) return chmod(dest, srcStat.mode);
  }

  async function copyDir(src, dest, opts) {
    const dir = await opPromise(() => m.openDir(src, true));
    try {
      let list;
      while ((list = await opPromise(() => m.readDir(dir, 32, false))) !== undefined) {
        for (let i = 0; i < list.length; i += 2) {
          const srcItem = join(src, list[i]);
          const destItem = join(dest, list[i]);
          const { destStat, skipped } = await checkPaths(srcItem, destItem, opts);
          if (!skipped) await getStatsForCopy(destStat, srcItem, destItem, opts);
        }
      }
    } finally {
      await opPromise(() => m.closeDir(dir));
    }
  }

  async function onLink(destStat, src, dest, opts) {
    let resolvedSrc = await readlink(src);
    if (!opts.verbatimSymlinks && !isAbsolute(resolvedSrc)) {
      resolvedSrc = resolve(dirname(src), resolvedSrc);
    }
    const srcIsDir = m.isDirectory(src);
    const symlinkType = srcIsDir ? 'dir' : 'file';
    if (!destStat) {
      return symlink(resolvedSrc, dest, symlinkType);
    }
    let resolvedDest;
    try {
      resolvedDest = await readlink(dest);
    } catch (err) {
      // Dest exists and is a regular file or directory,
      // Windows may throw UNKNOWN error. If dest already exists,
      // fs throws error anyway, so no need to guard against it here.
      if (err.code === 'EINVAL' || err.code === 'UNKNOWN') {
        return symlink(resolvedSrc, dest, symlinkType);
      }
      throw err;
    }
    if (!isAbsolute(resolvedDest)) {
      resolvedDest = resolve(dirname(dest), resolvedDest);
    }

    if (srcIsDir && isSrcSubdir(resolvedSrc, resolvedDest)) {
      throw subdirError(resolvedSrc, resolvedDest, dest);
    }
    // Do not copy if src is a subdir of dest since unlinking
    // dest in this case would result in removing src contents
    // and therefore a broken symlink would be created.
    const srcStat = await stat(src);
    if (srcStat.isDirectory() && isSrcSubdir(resolvedDest, resolvedSrc)) {
      throw overwriteError(resolvedDest, resolvedSrc, dest);
    }
    await unlink(dest);
    return symlink(resolvedSrc, dest, symlinkType);
  }

  // ---- the forms ----

  // The checked arguments of a call.
  const checked = (src, dest, options) => {
    options = validateCpOptions(options);
    src = getValidatedPath(src, 'src');
    dest = getValidatedPath(dest, 'dest');
    return [src, dest, options];
  };

  function cp(src, dest, options, callback) {
    if (typeof options === 'function') {
      callback = options;
      options = undefined;
    }
    callback = makeCallback(callback);
    // (node: util.callbackify)
    const { nextTick } = n.process();
    cpFn(...checked(src, dest, options)).then(
      (result) => nextTick(callback, null, result),
      (err) => nextTick(callback, err));
  }

  return {
    fs: {
      cp,
      cpSync(src, dest, options) {
        cpSyncFn(...checked(src, dest, options));
      },
    },
    promises: {
      async cp(src, dest, options) {
        return cpFn(...checked(src, dest, options));
      },
    },
  };
})
