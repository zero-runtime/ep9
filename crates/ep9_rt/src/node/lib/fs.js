// Ported for ep9 from Node.js lib/fs.js (the sync functions), lib/internal/fs/utils.js,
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
// node/fs.rs. A path of bytes that are no UTF-8 stays bytes: their text is the name of another file.
//
// The usual call of a function (a path that is a string, no option but the usual ones) runs in
// node/fs/front.rs and never comes here: a program that reads a file does not open this file. Each other
// call comes to the function of the same name here, with node's checks, steps and errors.
// fs_async.js has the callback forms and the promises, fs_stats.js the classes Stats and Dirent,
// fs_more.js the other functions.
//
// The completion value is a function (n) -> the functions by their names, and the checks for
// fs_async.js.
(function (n) {
  'use strict';

  const { isArrayBufferView, isUint8Array } = n;
  const isWindows = n.isWindows();
  const { O_WRONLY, O_RDWR, O_CREAT, O_EXCL, O_TRUNC, O_APPEND, O_SYNC } = n;
  const O_RDONLY = 0;

  const S_IFMT = 0o170000;
  const S_IFLNK = 0o120000;
  const S_IFDIR = 0o040000;
  const S_IFIFO = 0o010000;
  const S_IFSOCK = 0o140000;
  const UV_DIRENT_DIR = 2;
  const UV_DIRENT_LINK = 3;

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
    // ('utf8' first: it does not open node:buffer)
    if (encoding && encoding !== 'utf8' && !lazyBuffer().isEncoding(encoding)) {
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

    if (options.encoding !== 'buffer')
      assertEncoding(options.encoding);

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

  // The text of the bytes of a path; the bytes themselves if they are no UTF-8. (Windows has no such
  // names.)
  function pathOfBytes(view) {
    const Buffer = lazyBuffer();
    const bytes = Buffer.from(view.buffer, view.byteOffset, view.byteLength);
    const path = bytes.toString();
    if (!path.includes('\ufffd') || Buffer.from(path).equals(bytes)) return path;
    if (isWindows) throw new Error('ep9_rt: the bytes of a path on Windows must be UTF-8');
    return Buffer.from(bytes);
  }

  function getValidatedPath(path, propName = 'path') {
    let shown = path;
    if (typeof path !== 'string') {
      if (isURL(path)) {
        shown = path = n.fileURLToPath(path);
      } else if (isUint8Array(path)) {
        path = pathOfBytes(path);
      } else {
        throw invalidArgType(propName, ['string', 'Buffer', 'URL'], path);
      }
    }
    if (path.includes('\u0000')) {
      throw invalidArgValue(propName, shown, 'must be a string, Uint8Array, or URL without null bytes');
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

  // `work` of an async call, whose turn comes later. On Windows a relative path belongs to the current directory
  // of the call (node makes it absolute there), on unix to the one of the turn (the system's).
  const atCall = isWindows ? (work) => {
    const folder = n.folder();
    return (step, id) => {
      if (n.folder() === folder) return work(step, id);
      n.folder(folder);
      try {
        return work(step, id);
      } finally {
        n.folder(-1);
      }
    };
  } : (work) => work;

  // The end of the program has no room on the stack for this call: it is made later, on an empty one
  // (`last_calls` in node/fs/work.rs).
  const noRoom = (err) => err?.message === 'Maximum call stack size exceeded';

  // ---- open files ----

  function openSync(path, flags, mode) {
    return n.open(
      getValidatedPath(path),
      stringToFlags(flags),
      parseFileMode(mode, 'mode', 0o666),
    );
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
    return n.statsOf(n.fstat(fd, !!options.bigint));
  }

  // ---- whole files ----

  function readFileSync(path, options) {
    options = getOptions(options, { flag: 'r' });
    if (options.buffer !== undefined)
      throw new Error('ep9_rt has no option `buffer` of readFile yet');
    if (options.encoding === 'utf8' || options.encoding === 'utf-8') {
      return n.readFileUtf8(isFd(path) ? path : getValidatedPath(path), stringToFlags(options.flag));
    }
    const buffer = isFd(path) ?
      n.readFile(path, O_RDONLY) :
      n.readFile(getValidatedPath(path), stringToFlags(options.flag));
    return options.encoding ? buffer.toString(options.encoding) : buffer;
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

    // C++ fast path for string data and UTF8 encoding
    if (typeof data === 'string' && (options.encoding === 'utf8' || options.encoding === 'utf-8')) {
      return n.writeFile(
        isFd(path) ? path : getValidatedPath(path),
        data,
        stringToFlags(flag),
        parseFileMode(options.mode, 'mode', 0o666),
      );
    }

    if (!isArrayBufferView(data)) {
      validateStringAfterArrayBufferView(data, 'data');
      data = lazyBuffer().from(data, options.encoding || 'utf8');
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
    const bigint = !!options.bigint;
    const stats = n.stat(path, link, options.throwIfNoEntry === false, bigint);
    return stats === undefined ? undefined : n.statsOf(stats);
  }

  function statSync(path, options = kEmptyObject) {
    return statOf(path, options, false);
  }

  function lstatSync(path, options = kEmptyObject) {
    return statOf(path, options, true);
  }

  // True if the caller wants the names of the system as text.
  const isText = (encoding) => !encoding || encoding === 'utf8' || encoding === 'utf-8';

  // The bytes of a name (n.readdir and n.realpath give them for an encoding that is not text).
  const encodeName = (bytes, encoding) => encoding === 'buffer' ? bytes : bytes.toString(encoding);

  // The forms of a name that n.readdir gives: text; a Buffer; text, or a Buffer if it is no UTF-8.
  const kText = 0;
  const kBytes = 1;
  const kExact = 2;

  // A name of the form kExact in the encoding of the caller.
  function nameIn(name, encoding) {
    if (!isText(encoding)) return encodeName(lazyBuffer().from(name), encoding);
    return typeof name === 'string' ? name : name.toString();
  }

  // The path of `name` (kExact) in the folder `parent`.
  function below(parent, name) {
    if (typeof parent === 'string' && typeof name === 'string') return lazyPath().join(parent, name);
    const Buffer = lazyBuffer();
    return Buffer.concat([Buffer.from(parent), Buffer.from('/'), Buffer.from(name)]);
  }

  function readdirSync(given, options) {
    options = getOptions(options);
    const path = getValidatedPath(given);
    if (options.recursive != null) {
      validateBoolean(options.recursive, 'options.recursive');
    }
    return options.recursive ? readdirRecursive(path, options) : readEntries(path, options, given);
  }

  // The names in `path`, or the Dirents. (A path that the caller gave as a Buffer stays one in a Dirent.)
  function readEntries(path, { encoding, withFileTypes }, given) {
    const list = n.readdir(path, !!withFileTypes, isText(encoding) ? kText : kBytes);
    if (!isText(encoding)) {
      for (let i = 0; i < list.length; i += withFileTypes ? 2 : 1)
        list[i] = encodeName(list[i], encoding);
    }
    return withFileTypes ? n.direntsOf(list, isUint8Array(given) ? given : path) : list;
  }

  // A row of n.readdir: is it a folder to walk? A link to one is, but not for promises with
  // `withFileTypes`.
  const isFolder = (kind, path, links) =>
    kind === UV_DIRENT_DIR || (links && kind === UV_DIRENT_LINK && isDirectory(path));

  // node's readdirSyncRecursive: one folder after the other.
  function readdirRecursive(basePath, { encoding, withFileTypes }) {
    const results = [];
    const queue = [[basePath, '']];
    for (let q = 0; q < queue.length; q++) {
      const [parent, shown] = queue[q];
      const list = n.readdir(parent, true, kExact);
      for (let i = 0; i < list.length; i += 2) {
        const full = below(parent, list[i]);
        const name = shown === '' ? list[i] : below(shown, list[i]);
        // (https://github.com/nodejs/node/issues/52663)
        if (isFolder(list[i + 1], full, true))
          queue.push([full, name]);
        if (withFileTypes) list[i] = nameIn(list[i], encoding);
        else results.push(nameIn(name, encoding));
      }
      if (withFileTypes) for (const dirent of n.direntsOf(list, parent)) results.push(dirent);
    }
    return results;
  }

  // True if the numbers of n.stat are of a file of this kind (undefined: no file).
  const isKind = (stats, kind) => stats !== undefined && (stats[1] & S_IFMT) === kind;

  // True if `path` leads to a directory (node's internalModuleStat).
  function isDirectory(path) {
    return n.exists(path) && isKind(n.stat(path, false, true), S_IFDIR);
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

  // The function `op` of fs_async.js or fs_more.js as one that gives a promise. As in node (handleErrorFromBinding of
  // lib/internal/fs/promises.js) the stack of its error is taken where the promise is waited for: `at async f`.
  const PromisePrototypeThen = Promise.prototype.then;
  const promiseOf = (op) => (work) => Reflect.apply(PromisePrototypeThen, new Promise((resolve, reject) => {
    op(work, (err, result) => err === null ? resolve(result) : reject(err));
  }), [undefined, handleErrorFromBinding]);
  function handleErrorFromBinding(error) {
    errors().captureStackTrace(error, handleErrorFromBinding);
    throw error;
  }

  // node's SystemError (lib/internal/errors.js): the code `key`, the text `prefix`, the facts of the call.
  class SystemError extends Error {
    constructor(key, prefix, context) {
      super();
      const message = `${prefix}: ${context.syscall} returned ` +
                      `${context.code} (${context.message}) ${context.path}`;
      errors().mark(this);
      const hidden = (value) => ({
        __proto__: null,
        value,
        enumerable: false,
        writable: true,
        configurable: true,
      });
      const shared = (name) => ({
        __proto__: null,
        get() { return name === 'path' ? context.path?.toString() : context[name]; },
        set(value) { context[name] = value; },
        enumerable: true,
        configurable: true,
      });

      this.code = key;
      Object.defineProperties(this, {
        name: hidden('SystemError'),
        message: hidden(message),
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
      });
    }

    toString() {
      return `${this.name} [${this.code}]: ${this.message}`;
    }
  }

  const systemError = (key, prefix, context) => new SystemError(key, prefix, context);
  const isDirectoryError = (path) => systemError('ERR_FS_EISDIR', 'Path is a directory', {
    code: 'EISDIR',
    message: 'is a directory',
    path,
    syscall: 'rm',
    errno: 21,
  });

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

    const valid = getValidatedPath(path);
    let isDirectory;
    if (!opts.recursive || !opts.force) {
      isDirectory = isKind(n.stat(valid, true, opts.force), S_IFDIR);
      if (isDirectory && !opts.recursive) {
        throw isDirectoryError(path);
      }
    }
    n.rm(valid, isDirectory, opts.maxRetries, opts.retryDelay);
  }

  // Regex to find the device root on Windows (e.g. 'c:\\'), including trailing
  // slash.
  const splitRootRe = isWindows ? /^(?:[a-zA-Z]:|[\\/]{2}[^\\/]+[\\/][^\\/]+)?[\\/]*/ : /^\/*/;
  const separatorRe = isWindows ? /[\\/]/g : /\//g;
  // The path to ask for the root of a namespaced drive: `\\?\C:\` would lose its last separator.
  const rootOf = (base) => (/^\\\\\?\\([a-zA-Z]:\\)$/.exec(base)?.[1] ?? base);

  // Finds the next portion of a (partial) path, up to the next path delimiter
  function nextPart(p, i) {
    separatorRe.lastIndex = i;
    const match = separatorRe.exec(p);
    return match === null ? -1 : match.index;
  }

  // node's walk from the root to `p`: each part that is a link takes its place, and an error names
  // the first part that is not there.
  function walkRealpath(p) {
    const { resolve } = lazyPath();
    const seenLinks = new Map();
    const knownHard = new Set();
    // True once the last link that was resolved leads to a pipe or a socket, which is where the walk
    // stops: `/proc/1/fd/pipe:[2]` is no path that the system knows.
    let reachedPipeOrSocket = false;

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
      n.stat(rootOf(base), true, false);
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
        if (reachedPipeOrSocket) break;
        continue;
      }

      const stats = n.stat(base, true, false);
      if (!isKind(stats, S_IFLNK)) {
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
        const target = n.stat(base, false, false);
        reachedPipeOrSocket = isKind(target, S_IFIFO) || isKind(target, S_IFSOCK);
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

  // (node: a value of another kind is its text)
  const realpathArgument = (p) =>
    getValidatedPath(typeof p === 'string' || isURL(p) || isUint8Array(p) ? p : `${p}`);

  function realpathSync(p, options) {
    const { encoding } = getOptions(options);
    const path = realpathArgument(p);
    let error;
    try {
      // The system gives the same path in one step. (undefined: it wrote a name in another way)
      const real = n.realpath(path || '.', !isText(encoding), true);
      if (real !== undefined) return isText(encoding) ? real : encodeName(real, encoding);
    } catch (err) {
      error = err;
    }
    if (typeof path === 'string') {
      // After an error the walk finds the part that is not there, or the pipe, which has no path of its own.
      const real = walkRealpath(lazyPath().resolve(path));
      return isText(encoding) ? real : encodeName(lazyBuffer().from(real), encoding);
    }
    throw error;
  }

  function realpathNative(path, options) {
    options = getOptions(options);
    path = getValidatedPath(path);
    if (isText(options.encoding)) return n.realpath(path, false, false);
    return encodeName(n.realpath(path, true, false), options.encoding);
  }

  return {
    appendFileSync,
    existsSync,
    fstatSync,
    lstatSync,
    mkdirSync,
    openSync,
    readdirSync,
    readFileSync,
    readSync,
    realpathNative,
    realpathSync,
    rmSync,
    statSync,
    unlinkSync,
    writeFileSync,
    writeSync,
    checks: {
      atCall,
      below,
      copyObject,
      errors,
      getOptions,
      getValidatedPath,
      isArrayBufferView,
      isDirectoryError,
      isFd,
      isFolder,
      isText,
      kEmptyObject,
      kExact,
      lazyBuffer,
      lazyPath,
      nameIn,
      noRoom,
      openSync,
      parseFileMode,
      promiseOf,
      readdirRecursive,
      readEntries,
      realpathArgument,
      realpathSync,
      stringToFlags,
      systemError,
      validateBoolean,
      validateInt32,
      validatePosition,
      validateStringAfterArrayBufferView,
      validateUint32,
    },
  };
})
