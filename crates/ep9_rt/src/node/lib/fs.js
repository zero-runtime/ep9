// Ported for ep9 from Node.js lib/fs.js, lib/internal/fs/utils.js, lib/internal/fs/promises.js,
// lib/internal/validators.js and the class SystemError of lib/internal/errors.js. Read from the
// sources in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE,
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
// ep9 changes: no primordials and no internal modules; the bindings are the host functions of
// node/fs.rs; a file operation with a callback or a promise runs at once, and its result comes in
// a job of the loop (n.later); a BigInt stat throws an error of its own (no wrong number).
//
//   form            arguments               the operation     an error of the system   a wrong argument
//   xSync(...)      checked now             now               thrown                   thrown
//   x(..., cb)      checked now             now               cb(err) in a later job   thrown
//   promises.x(...) checked now             now               rejected in a later job  rejected now
//
// The completion value is a function (n) -> the exports of node:fs (its `promises` is
// node:fs/promises).
(function (n) {
  'use strict';

  const { isArrayBufferView, isUint8Array } = n.types;
  const isWindows = n.isWindows();
  const { O_WRONLY, O_RDWR, O_CREAT, O_EXCL, O_TRUNC, O_APPEND, O_SYNC } = n;
  const O_RDONLY = 0;

  const S_IFMT = 0o170000;
  const S_IFSOCK = 0o140000;
  const S_IFLNK = 0o120000;
  const S_IFREG = 0o100000;
  const S_IFBLK = 0o060000;
  const S_IFDIR = 0o040000;
  const S_IFCHR = 0o020000;
  const S_IFIFO = 0o010000;

  const kEmptyObject = Object.freeze({ __proto__: null });

  // The modules that this file uses, made at the first use.
  let errorsRecord;
  const errors = () => errorsRecord ??= n.errors();
  let bufferModule;
  const lazyBuffer = () => (bufferModule ??= n.buffer()).Buffer;
  let pathModule;
  const lazyPath = () => pathModule ??= n.path();

  // ---- checks ----

  function invalidArgType(name, expected, actual) {
    return new (errors().codes.ERR_INVALID_ARG_TYPE)(name, expected, actual);
  }

  function invalidArgValue(name, value, reason) {
    return new (errors().codes.ERR_INVALID_ARG_VALUE)(name, value, reason);
  }

  function outOfRange(name, range, value) {
    return new (errors().codes.ERR_OUT_OF_RANGE)(name, range, value);
  }

  function validateBoolean(value, name) {
    if (typeof value !== 'boolean')
      throw invalidArgType(name, 'boolean', value);
  }

  const validateInt32 = (value, name, min = -2147483648, max = 2147483647) =>
    errors().validateInteger(value, name, min, max);
  const validateUint32 = (value, name) =>
    errors().validateInteger(value, name, 0, 4_294_967_295);

  const isInt32 = (value) => value === (value | 0);
  // node's isFd: a number is a file that is open.
  const isFd = isInt32;
  // node's isURL: also a URL of another realm.
  const isURL = (value) =>
    Boolean(value?.href && value.protocol && value.auth === undefined && value.path === undefined);

  function assertEncoding(encoding) {
    if (encoding && !lazyBuffer().isEncoding(encoding)) {
      const reason = 'is invalid encoding';
      throw invalidArgValue('encoding', encoding, reason);
    }
  }

  function getOptions(options, defaultOptions = kEmptyObject) {
    if (options == null || typeof options === 'function') {
      return defaultOptions;
    }

    if (typeof options === 'string') {
      defaultOptions = { ...defaultOptions };
      defaultOptions.encoding = options;
      options = defaultOptions;
    } else if (typeof options !== 'object') {
      throw invalidArgType('options', ['string', 'Object'], options);
    }

    const { encoding } = options;
    if (encoding !== 'buffer' && encoding !== 'utf8')
      assertEncoding(encoding);

    if (options.signal !== undefined) {
      errors().validateAbortSignal(options.signal, 'options.signal');
    }

    return options;
  }

  function copyObject(source) {
    const target = {};
    for (const key in source)
      target[key] = source[key];
    return target;
  }

  // The path as a string (node keeps a Buffer; the bytes that are no UTF-8 are lost here).
  function getValidatedPath(path, propName = 'path') {
    if (typeof path !== 'string') {
      if (isURL(path)) {
        path = n.fileURLToPath(path);
      } else if (isUint8Array(path)) {
        path = lazyBuffer().from(path.buffer, path.byteOffset, path.byteLength).toString();
      } else {
        throw invalidArgType(propName, ['string', 'Buffer', 'URL'], path);
      }
    }
    if (path.includes('\u0000')) {
      throw invalidArgValue(propName, path, 'must be a string, Uint8Array, or URL without null bytes');
    }
    return path;
  }

  const octalReg = /^[0-7]+$/;
  const modeDesc = 'must be a 32-bit unsigned integer or an octal string';

  function parseFileMode(value, name, def) {
    value ??= def;
    if (typeof value === 'string') {
      if (!octalReg.test(value)) {
        throw invalidArgValue(name, value, modeDesc);
      }
      value = Number.parseInt(value, 8);
    }

    validateUint32(value, name);
    // Coerce -0 to +0.
    return value + 0;
  }

  function stringToFlags(flags, name = 'flags') {
    if (typeof flags === 'number') {
      validateInt32(flags, name);
      // Coerce -0 to +0.
      return flags + 0;
    }

    if (flags == null) {
      return O_RDONLY;
    }

    switch (flags) {
      case 'r' : return O_RDONLY;
      case 'rs' : // Fall through.
      case 'sr' : return O_RDONLY | O_SYNC;
      case 'r+' : return O_RDWR;
      case 'rs+' : // Fall through.
      case 'sr+' : return O_RDWR | O_SYNC;

      case 'w' : return O_TRUNC | O_CREAT | O_WRONLY;
      case 'wx' : // Fall through.
      case 'xw' : return O_TRUNC | O_CREAT | O_WRONLY | O_EXCL;

      case 'w+' : return O_TRUNC | O_CREAT | O_RDWR;
      case 'wx+': // Fall through.
      case 'xw+': return O_TRUNC | O_CREAT | O_RDWR | O_EXCL;

      case 'a' : return O_APPEND | O_CREAT | O_WRONLY;
      case 'ax' : // Fall through.
      case 'xa' : return O_APPEND | O_CREAT | O_WRONLY | O_EXCL;
      case 'as' : // Fall through.
      case 'sa' : return O_APPEND | O_CREAT | O_WRONLY | O_SYNC;

      case 'a+' : return O_APPEND | O_CREAT | O_RDWR;
      case 'ax+': // Fall through.
      case 'xa+': return O_APPEND | O_CREAT | O_RDWR | O_EXCL;
      case 'as+': // Fall through.
      case 'sa+': return O_APPEND | O_CREAT | O_RDWR | O_SYNC;
    }

    throw invalidArgValue('flags', flags);
  }

  function validateStringAfterArrayBufferView(buffer, name) {
    if (typeof buffer !== 'string') {
      throw invalidArgType(
        name,
        ['string', 'Buffer', 'TypedArray', 'DataView'],
        buffer,
      );
    }
  }

  function checkAborted(signal) {
    if (signal?.aborted)
      throw new (errors().AbortError)(undefined, { cause: signal.reason });
  }

  // ---- results in a later job ----

  // True for an error that node's thread pool gives: it goes to the callback.
  function isLateError(err) {
    return err !== null && typeof err === 'object' &&
      (Object.hasOwn(err, 'syscall') || err.code === 'ERR_FS_FILE_TOO_LARGE' ||
       err.code === 'ERR_STRING_TOO_LONG' || err.code === 'ABORT_ERR');
  }

  // `operation(...args)` now, and `cb` with its result in a later job.
  function withCallback(cb, operation, ...args) {
    let result;
    try {
      result = operation(...args);
    } catch (err) {
      if (!isLateError(err)) throw err;
      n.later(() => { Reflect.apply(cb, undefined, [err]); });
      return;
    }
    n.later(() => { Reflect.apply(cb, undefined, [null, result]); });
  }

  // `operation(...args)` now, and a promise of its result.
  function withPromise(operation, ...args) {
    return new Promise((resolve, reject) => {
      let result;
      try {
        result = operation(...args);
      } catch (err) {
        if (isLateError(err)) n.later(() => { reject(err); });
        else reject(err);
        return;
      }
      n.later(() => { resolve(result); });
    });
  }

  // ---- Stats and Dirent ----

  // Constructor for file stats.
  function StatsBase(dev, mode, nlink, uid, gid, rdev, blksize,
                     ino, size, blocks) {
    this.dev = dev;
    this.mode = mode;
    this.nlink = nlink;
    this.uid = uid;
    this.gid = gid;
    this.rdev = rdev;
    this.blksize = blksize;
    this.ino = ino;
    this.size = size;
    this.blocks = blocks;
  }

  StatsBase.prototype.isDirectory = function() {
    return this._checkModeProperty(S_IFDIR);
  };

  StatsBase.prototype.isFile = function() {
    return this._checkModeProperty(S_IFREG);
  };

  StatsBase.prototype.isBlockDevice = function() {
    return this._checkModeProperty(S_IFBLK);
  };

  StatsBase.prototype.isCharacterDevice = function() {
    return this._checkModeProperty(S_IFCHR);
  };

  StatsBase.prototype.isSymbolicLink = function() {
    return this._checkModeProperty(S_IFLNK);
  };

  StatsBase.prototype.isFIFO = function() {
    return this._checkModeProperty(S_IFIFO);
  };

  StatsBase.prototype.isSocket = function() {
    return this._checkModeProperty(S_IFSOCK);
  };

  function msFromTimeSpec(sec, nsec) {
    return sec * 1_000 + nsec / 1_000_000;
  }

  // The Date constructor performs Math.floor() on the absolute value
  // of the timestamp: https://tc39.es/ecma262/#sec-timeclip
  // Since there may be a precision loss when the timestamp is
  // converted to a floating point number, we manually round
  // the timestamp here before passing it to Date().
  // Refs: https://github.com/nodejs/node/pull/12607
  // Refs: https://github.com/nodejs/node/pull/43714
  function dateFromMs(ms) {
    return new Date(Math.round(Number(ms)));
  }

  function setOwnProperty(target, key, value) {
    Object.defineProperty(target, key, {
      __proto__: null,
      configurable: true,
      enumerable: true,
      value,
      writable: true,
    });
    return value;
  }

  const lazyDateField = (name) => ({
    __proto__: null,
    enumerable: true,
    configurable: true,
    get() {
      return setOwnProperty(this, name, dateFromMs(this[`${name}Ms`]));
    },
    set(value) {
      setOwnProperty(this, name, value);
    },
  });

  function Stats(dev, mode, nlink, uid, gid, rdev, blksize,
                 ino, size, blocks,
                 atimeMs, mtimeMs, ctimeMs, birthtimeMs) {
    Reflect.apply(StatsBase, this, [dev, mode, nlink, uid, gid, rdev,
                                    blksize, ino, size, blocks]);
    this.atimeMs = atimeMs;
    this.mtimeMs = mtimeMs;
    this.ctimeMs = ctimeMs;
    this.birthtimeMs = birthtimeMs;
  }

  Object.setPrototypeOf(Stats.prototype, StatsBase.prototype);
  Object.setPrototypeOf(Stats, StatsBase);
  Object.defineProperties(Stats.prototype, {
    atime: lazyDateField('atime'),
    mtime: lazyDateField('mtime'),
    ctime: lazyDateField('ctime'),
    birthtime: lazyDateField('birthtime'),
  });

  Stats.prototype._checkModeProperty = function(property) {
    if (isWindows && (property === S_IFIFO || property === S_IFBLK ||
      property === S_IFSOCK)) {
      return false;  // Some types are not available on Windows
    }
    return (this.mode & S_IFMT) === property;
  };

  function getStatsFromBinding(s) {
    return new Stats(
      s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9],
      msFromTimeSpec(s[10], s[11]),
      msFromTimeSpec(s[12], s[13]),
      msFromTimeSpec(s[14], s[15]),
      msFromTimeSpec(s[16], s[17]),
    );
  }

  function refuseBigInt(options) {
    if (options.bigint)
      throw new Error('ep9_rt has no BigInt stats of node:fs yet');
  }

  const kType = Symbol('type');
  const UV_DIRENT_FILE = 1;
  const UV_DIRENT_DIR = 2;
  const UV_DIRENT_LINK = 3;
  const UV_DIRENT_FIFO = 4;
  const UV_DIRENT_SOCKET = 5;
  const UV_DIRENT_CHAR = 6;
  const UV_DIRENT_BLOCK = 7;

  class Dirent {
    constructor(name, type, path) {
      this.name = name;
      this.parentPath = path;
      this[kType] = type;
    }

    isDirectory() {
      return this[kType] === UV_DIRENT_DIR;
    }

    isFile() {
      return this[kType] === UV_DIRENT_FILE;
    }

    isBlockDevice() {
      return this[kType] === UV_DIRENT_BLOCK;
    }

    isCharacterDevice() {
      return this[kType] === UV_DIRENT_CHAR;
    }

    isSymbolicLink() {
      return this[kType] === UV_DIRENT_LINK;
    }

    isFIFO() {
      return this[kType] === UV_DIRENT_FIFO;
    }

    isSocket() {
      return this[kType] === UV_DIRENT_SOCKET;
    }
  }

  // ---- open files ----

  function openSync(path, flags, mode) {
    return n.open(
      getValidatedPath(path),
      stringToFlags(flags),
      parseFileMode(mode, 'mode', 0o666),
    );
  }

  function closeSync(fd) {
    n.close(fd);
  }

  function validatePosition(position, name, length) {
    if (typeof position === 'number') {
      errors().validateInteger(position, name, -1);
    } else if (typeof position === 'bigint') {
      const maxPosition = 2n ** 63n - 1n - BigInt(length);
      if (!(position >= -1n && position <= maxPosition)) {
        throw outOfRange(name, `>= -1 && <= ${maxPosition}`, position);
      }
    } else {
      throw invalidArgType(name, ['integer', 'bigint'], position);
    }
  }

  function readSync(fd, buffer, offsetOrOptions, length, position) {
    if (!isArrayBufferView(buffer)) {
      throw invalidArgType('buffer', ['Buffer', 'TypedArray', 'DataView'], buffer);
    }

    let offset = offsetOrOptions;
    if (arguments.length <= 3 || typeof offsetOrOptions === 'object') {
      if (offsetOrOptions !== undefined && offsetOrOptions !== null) {
        errors().validateObject(offsetOrOptions, 'options');
      }

      ({
        offset = 0,
        length = buffer.byteLength - offset,
        position = null,
      } = offsetOrOptions ?? kEmptyObject);
    }

    if (offset === undefined) {
      offset = 0;
    } else {
      errors().validateInteger(offset, 'offset', 0);
    }

    length |= 0;

    if (position == null) {
      position = -1;
    } else {
      validatePosition(position, 'position', length);
    }

    if (length === 0) {
      return 0;
    }

    if (buffer.byteLength === 0) {
      throw invalidArgValue('buffer', buffer, 'is empty and cannot be written');
    }

    if (length < 0) {
      throw outOfRange('length', '>= 0', length);
    }
    if (offset + length > buffer.byteLength) {
      throw outOfRange('length', `<= ${buffer.byteLength - offset}`, length);
    }

    return n.read(fd, buffer, offset, length, position);
  }

  function writeSync(fd, buffer, offsetOrOptions, length, position) {
    let offset = offsetOrOptions;
    if (isArrayBufferView(buffer)) {
      if (typeof offset === 'object') {
        ({
          offset = 0,
          length = buffer.byteLength - offset,
          position = null,
        } = offsetOrOptions ?? kEmptyObject);
      }
      if (position === undefined)
        position = null;
      if (offset == null) {
        offset = 0;
      } else {
        errors().validateInteger(offset, 'offset', 0);
      }
      const { byteLength } = buffer;
      if (typeof length !== 'number')
        length = byteLength - offset;
      if (offset > byteLength) {
        throw outOfRange('offset', `<= ${byteLength}`, offset);
      }
      if (length > byteLength - offset) {
        throw outOfRange('length', `<= ${byteLength - offset}`, length);
      }
      if (length < 0) {
        throw outOfRange('length', '>= 0', length);
      }
      validateInt32(length, 'length', 0);
      return n.write(fd, buffer, offset, length, position);
    }

    // writeSync(fd, string[, position[, encoding]])
    validateStringAfterArrayBufferView(buffer, 'buffer');
    if (`${length}`.toLowerCase() === 'hex' && buffer.length % 2 !== 0) {
      throw invalidArgValue('encoding', length, `is invalid for data of length ${buffer.length}`);
    }
    const Buffer = lazyBuffer();
    const bytes = Buffer.from(buffer, Buffer.isEncoding(length) ? length : 'utf8');
    return n.write(fd, bytes, 0, bytes.byteLength, typeof offset === 'number' ? offset : null);
  }

  function fstatSync(fd, options = kEmptyObject) {
    refuseBigInt(options);
    return getStatsFromBinding(n.fstat(fd));
  }

  // ---- whole files ----

  function readFileSync(path, options) {
    options = getOptions(options, { flag: 'r' });
    if (options.buffer !== undefined)
      throw new Error('ep9_rt has no option `buffer` of readFile yet');
    const { encoding } = options;
    const file = isFd(path) ? path : getValidatedPath(path);
    const flags = stringToFlags(options.flag);

    if (encoding === 'utf8' || encoding === 'utf-8') {
      return n.readFileUtf8(file, flags);
    }
    const buffer = n.readFile(file, flags);
    return encoding && encoding !== 'buffer' ? buffer.toString(encoding) : buffer;
  }

  function writeFileSync(path, data, options) {
    options = getOptions(options, {
      encoding: 'utf8',
      mode: 0o666,
      flag: 'w',
      flush: false,
    });

    const flush = options.flush ?? false;

    validateBoolean(flush, 'options.flush');

    const flag = options.flag || 'w';
    const { encoding } = options;

    // C++ fast path for string data and UTF8 encoding
    if (typeof data === 'string' && (encoding === 'utf8' || encoding === 'utf-8')) {
      return n.writeFile(
        isFd(path) ? path : getValidatedPath(path),
        data,
        stringToFlags(flag),
        parseFileMode(options.mode, 'mode', 0o666),
      );
    }

    if (!isArrayBufferView(data)) {
      validateStringAfterArrayBufferView(data, 'data');
      data = lazyBuffer().from(data, encoding || 'utf8');
    }

    const isUserFd = isFd(path); // File descriptor ownership
    const fd = isUserFd ? path : openSync(path, flag, options.mode);

    let offset = 0;
    let length = data.byteLength;
    try {
      while (length > 0) {
        const written = n.write(fd, data, offset, length, null);
        offset += written;
        length -= written;
      }

      if (flush) {
        n.sync(fd);
      }
    } finally {
      if (!isUserFd) n.close(fd);
    }
  }

  function appendFileSync(path, data, options) {
    options = getOptions(options, { encoding: 'utf8', mode: 0o666, flag: 'a' });

    // Don't make changes directly on options object
    options = copyObject(options);

    // Force append behavior when using a supplied file descriptor
    if (!options.flag || isFd(path))
      options.flag = 'a';

    writeFileSync(path, data, options);
  }

  function readFile(path, options, callback) {
    callback ||= options;
    errors().validateFunction(callback, 'cb');
    options = getOptions(options, { flag: 'r' });
    withCallback(callback, () => {
      checkAborted(options.signal);
      return readFileSync(path, options);
    });
  }

  // ---- paths ----

  let showExistsDeprecation = true;
  function existsSync(path) {
    try {
      path = getValidatedPath(path);
    } catch (err) {
      if (showExistsDeprecation && err?.code === 'ERR_INVALID_ARG_TYPE') {
        n.process().emitWarning(
          'Passing invalid argument types to fs.existsSync is deprecated', 'DeprecationWarning', 'DEP0187',
        );
        showExistsDeprecation = false;
      }
      return false;
    }

    return n.exists(path);
  }

  function statOf(path, options, link) {
    path = getValidatedPath(path);
    refuseBigInt(options);
    const stats = n.stat(path, link, options.throwIfNoEntry === false);
    return stats === undefined ? undefined : getStatsFromBinding(stats);
  }

  function statSync(path, options = kEmptyObject) {
    return statOf(path, options, false);
  }

  function lstatSync(path, options = kEmptyObject) {
    return statOf(path, options, true);
  }

  function stat(path, options = kEmptyObject, callback) {
    if (typeof options === 'function') {
      callback = options;
      options = kEmptyObject;
    } else if (options === null || typeof options !== 'object') {
      options = kEmptyObject;
    } else {
      options = getOptions(options);
    }
    errors().validateFunction(callback, 'cb');
    withCallback(callback, () => {
      checkAborted(options.signal);
      return statOf(path, options, false);
    });
  }

  function lstat(path, options = kEmptyObject, callback) {
    if (typeof options === 'function') {
      callback = options;
      options = kEmptyObject;
    }
    errors().validateFunction(callback, 'cb');
    // (node: throwIfNoEntry is an option of lstatSync only)
    withCallback(callback, statOf, path, { bigint: options.bigint }, true);
  }

  // A name of the system in the encoding that the caller wants.
  function encodeName(name, encoding) {
    if (!encoding || encoding === 'utf8' || encoding === 'utf-8') return name;
    const bytes = lazyBuffer().from(name);
    return encoding === 'buffer' ? bytes : bytes.toString(encoding);
  }

  function readdirSync(path, options) {
    options = getOptions(options);
    path = getValidatedPath(path);
    if (options.recursive != null) {
      validateBoolean(options.recursive, 'options.recursive');
    }

    const { encoding, recursive } = options;
    const withFileTypes = !!options.withFileTypes;
    if (!withFileTypes && !recursive) {
      const names = n.readdir(path, false);
      if (!encoding || encoding === 'utf8') return names;
      return names.map((name) => encodeName(name, encoding));
    }

    const results = [];
    const queue = [path];
    for (let q = 0; q < queue.length; q++) {
      const parent = queue[q];
      const names = n.readdir(parent, true);
      for (let i = 0; i < names.length; i += 2) {
        const name = names[i];
        const type = names[i + 1];
        const full = recursive ? lazyPath().join(parent, name) : undefined;
        if (withFileTypes) {
          results.push(new Dirent(encodeName(name, encoding), type, parent));
        } else {
          results.push(encodeName(lazyPath().relative(path, full), encoding));
        }
        // (a link to a directory too, as node: https://github.com/nodejs/node/issues/52663)
        if (recursive && (type === UV_DIRENT_DIR || (type === UV_DIRENT_LINK && isDirectoryLink(full)))) {
          queue.push(full);
        }
      }
    }
    return results;
  }

  function isDirectoryLink(path) {
    const stats = n.exists(path) ? n.stat(path, false, true) : undefined;
    return stats !== undefined && (stats[1] & S_IFMT) === S_IFDIR;
  }

  function readdir(path, options, callback) {
    callback = typeof options === 'function' ? options : callback;
    errors().validateFunction(callback, 'cb');
    withCallback(callback, readdirSync, path, typeof options === 'function' ? undefined : options);
  }

  function mkdirSync(path, options) {
    let mode = 0o777;
    let recursive = false;
    if (typeof options === 'number' || typeof options === 'string') {
      mode = parseFileMode(options, 'mode');
    } else if (options) {
      if (options.recursive !== undefined) {
        recursive = options.recursive;
        validateBoolean(recursive, 'options.recursive');
      }
      if (options.mode !== undefined) {
        mode = parseFileMode(options.mode, 'options.mode');
      }
    }

    const result = n.mkdir(getValidatedPath(path), mode, recursive);

    if (recursive) {
      return result;
    }
  }

  function unlinkSync(path) {
    n.unlink(getValidatedPath(path));
  }

  // node's SystemError with the code ERR_FS_EISDIR.
  function isDirectoryError(path) {
    const context = {
      code: 'EISDIR',
      message: 'is a directory',
      path,
      syscall: 'rm',
      errno: 21,
    };
    const message = `Path is a directory: rm returned EISDIR (is a directory) ${path}`;
    const err = new Error(message);
    const head = 'Error: ';
    if (typeof err.stack === 'string' && err.stack.startsWith(head)) {
      err.stack = `SystemError [ERR_FS_EISDIR]: ${err.stack.slice(head.length)}`;
    }
    err.code = 'ERR_FS_EISDIR';
    const shared = (key) => ({
      __proto__: null,
      get() { return context[key]; },
      set(value) { context[key] = value; },
      enumerable: true,
      configurable: true,
    });
    return Object.defineProperties(err, {
      name: {
        __proto__: null,
        value: 'SystemError',
        enumerable: false,
        writable: true,
        configurable: true,
      },
      info: {
        __proto__: null,
        value: context,
        enumerable: true,
        configurable: true,
        writable: false,
      },
      errno: shared('errno'),
      syscall: shared('syscall'),
      path: shared('path'),
      toString: {
        __proto__: null,
        value() { return `${this.name} [${this.code}]: ${this.message}`; },
        enumerable: false,
        writable: true,
        configurable: true,
      },
    });
  }

  const defaultRmOptions = {
    recursive: false,
    force: false,
    retryDelay: 100,
    maxRetries: 0,
  };

  function rmSync(path, options) {
    let opts = defaultRmOptions;
    if (options !== undefined) {
      errors().validateObject(options, 'options');
      opts = { ...defaultRmOptions, ...options };
      validateBoolean(opts.recursive, 'options.recursive');
      validateInt32(opts.retryDelay, 'options.retryDelay', 0);
      validateUint32(opts.maxRetries, 'options.maxRetries');
    }
    validateBoolean(opts.force, 'options.force');

    if (!opts.recursive || !opts.force) {
      const isDirectory = lstatSync(path, { throwIfNoEntry: !opts.force })?.isDirectory();
      if (isDirectory && !opts.recursive) {
        throw isDirectoryError(path);
      }
    }
    // (maxRetries and retryDelay: a removal is not tried again)
    n.rm(getValidatedPath(path), opts.force);
  }

  // Regex to find the device root on Windows (e.g. 'c:\\'), including trailing
  // slash.
  const splitRootRe = isWindows ? /^(?:[a-zA-Z]:|[\\/]{2}[^\\/]+[\\/][^\\/]+)?[\\/]*/ : /^\/*/;
  const separatorRe = isWindows ? /[\\/]/g : /\//g;

  // Finds the next portion of a (partial) path, up to the next path delimiter
  function nextPart(p, i) {
    separatorRe.lastIndex = i;
    const match = separatorRe.exec(p);
    return match === null ? -1 : match.index;
  }

  const isLink = (stats) => (stats[1] & S_IFMT) === S_IFLNK;

  // node's walk from the root to `p`: each part that is a link takes its place, and an error names
  // the first part that is not there.
  function walkRealpath(p) {
    const { resolve } = lazyPath();
    const seenLinks = new Map();
    const knownHard = new Set();

    // Current character position in p
    let pos;
    // The partial path so far, including a trailing slash if any
    let current;
    // The partial path without a trailing slash (except when pointing at a root)
    let base;
    // The partial path scanned in the previous round, with slash
    let previous;

    // Skip over roots
    current = base = splitRootRe.exec(p)[0];
    pos = current.length;

    // On windows, check that the root exists. On unix there is no need.
    if (isWindows) {
      n.stat(base, true, false);
      knownHard.add(base);
    }

    // Walk down the path, swapping out linked path parts for their real
    // values
    // NB: p.length changes.
    while (pos < p.length) {
      // find the next part
      const result = nextPart(p, pos);
      previous = current;
      if (result === -1) {
        const last = p.slice(pos);
        current += last;
        base = previous + last;
        pos = p.length;
      } else {
        current += p.slice(pos, result + 1);
        base = previous + p.slice(pos, result);
        pos = result + 1;
      }

      if (knownHard.has(base)) {
        continue;
      }

      const stats = n.stat(base, true, false);
      if (!isLink(stats)) {
        knownHard.add(base);
        continue;
      }

      // Read the link if it wasn't read before
      // dev/ino always return 0 on windows, so skip the check.
      let linkTarget;
      const id = isWindows ? base : `${stats[0]}:${stats[7]}`;
      if (seenLinks.has(id)) {
        linkTarget = seenLinks.get(id);
      } else {
        n.stat(base, false, false);
        linkTarget = n.readlink(base);
        seenLinks.set(id, linkTarget);
      }

      // Resolve the link, then start over
      p = resolve(resolve(previous, linkTarget), p.slice(pos));

      // Skip over roots
      current = base = splitRootRe.exec(p)[0];
      pos = current.length;

      // On windows, check that the root exists. On unix there is no need.
      if (isWindows && !knownHard.has(base)) {
        n.stat(base, true, false);
        knownHard.add(base);
      }
    }
    return p;
  }

  function realpathSync(p, options) {
    options = getOptions(options);
    p = lazyPath().resolve(getValidatedPath(typeof p === 'string' || isURL(p) ? p : `${p}`));
    let result;
    if (!isWindows) {
      try {
        // The system gives the same path in one step.
        result = n.realpath(p);
      } catch {
        // The walk finds the part that is not there.
      }
    }
    return encodeName(result ?? walkRealpath(p), options.encoding);
  }

  realpathSync.native = (path, options) => {
    options = getOptions(options);
    return encodeName(n.realpath(getValidatedPath(path)), options.encoding);
  };

  // ---- node:fs/promises ----

  const promises = {
    lstat(path, options = kEmptyObject) {
      return withPromise(statOf, path, { bigint: options.bigint }, true);
    },
    mkdir(path, options) {
      if (typeof options === 'number' || typeof options === 'string') {
        options = { mode: options };
      }
      return withPromise(mkdirSync, path, options);
    },
    readdir(path, options) {
      return withPromise(readdirSync, path, options);
    },
    readFile(path, options) {
      return withPromise(() => {
        options = getOptions(options, { flag: 'r' });
        checkAborted(options.signal);
        return readFileSync(path, options);
      });
    },
    stat(path, options = kEmptyObject) {
      return withPromise(statOf, path, options, false);
    },
    writeFile(path, data, options) {
      return withPromise(() => {
        options = getOptions(options, { encoding: 'utf8', mode: 0o666, flag: 'w', flush: false });
        errors().validateAbortSignal(options.signal);
        checkAborted(options.signal);
        writeFileSync(path, data, options);
      });
    },
  };

  return {
    appendFileSync,
    closeSync,
    existsSync,
    fstatSync,
    lstat,
    lstatSync,
    mkdirSync,
    openSync,
    readdir,
    readdirSync,
    readFile,
    readFileSync,
    readSync,
    realpathSync,
    rmSync,
    stat,
    statSync,
    unlinkSync,
    writeFileSync,
    writeSync,
    Dirent,
    Stats,
    promises,
  };
})
