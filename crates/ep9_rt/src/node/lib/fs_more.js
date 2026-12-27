// Ported for ep9 from Node.js lib/fs.js, lib/internal/fs/promises.js, lib/internal/fs/rimraf.js and
// lib/internal/fs/utils.js: the functions of node:fs that fs.js and fs_async.js do not have. Read from
// the sources in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE,
// "Node.js"):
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
// ep9 changes: no primordials and no internal modules. The bindings are the host functions of
// node/fs/ops.rs (`m`) and node/fs.rs (`n`).
//
//   plans.rename(a, b)   checks the arguments now ─► a function: the one call of the system
//     fs.renameSync      plan, then the call
//     fs.rename          plan and callback, then the call in the next POLL phase (fs_async.js `op`)
//     promises.rename    plan, then the call in the next POLL phase; an error rejects
//
// The removal of a folder (rm, rmdir with `recursive`) takes one POLL phase for each 2 ms of work, and the
// walk of realpath one: node takes many turns of the loop for them.
//
// The completion value is a function (n, checks, m) -> { fs, promises, inner, ... }: the functions by their
// names, and what the other files of node:fs use.
(function (n, checks, m) {
  'use strict';

  const {
    atCall,
    copyObject,
    errors,
    fs,
    getOptions,
    getValidatedPath,
    isArrayBufferView,
    isDirectoryError,
    isFd,
    isText,
    kEmptyObject,
    lazyBuffer,
    lazyPath,
    noRoom,
    parseFileMode,
    promiseOf,
    stringToFlags,
    validateBoolean,
    validateInt32,
    validatePosition,
    validateStringAfterArrayBufferView,
    validateUint32,
  } = checks;
  const isWindows = n.isWindows();
  const kMaxUserId = 2 ** 32 - 1;

  const validateInteger = (...args) => errors().validateInteger(...args);
  const validateFunction = (cb, name = 'cb') => errors().validateFunction(cb, name);
  const invalidArgType = (name, expected, value) =>
    new (errors().codes.ERR_INVALID_ARG_TYPE)(name, expected, value);
  const invalidArgValue = (name, value, reason) =>
    new (errors().codes.ERR_INVALID_ARG_VALUE)(name, value, reason);
  const outOfRange = (name, range, value) => new (errors().codes.ERR_OUT_OF_RANGE)(name, range, value);

  // `work()` in the next POLL phase, then `done(err)`, `done(null)` or `done(null, result)`: the counts of
  // the arguments are node's. An error of `done` is not one of `work`. A host function that got `step` and
  // gives it back did not end: `step(id)` comes in a later phase (node/fs/work.rs). `early`: as in fs_async.js.
  function op(work, done) {
    work = atCall(work);
    let made = false;
    let failed = false;
    let result;
    const step = (id, early = false) => {
      if (!made) {
        try {
          result = work(step, id);
        } catch (err) {
          if (early && noRoom(err)) throw err;
          failed = true;
          result = err;
        }
      }
      made = early && result !== step;
      if (early || result === step) return;
      if (failed) done(result);
      else if (result === undefined) done(null);
      else done(null, result);
    };
    n.later(step);
  }

  // The turn of `work` comes later. If the program closed `fd` before it, the next file that it opened has the
  // number: EBADF, and that file keeps its bytes.
  function sameFile(fd, work, cut = false, closes = m.closes(fd)) {
    return (step, id) => {
      if (id === undefined) m.closes(fd, closes, cut);
      return work(step, id);
    };
  }

  // `work()` in the next POLL phase: a promise of its result.
  const opPromise = promiseOf(op);

  // The callback gets no `this`.
  function makeCallback(cb) {
    validateFunction(cb);
    return (...args) => Reflect.apply(cb, undefined, args);
  }

  // node's aggregateTwoErrors: the first error with the second.
  function aggregateTwoErrors(innerError, outerError) {
    if (innerError && outerError && innerError !== outerError) {
      if (Array.isArray(outerError.errors)) {
        outerError.errors.push(innerError);
        return outerError;
      }
      const err = new AggregateError([outerError, innerError], outerError.message);
      err.code = outerError.code;
      return err;
    }
    return innerError || outerError;
  }

  // ---- checks ----

  // A file number, where node's JS part checks it. (m.fd: where its binding does.)
  function getValidatedFd(fd) {
    if (Object.is(fd, -0)) return 0;
    validateInt32(fd, 'fd', 0);
    return fd;
  }

  function checkOwner(uid, gid) {
    validateInteger(uid, 'uid', -1, kMaxUserId);
    validateInteger(gid, 'gid', -1, kMaxUserId);
  }

  function validateBuffer(buffer) {
    if (!isArrayBufferView(buffer))
      throw invalidArgType('buffer', ['Buffer', 'TypedArray', 'DataView'], buffer);
  }

  function validateBufferArray(buffers) {
    if (!Array.isArray(buffers) || !buffers.every((buffer) => isArrayBufferView(buffer)))
      throw invalidArgType('buffers', 'ArrayBufferView[]', buffers);
  }

  function validateEncoding(data, encoding) {
    if (`${encoding}`.toLowerCase() === 'hex' && data.length % 2 !== 0)
      throw invalidArgValue('encoding', encoding, `is invalid for data of length ${data.length}`);
  }

  function validateObjectOrNull(value) {
    if (value !== null && value !== undefined) errors().validateObject(value, 'options');
  }

  function oneOf(value, name, list) {
    if (!list.includes(value)) {
      const allowed = list.map((v) => typeof v === 'string' ? `'${v}'` : String(v)).join(', ');
      throw invalidArgValue(name, value, `must be one of: ${allowed}`);
    }
  }

  function isDate(value) {
    try {
      Date.prototype.getTime.call(value);
      return true;
    } catch {
      return false;
    }
  }

  // A Date or a number as seconds since 1970.
  function toUnixTimestamp(time, name = 'time') {
    if (typeof time === 'string' && +time == time) return +time;
    if (Number.isFinite(time)) return time < 0 ? Date.now() / 1000 : time;
    if (isDate(time)) return Date.prototype.getTime.call(time) / 1000;
    throw invalidArgType(name, ['Date', 'Time in seconds'], time);
  }

  let nonPortableTemplateWarn = true;
  function warnOnNonPortableTemplate(template) {
    if (!nonPortableTemplateWarn) return;
    if (typeof template === 'string' ? template.endsWith('X') : template.at(-1) === 0x58) {
      n.process().emitWarning('mkdtemp() templates ending with X are not portable. ' +
                              'For details see: https://nodejs.org/api/fs.html');
      nonPortableTemplateWarn = false;
    }
  }

  const defaultRmOptions = { recursive: false, force: false, retryDelay: 100, maxRetries: 0 };
  const defaultRmdirOptions = { retryDelay: 100, maxRetries: 0, recursive: false };

  function validateRmdirOptions(options, defaults = defaultRmdirOptions) {
    if (options === undefined) return defaults;
    errors().validateObject(options, 'options');
    options = { ...defaults, ...options };
    validateBoolean(options.recursive, 'options.recursive');
    validateInt32(options.retryDelay, 'options.retryDelay', 0);
    validateUint32(options.maxRetries, 'options.maxRetries');
    return options;
  }

  let recursiveRmdirWarned;
  function emitRecursiveRmdirWarning() {
    const process = n.process();
    recursiveRmdirWarned ??= process.noDeprecation;
    if (recursiveRmdirWarned) return;
    process.emitWarning(
      'In future versions of Node.js, fs.rmdir(path, { recursive: true }) ' +
      'will be removed. Use fs.rm(path, { recursive: true }) instead',
      'DeprecationWarning',
      'DEP0147',
    );
    recursiveRmdirWarned = true;
  }

  // A name or a path in the encoding of the caller: `read(raw)` gives a text, or a Buffer for `raw`.
  function named(read, encoding) {
    if (isText(encoding)) return read(false);
    const bytes = read(true);
    return encoding === 'buffer' ? bytes : bytes.toString(encoding);
  }

  const kLinkTypes = ['dir', 'file', 'junction', null, undefined];

  // The flags of the binding for a type of `symlink`, and the target as Windows wants it.
  function symlinkPlan(target, link, type) {
    const flags = type === 'dir' ? 1 : type === 'junction' ? 2 : 0;
    if (isWindows) {
      target = `${target}`;
      if (flags === 2) target = lazyPath().toNamespacedPath(lazyPath().resolve(`${link}`, '..', target));
      else if (lazyPath().isAbsolute(target)) target = lazyPath().toNamespacedPath(target);
      else target = target.replaceAll('/', '\\');
    }
    return () => m.symlink(target, link, flags);
  }

  // Windows makes links to folders in another way: is the target one?
  const linkType = (target, link) =>
    m.isDirectory(lazyPath().resolve(`${link}`, '..', `${target}`)) ? 'dir' : 'file';

  // ---- one call of the system ----

  // Each plan calls `mid` after node's JS part checked the arguments and before its binding does: the
  // place where a callback form checks its callback.
  const none = () => {};

  // `name`: node's word for the path is another one in the promise form.
  function readlink(name, file, options) {
    const { encoding } = getOptions(options);
    file = getValidatedPath(file, name);
    return () => named((raw) => m.readlink(file, raw), encoding);
  }

  const plans = {
    access(mid, file, mode) {
      file = getValidatedPath(file);
      mid();
      mode = m.mode(mode);
      return () => m.access(file, mode);
    },
    chmod(mid, file, mode) {
      file = getValidatedPath(file);
      mode = parseFileMode(mode, 'mode');
      return () => m.chmod(file, mode);
    },
    chown(mid, file, uid, gid) {
      file = getValidatedPath(file);
      checkOwner(uid, gid);
      return () => m.chown(file, uid, gid, false);
    },
    copyFile(mid, src, dest, mode) {
      src = getValidatedPath(src, 'src');
      dest = getValidatedPath(dest, 'dest');
      mid();
      mode = m.mode(mode);
      return (step, id) => m.copyFile(src, dest, mode, step, id);
    },
    fchmod(mid, fd, mode) {
      mode = parseFileMode(mode, 'mode');
      mid();
      fd = m.fd(fd);
      return (step, id) => m.fchmod(fd, mode, step, id);
    },
    fchown(mid, fd, uid, gid) {
      checkOwner(uid, gid);
      mid();
      fd = m.fd(fd);
      return (step, id) => m.fchown(fd, uid, gid, step, id);
    },
    fdatasync(mid, fd) {
      mid();
      fd = m.fd(fd);
      return (step, id) => m.fdatasync(fd, step, id);
    },
    fsync(mid, fd) {
      mid();
      fd = m.fd(fd);
      return (step, id) => n.sync(fd, step, id);
    },
    ftruncate(mid, fd, len = 0) {
      validateInteger(len, 'len');
      len = Math.max(0, len);
      mid();
      fd = m.fd(fd);
      return sameFile(fd, (step, id) => m.ftruncate(fd, len, step, id), true);
    },
    futimes(mid, fd, atime, mtime) {
      atime = toUnixTimestamp(atime, 'atime');
      mtime = toUnixTimestamp(mtime, 'mtime');
      mid();
      fd = m.fd(fd);
      return (step, id) => m.futimes(fd, atime, mtime, step, id);
    },
    lchown(mid, file, uid, gid) {
      file = getValidatedPath(file);
      checkOwner(uid, gid);
      return () => m.chown(file, uid, gid, true);
    },
    link(mid, existingPath, newPath) {
      existingPath = getValidatedPath(existingPath, 'existingPath');
      newPath = getValidatedPath(newPath, 'newPath');
      return () => m.link(existingPath, newPath);
    },
    lutimes(mid, file, atime, mtime) {
      file = getValidatedPath(file);
      atime = toUnixTimestamp(atime);
      mtime = toUnixTimestamp(mtime);
      return () => m.utimes(file, atime, mtime, true);
    },
    mkdtemp(mid, prefix, options) {
      const { encoding } = getOptions(options);
      prefix = getValidatedPath(prefix, 'prefix');
      warnOnNonPortableTemplate(prefix);
      return () => named((raw) => m.mkdtemp(prefix, raw), encoding);
    },
    readlink: (mid, file, options) => readlink('path', file, options),
    rename(mid, oldPath, newPath) {
      oldPath = getValidatedPath(oldPath, 'oldPath');
      newPath = getValidatedPath(newPath, 'newPath');
      return () => m.rename(oldPath, newPath);
    },
    statfs(mid, file, options = kEmptyObject) {
      file = getValidatedPath(file);
      const bigint = !!options.bigint;
      return () => new StatFs(...m.statfs(file, bigint));
    },
    unlink(mid, file) {
      file = getValidatedPath(file);
      return () => n.unlink(file);
    },
    utimes(mid, file, atime, mtime) {
      file = getValidatedPath(file);
      atime = toUnixTimestamp(atime);
      mtime = toUnixTimestamp(mtime);
      return () => m.utimes(file, atime, mtime, false);
    },
  };

  class StatFs {
    constructor(type, bsize, frsize, blocks, bfree, bavail, files, ffree) {
      this.type = type;
      this.bsize = bsize;
      this.frsize = frsize;
      this.blocks = blocks;
      this.bfree = bfree;
      this.bavail = bavail;
      this.files = files;
      this.ffree = ffree;
    }
  }

  // The functions with three forms of one plan: the count of the arguments before the callback, is the
  // callback checked before the others, can the last argument before it be left out.
  const kForms = {
    access: [2, false, true],
    chmod: [2, false],
    chown: [3, true],
    copyFile: [3, false, true],
    fchmod: [2, false],
    fchown: [3, false],
    fdatasync: [1, true],
    fsync: [1, true],
    ftruncate: [2, false, true],
    futimes: [3, false],
    lchown: [3, true],
    link: [2, true],
    lutimes: [3, true],
    mkdtemp: [2, true, true],
    readlink: [2, true, true],
    rename: [2, true],
    statfs: [2, true, true],
    unlink: [1, true],
    utimes: [3, true],
  };

  const sync = {};
  const callback = {};
  const promises = {};
  for (const [name, [count, first, optional]] of Object.entries(kForms)) {
    const plan = plans[name];
    sync[`${name}Sync`] = (a, b, c) => plan(none, a, b, c)();
    promises[name] = async (a, b, c) => opPromise(plan(none, a, b, c));
    callback[name] = (...args) => {
      const at = optional && typeof args[count - 1] === 'function' ? count - 1 : count;
      let cb = args[at];
      if (at !== count) args[at] = undefined;
      args.length = count;
      let checked = false;
      const checkCallback = () => {
        if (!checked) cb = makeCallback(cb);
        checked = true;
      };
      if (first) checkCallback();
      const work = plan(checkCallback, ...args);
      checkCallback();
      op(work, cb);
    };
  }
  promises.readlink = async (file, options) => opPromise(readlink('oldPath', file, options));

  // ---- open files ----

  function defaultCloseCallback(err) {
    if (err != null) throw err;
  }

  callback.close = (fd, cb = defaultCloseCallback) => {
    if (cb !== defaultCloseCallback) cb = makeCallback(cb);
    fd = m.fd(fd);
    op(() => n.close(fd), cb);
  };

  callback.open = (...args) => {
    let [file, flags, mode, cb] = args;
    file = getValidatedPath(file);
    if (args.length < 3) {
      cb = flags;
      flags = 'r';
      mode = 0o666;
    } else if (typeof mode === 'function') {
      cb = mode;
      mode = 0o666;
    } else {
      mode = parseFileMode(mode, 'mode', 0o666);
    }
    const bits = stringToFlags(flags);
    cb = makeCallback(cb);
    op((step, id) => n.open(file, bits, mode, step, id), cb);
  };

  callback.fstat = (fd, options = kEmptyObject, cb) => {
    if (typeof options === 'function') {
      cb = options;
      options = kEmptyObject;
    }
    cb = makeCallback(cb);
    const bigint = !!options.bigint;
    fd = m.fd(fd);
    op(() => n.statsOf(n.fstat(fd, bigint)), cb);
  };

  // The offset, the length and the position of a read, checked (0 for the length: nothing to read).
  function readRange(buffer, offset, length, position) {
    if (offset == null) offset = 0;
    else validateInteger(offset, 'offset', 0);
    length |= 0;
    if (position == null) position = -1;
    else validatePosition(position, 'position', length);
    if (length !== 0) {
      if (buffer.byteLength === 0)
        throw invalidArgValue('buffer', buffer, 'is empty and cannot be written');
      if (length < 0) throw outOfRange('length', '>= 0', length);
      if (offset + length > buffer.byteLength)
        throw outOfRange('length', `<= ${buffer.byteLength - offset}`, length);
    }
    return [offset, length, position];
  }

  // The same of a write.
  function writeRange(buffer, offset, length, position) {
    const { byteLength } = buffer;
    if (offset == null) offset = 0;
    else validateInteger(offset, 'offset', 0);
    if (typeof length !== 'number') length = byteLength - offset;
    if (typeof position !== 'number') position = null;
    if (offset > byteLength) throw outOfRange('offset', `<= ${byteLength}`, offset);
    if (length > byteLength - offset) throw outOfRange('length', `<= ${byteLength - offset}`, length);
    if (length < 0) throw outOfRange('length', '>= 0', length);
    validateInt32(length, 'length', 0);
    return [offset, length, position];
  }

  // The bytes of a text for a write, and its place.
  function writeText(data, position, encoding) {
    validateStringAfterArrayBufferView(data, 'buffer');
    validateEncoding(data, encoding);
    const Buffer = lazyBuffer();
    const bytes = Buffer.from(data, Buffer.isEncoding(encoding) ? encoding : 'utf8');
    return [bytes, typeof position === 'number' ? position : null];
  }

  callback.read = (...args) => {
    let [fd, buffer, offset, length, position, cb] = args;
    fd = getValidatedFd(fd);
    if (args.length <= 4) {
      let params = null;
      if (args.length === 4) {
        // This is fs.read(fd, buffer, options, callback)
        validateObjectOrNull(offset);
        cb = length;
        params = offset;
      } else if (args.length === 3) {
        // This is fs.read(fd, bufferOrParams, callback)
        if (!isArrayBufferView(buffer)) {
          params = buffer;
          ({ buffer = lazyBuffer().alloc(16384) } = params ?? kEmptyObject);
        }
        cb = offset;
      } else {
        // This is fs.read(fd, callback)
        cb = buffer;
        buffer = lazyBuffer().alloc(16384);
      }
      validateObjectOrNull(params);
      ({
        offset = 0,
        length = buffer?.byteLength - offset,
        position = null,
      } = params ?? kEmptyObject);
    }
    validateBuffer(buffer);
    validateFunction(cb);
    [offset, length, position] = readRange(buffer, offset, length, position);
    if (length === 0) {
      n.process().nextTick(() => cb(null, 0, buffer));
      return;
    }
    op((step, id) => n.read(fd, buffer, offset, length, position, step, id),
       (err, count) => cb(err, count || 0, buffer));
  };

  callback.write = (fd, buffer, offset, length, position, cb) => {
    fd = getValidatedFd(fd);
    let bytes = buffer;
    if (isArrayBufferView(buffer)) {
      cb ||= position || length || offset;
      validateFunction(cb);
      if (typeof offset === 'object') {
        ({
          offset = 0,
          length = buffer.byteLength - offset,
          position = null,
        } = offset ?? kEmptyObject);
      }
      if (typeof offset === 'function') offset = 0;
      [offset, length, position] = writeRange(buffer, offset, length, position);
    } else {
      // write(fd, string[, position[, encoding]], callback)
      if (typeof position !== 'function') {
        if (typeof offset === 'function') {
          position = offset;
          offset = null;
        } else {
          position = length;
        }
        length = 'utf8';
      }
      cb = position;
      [bytes, position] = writeText(buffer, offset, length);
      validateFunction(cb);
      offset = 0;
      length = bytes.byteLength;
    }
    op(sameFile(fd, (step, id) => n.write(fd, bytes, offset, length, position, step, id)),
       (err, count) => cb(err, count || 0, buffer));
  };

  const placeOf = (position) => typeof position === 'number' ? position : null;

  // The list of the buffers of a call and the count of their bytes. Its turn comes later (and a thread can
  // have it): what the program does to its list after the call has no effect, as in node.
  function takeBuffers(buffers) {
    const list = [];
    let size = 0;
    for (let i = 0; i < buffers.length; i++) {
      list.push(buffers[i]);
      size += buffers[i].byteLength;
    }
    return { list, size };
  }

  callback.readv = (fd, buffers, position, cb) => {
    fd = getValidatedFd(fd);
    validateBufferArray(buffers);
    cb ||= position;
    validateFunction(cb);
    const { list } = takeBuffers(buffers);
    const work = (step, id) => m.readv(fd, list, placeOf(position), step, id);
    const done = (err, count) => cb(err, count || 0, buffers);
    if (buffers.length > 0) {
      op(work, done);
      return;
    }
    // (libuv refuses this call before it starts, so node calls the callback now)
    try {
      work();
    } catch (err) {
      done(err);
    }
  };
  sync.readvSync = (fd, buffers, position) => {
    validateBufferArray(buffers);
    return m.readv(fd, buffers, placeOf(position));
  };

  callback.writev = (fd, buffers, position, cb) => {
    fd = getValidatedFd(fd);
    validateBufferArray(buffers);
    cb ||= position;
    validateFunction(cb);
    if (buffers.length === 0) {
      n.process().nextTick(cb, null, 0, buffers);
      return;
    }
    const { list, size } = takeBuffers(buffers);
    op(sameFile(fd, (step, id) => m.writev(fd, list, placeOf(position), step, id, size)),
       (err, count) => cb(err, count || 0, buffers));
  };
  sync.writevSync = (fd, buffers, position) => {
    validateBufferArray(buffers);
    return buffers.length === 0 ? 0 : m.writev(fd, buffers, placeOf(position));
  };

  // ---- whole files ----

  callback.truncate = (file, len, cb) => {
    if (typeof len === 'function') {
      cb = len;
      len = 0;
    } else if (len === undefined) {
      len = 0;
    }
    validateInteger(len, 'len');
    len = Math.max(0, len);
    validateFunction(cb);
    callback.open(file, 'r+', (err, fd) => {
      if (err) return cb(err);
      op((step, id) => m.ftruncate(fd, len, step, id), (err) => {
        callback.close(fd, (closeErr) => cb(aggregateTwoErrors(closeErr, err)));
      });
    });
  };
  // (`fs`: the exports. A function that a program put there is the step, as in node: it can refuse the call.)
  sync.truncateSync = (file, len = 0) => {
    const fd = fs.openSync(file, 'r+');
    try {
      fs.ftruncateSync(fd, len);
    } finally {
      fs.closeSync(fd);
    }
  };
  promises.truncate = async (file, len = 0) => {
    file = getValidatedPath(file);
    const fd = await opPromise(() => n.open(file, stringToFlags('r+'), 0o666));
    return closeAfter((async () => opPromise(plans.ftruncate(none, fd, len)))(), fd);
  };

  // node's handleFdClose: the result of `work` after the close of `fd`.
  async function closeAfter(work, fd) {
    const close = () => opPromise(() => n.close(fd));
    let result;
    try {
      result = await work;
    } catch (opError) {
      try {
        await close();
      } catch (closeError) {
        throw aggregateTwoErrors(closeError, opError);
      }
      throw opError;
    }
    await close();
    return result;
  }

  // lchmod: only where a link can be opened (macOS).
  const { O_SYMLINK } = m;
  const openLink = (file) => {
    file = getValidatedPath(file);
    return () => n.open(file, n.O_WRONLY | O_SYMLINK, 0o666);
  };
  callback.lchmod = (file, mode, cb) => {
    validateFunction(cb);
    mode = parseFileMode(mode, 'mode');
    op(openLink(file), (err, fd) => {
      if (err) return cb(err);
      op(() => m.fchmod(fd, mode), (err) => {
        callback.close(fd, (closeErr) => cb(aggregateTwoErrors(closeErr, err)));
      });
    });
  };
  sync.lchmodSync = (file, mode) => {
    const fd = fs.openSync(file, n.O_WRONLY | O_SYMLINK);
    try {
      fs.fchmodSync(fd, mode);
    } finally {
      fs.closeSync(fd);
    }
  };
  promises.lchmod = async (file, mode) => {
    if (O_SYMLINK === undefined) {
      const text = 'The lchmod() method is not implemented';
      throw new (errors().makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED', () => text))();
    }
    const fd = await opPromise(openLink(file));
    return closeAfter((async () => opPromise(plans.fchmod(none, fd, mode)))(), fd);
  };

  callback.exists = (file, cb) => {
    validateFunction(cb);
    let work;
    try {
      work = plans.access(none, file, 0);
    } catch {
      return cb(false);
    }
    op(work, (err) => cb(!err));
  };

  const abortError = (signal) => new (errors().AbortError)(undefined, { cause: signal.reason });

  // Writes the bytes of `view` from `offset` on, then `fsync` with `flush`, then the close of a file that
  // node:fs opened.
  function writeAll(fd, isUserFd, view, offset, signal, flush, cb, closes = m.closes(fd)) {
    const end = (err) => {
      if (isUserFd) cb(err);
      else callback.close(fd, (closeErr) => err ? cb(aggregateTwoErrors(closeErr, err)) : cb(closeErr));
    };
    if (signal?.aborted) {
      end(abortError(signal));
      return;
    }
    const length = view.byteLength - offset;
    const work = (step, id) => n.write(fd, view, offset, length, null, step, id);
    op(sameFile(fd, work, false, closes), (err, written) => {
      if (err) end(err);
      else if (written !== length) writeAll(fd, isUserFd, view, offset + written, signal, flush, cb, closes);
      else if (flush) op((step, id) => n.sync(fd, step, id), end);
      else end(null);
    });
  }

  callback.writeFile = (file, data, options, cb) => {
    cb ||= options;
    validateFunction(cb);
    options = getOptions(options, { encoding: 'utf8', mode: 0o666, flag: 'w', flush: false });
    const flag = options.flag || 'w';
    const flush = options.flush ?? false;
    validateBoolean(flush, 'options.flush');
    if (!isArrayBufferView(data)) {
      validateStringAfterArrayBufferView(data, 'data');
      data = lazyBuffer().from(data, options.encoding || 'utf8');
    }
    const { signal } = options;
    if (isFd(file)) {
      if (!signal?.aborted) getValidatedFd(file);
      writeAll(file, true, data, 0, signal, flush, cb);
      return;
    }
    if (signal?.aborted) {
      cb(abortError(signal));
      return;
    }
    callback.open(file, flag, options.mode, (err, fd) => {
      if (err) cb(err);
      else writeAll(fd, false, data, 0, signal, flush, cb);
    });
  };

  callback.appendFile = (file, data, options, cb) => {
    cb ||= options;
    validateFunction(cb);
    options = appendOptions(options);
    // Force append behavior when using a supplied file descriptor
    if (isFd(file)) options.flag = 'a';
    callback.writeFile(file, data, options, cb);
  };
  promises.appendFile = async (file, data, options) => m.writeFile(file, data, appendOptions(options));

  function appendOptions(options) {
    // Don't make changes directly on options object
    options = copyObject(getOptions(options, { encoding: 'utf8', mode: 0o666, flag: 'a' }));
    options.flag ||= 'a';
    return options;
  }

  // ---- folders ----

  callback.mkdir = (file, options, cb) => {
    let mode = 0o777;
    let recursive = false;
    if (typeof options === 'function') {
      cb = options;
    } else if (typeof options === 'number' || typeof options === 'string') {
      mode = parseFileMode(options, 'mode');
    } else if (options) {
      if (options.recursive !== undefined) {
        recursive = options.recursive;
        validateBoolean(recursive, 'options.recursive');
      }
      if (options.mode !== undefined) mode = parseFileMode(options.mode, 'options.mode');
    }
    cb = makeCallback(cb);
    file = getValidatedPath(file);
    op(() => n.mkdir(file, mode, recursive, true), cb);
  };

  function mkdtempDisposable(dir, remove, cwd = n.process().cwd()) {
    // The full path, in case the program changes the current folder.
    const full = lazyPath().resolve(cwd, dir);
    return () => remove(full);
  }
  sync.mkdtempDisposableSync = (prefix, options) => {
    const dir = sync.mkdtempSync(prefix, options);
    const remove = mkdtempDisposable(dir, (full) => { n.rm(full, undefined, 0, 100); });
    return {
      path: dir,
      remove,
      [Symbol.dispose]() { remove(); },
    };
  };
  promises.mkdtempDisposable = async (prefix, options) => {
    // (the folder of the call, where it is made on Windows: `atCall`)
    const cwd = isWindows ? n.process().cwd() : undefined;
    const dir = await promises.mkdtemp(prefix, options);
    const remove = mkdtempDisposable(dir, async (full) => rimrafPromise(full, defaultRmOptions), cwd);
    return {
      __proto__: null,
      path: dir,
      remove,
      async [Symbol.asyncDispose]() { await remove(); },
    };
  };

  // The numbers of a stat: are they those of a folder?
  const isFolder = (stats) => (stats[1] & 0o170000) === 0o040000;

  const kRetryCodes = ['EBUSY', 'EMFILE', 'ENFILE', 'ENOTEMPTY', 'EPERM'];

  // A removal has folders open from one turn to the next, and a process may have few open files: at most 16
  // removals at once, the others wait (node: as many as its thread pool has threads).
  let removals = 0;
  const waiting = [];
  function removal(file, done) {
    if (removals === 16) {
      waiting.push(() => removal(file, done));
      return;
    }
    removals++;
    op((step, id) => m.rimraf(file, step, id), (err) => {
      removals--;
      waiting.shift()?.();
      done(err);
    });
  }

  // node's rimraf: takes away what is at `file`; tries it again for the errors of a busy file.
  function rimraf(file, options, cb) {
    let tries = 0;
    const once = () => removal(file, (err) => {
      if (err && kRetryCodes.includes(err.code) && tries < options.maxRetries) {
        tries++;
        m.setTimeout(once, tries * options.retryDelay);
        return;
      }
      cb(err);
    });
    once();
  }
  const rimrafPromise = (file, options) => new Promise((resolve, reject) => {
    rimraf(file, options, (err) => err ? reject(err) : resolve());
  });

  // Looks at the path of `rm`: cb(err) or cb(null, options).
  function validateRmOptions(file, options, cb) {
    options = validateRmdirOptions(options, defaultRmOptions);
    validateBoolean(options.force, 'options.force');
    op(() => n.stat(file, true, false), (err, stats) => {
      if (err) return options.force && err.code === 'ENOENT' ? cb(null, options) : cb(err);
      if (isFolder(stats) && !options.recursive) return cb(isDirectoryError(file));
      cb(null, options);
    });
  }

  callback.rm = (file, options, cb) => {
    if (typeof options === 'function') {
      cb = options;
      options = undefined;
    }
    file = getValidatedPath(file);
    validateRmOptions(file, options, (err, options) => err ? cb(err) : rimraf(file, options, cb));
  };
  promises.rm = async (file, options) => {
    file = getValidatedPath(file);
    options = await new Promise((resolve, reject) => {
      validateRmOptions(file, options, (err, options) => err ? reject(err) : resolve(options));
    });
    return rimrafPromise(file, options);
  };

  callback.rmdir = (file, options, cb) => {
    if (typeof options === 'function') {
      cb = options;
      options = undefined;
    }
    cb = makeCallback(cb);
    file = getValidatedPath(file);
    if (!options?.recursive) {
      validateRmdirOptions(options);
      op(() => m.rmdir(file), cb);
      return;
    }
    emitRecursiveRmdirWarning();
    options = validateRmdirOptions({ ...options, force: false }, defaultRmOptions);
    op(() => n.stat(file, true, false), (err, stats) => {
      if (err) cb(err);
      else if (!isFolder(stats)) op(() => m.rmdir(file), cb);
      else if (!options.recursive) cb(isDirectoryError(file));
      else rimraf(file, options, cb);
    });
  };
  sync.rmdirSync = (file, options) => {
    file = getValidatedPath(file);
    if (!options?.recursive) {
      validateRmdirOptions(options);
      m.rmdir(file);
      return;
    }
    emitRecursiveRmdirWarning();
    // (the copy has no `recursive` that is hidden or comes from a prototype)
    options = validateRmdirOptions({ ...options, force: false }, defaultRmOptions);
    if (!fs.lstatSync(file, { throwIfNoEntry: true })?.isDirectory()) m.rmdir(file);
    else if (!options.recursive) throw isDirectoryError(file);
    else n.rm(file, true, options.maxRetries, options.retryDelay);
  };
  promises.rmdir = async (file, options) => {
    file = getValidatedPath(file);
    options = validateRmdirOptions(options);
    if (options.recursive) {
      emitRecursiveRmdirWarning();
      if (isFolder(await opPromise(() => n.stat(file, false, false)))) return rimrafPromise(file, options);
    }
    return opPromise(() => m.rmdir(file));
  };

  // ---- links ----

  callback.symlink = (target, link, type, cb) => {
    if (cb === undefined) {
      cb = makeCallback(type);
      type = undefined;
    } else {
      oneOf(type, 'type', kLinkTypes);
    }
    target = getValidatedPath(target, 'target');
    link = getValidatedPath(link);
    op(() => symlinkPlan(target, link, type ?? (isWindows ? linkType(target, link) : type))(), cb);
  };
  sync.symlinkSync = (target, link, type) => {
    oneOf(type, 'type', kLinkTypes);
    if (isWindows && type == null) type = linkType(target, link);
    target = getValidatedPath(target, 'target');
    link = getValidatedPath(link);
    symlinkPlan(target, link, type)();
  };
  promises.symlink = async (target, link, type) => {
    oneOf(type, 'type', kLinkTypes);
    if (isWindows && type == null) type = await opPromise(() => linkType(target, link));
    target = getValidatedPath(target, 'target');
    link = getValidatedPath(link);
    return opPromise(symlinkPlan(target, link, type));
  };

  callback.realpath = (file, options, cb) => {
    if (typeof options === 'function') cb = options;
    else validateFunction(cb);
    options = getOptions(options);
    file = checks.realpathArgument(file);
    // (node makes it absolute at the call, on each system)
    if (typeof file === 'string') file = lazyPath().resolve(file);
    op(() => checks.realpathSync(file, options), cb);
  };
  const nativePlan = (file, options) => {
    const { encoding } = getOptions(options);
    file = getValidatedPath(file);
    return () => named((raw) => n.realpath(file, raw, false), encoding);
  };
  const realpathNative = (file, options, cb) => {
    cb = makeCallback(cb || options);
    op(nativePlan(file, options), cb);
  };
  promises.realpath = async (file, options) => opPromise(nativePlan(file, options));

  // ---- not here ----

  const notBuilt = (name) => () => {
    throw new Error(`ep9_rt has no ${name} of node:fs yet`);
  };
  callback.glob = notBuilt('glob');
  callback.openAsBlob = notBuilt('openAsBlob');
  callback.watch = (filename, options) => {
    getOptions(options);
    getValidatedPath(filename);
    notBuilt('watch')();
  };
  sync.globSync = notBuilt('globSync');
  promises.glob = notBuilt('promises.glob');
  promises.watch = notBuilt('promises.watch');
  class Utf8Stream {
    constructor() {
      notBuilt('Utf8Stream')();
    }
  }

  // fs.F_OK and its friends: accessors that warn.
  const deprecated = {};
  let warned = false;
  for (const [name, value] of Object.entries({ F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1 })) {
    Object.defineProperty(deprecated, name, {
      __proto__: null,
      get() {
        if (!warned && !n.process().noDeprecation) {
          warned = true;
          n.process().emitWarning(`fs.${name} is deprecated, use fs.constants.${name} instead`,
                                  'DeprecationWarning', 'DEP0176');
        }
        return value;
      },
    });
  }

  return Object.defineProperties({
    fs: { ...sync, ...callback, _toUnixTimestamp: toUnixTimestamp },
    promises,
    extra: {
      realpathNative,
      existsPromise: (file) => new Promise((resolve) => callback.exists(file, resolve)),
    },
    classes: { Utf8Stream },
    inner: {
      abortError,
      makeCallback,
      op,
      opPromise,
      plans,
      readRange,
      validateBuffer,
      validateBufferArray,
      validateObjectOrNull,
      getValidatedFd,
      takeBuffers,
      writeRange,
      writeText,
    },
  }, Object.getOwnPropertyDescriptors(deprecated));
})
