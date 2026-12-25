// Ported for ep9 from Node.js lib/fs.js (the callback forms), lib/internal/fs/read/context.js and
// lib/internal/fs/promises.js. Read from the sources in the node v24.22.1 binary (the e2e reference
// node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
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
// node/fs.rs. ep9_rt has no thread pool: where node gives an operation to a thread, `op` runs it later on
// the JS thread, in the next POLL phase of the loop, and then its callback. So the steps, their order,
// the places where an AbortSignal is asked and the phase of each callback are node's.
//
//   readFile(path, cb):  checks now ─► POLL 1 open ─► POLL 2 size ─► POLL 3 read ─► POLL 4 close, cb
//   stat(path, cb):      checks now ─► POLL 1 stat, cb
//
//   form            a wrong argument      an error of the system
//   x(..., cb)      thrown by the call    cb(err)
//   promises.x(..)  rejected              rejected
//
// The completion value is a function (n, checks) -> { lstat, readdir, readFile, stat, promises };
// `checks` comes from fs.js.
(function (n, checks) {
  'use strict';

  const {
    below,
    copyObject,
    errors,
    getOptions,
    getValidatedPath,
    isArrayBufferView,
    isFd,
    isFolder,
    kEmptyObject,
    kExact,
    lazyBuffer,
    nameIn,
    parseFileMode,
    readdirRecursive,
    readEntries,
    stringToFlags,
    validateBoolean,
    validateStringAfterArrayBufferView,
  } = checks;

  const kWriteFileMaxChunkSize = 512 * 1024;

  // `work()` in the next POLL phase, then `done(err, result)`. An error of `done` is not one of `work`.
  function op(work, done) {
    n.later(() => {
      let err = null;
      let result;
      try {
        result = work();
      } catch (e) {
        err = e;
      }
      done(err, result);
    });
  }

  // `work()` in the next POLL phase: a promise of its result.
  const opPromise = (work) => new Promise((resolve, reject) => {
    op(work, (err, result) => err === null ? resolve(result) : reject(err));
  });

  const abortError = (signal) => new (errors().AbortError)(undefined, { cause: signal.reason });

  function checkAborted(signal, callback) {
    if (signal?.aborted) {
      callback(abortError(signal));
      return true;
    }
    return false;
  }

  function throwIfAborted(signal) {
    if (signal?.aborted)
      throw abortError(signal);
  }

  function refuseUserBuffer(options) {
    if (options.buffer !== undefined)
      throw new Error('ep9_rt has no option `buffer` of readFile yet');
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

  // The callback gets no `this`.
  function makeCallback(cb) {
    errors().validateFunction(cb, 'cb');
    return (...args) => Reflect.apply(cb, undefined, args);
  }

  // The rest of the file `fd` as the text of `encoding`, or as a Buffer.
  const readRest = (fd, encoding) => encoding === 'utf8' || encoding === 'utf-8' ?
    n.readFileUtf8(fd, 0) :
    n.readFile(fd, 0);
  const decode = (data, encoding) => encoding && typeof data !== 'string' ? data.toString(encoding) : data;

  // ---- the callback forms ----

  function readFile(path, options, callback) {
    callback = makeCallback(callback || options);
    options = getOptions(options, { flag: 'r' });
    refuseUserBuffer(options);
    const { encoding, signal } = options;
    const isUserFd = isFd(path); // File descriptor ownership

    function close(fd, err, data) {
      const afterClose = (closeErr) => {
        if (err || closeErr)
          return callback(aggregateTwoErrors(closeErr, err));
        try {
          data = decode(data, encoding);
        } catch (e) {
          return callback(e);
        }
        callback(null, data);
      };
      if (isUserFd) n.process().nextTick(afterClose, null);
      else op(() => n.close(fd), afterClose);
    }

    function afterOpen(fd) {
      op(() => n.checkSize(fd), (err) => {
        if (err) return close(fd, err);
        if (signal?.aborted) return close(fd, abortError(signal));
        op(() => readRest(fd, encoding), (err, data) => close(fd, err, data));
      });
    }

    if (isUserFd) {
      n.process().nextTick(afterOpen, path);
      return;
    }
    if (checkAborted(signal, callback))
      return;
    const flags = stringToFlags(options.flag);
    path = getValidatedPath(path);
    op(() => n.open(path, flags, 0o666), (err, fd) => {
      if (err) callback(err);
      else afterOpen(fd);
    });
  }

  function statAfter(path, link, noThrow, bigint, callback) {
    op(() => n.stat(path, link, noThrow, !!bigint), (err, stats) => {
      if (err) callback(err);
      else callback(null, stats === undefined ? undefined : n.statsOf(stats));
    });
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

    callback = makeCallback(callback);
    path = getValidatedPath(path);

    if (checkAborted(options.signal, callback)) return;

    statAfter(path, false, options.throwIfNoEntry === false, options.bigint, callback);
  }

  function lstat(path, options = kEmptyObject, callback) {
    if (typeof options === 'function') {
      callback = options;
      options = kEmptyObject;
    }
    callback = makeCallback(callback);
    path = getValidatedPath(path);
    // (node: throwIfNoEntry is an option of lstatSync only)
    statAfter(path, true, false, options.bigint, callback);
  }

  function readdir(given, options, callback) {
    callback = makeCallback(typeof options === 'function' ? options : callback);
    options = getOptions(options);
    const path = getValidatedPath(given);
    if (options.recursive != null) {
      validateBoolean(options.recursive, 'options.recursive');
    }
    const { encoding, recursive, withFileTypes } = options;
    op(() => (recursive ? readdirRecursive : readEntries)(path, { encoding, withFileTypes }, given), (err, list) => {
      if (err) callback(err);
      else callback(null, list);
    });
  }

  // ---- node:fs/promises ----

  // node's handleFdClose: the result of `work` after the close of `fd`.
  async function closeAfter(work, fd) {
    let result;
    try {
      result = await work;
    } catch (opError) {
      try {
        await opPromise(() => n.close(fd));
      } catch (closeError) {
        throw aggregateTwoErrors(closeError, opError);
      }
      throw opError;
    }
    await opPromise(() => n.close(fd));
    return result;
  }

  async function open(path, flag, mode) {
    path = getValidatedPath(path);
    const flags = stringToFlags(flag);
    mode = parseFileMode(mode, 'mode', 0o666);
    return opPromise(() => n.open(path, flags, mode));
  }

  async function readFileHandle(fd, { encoding, signal }) {
    throwIfAborted(signal);
    await opPromise(() => n.checkSize(fd));
    throwIfAborted(signal);
    return decode(await opPromise(() => readRest(fd, encoding)), encoding);
  }

  async function writeAll(fd, view, signal) {
    let offset = 0;
    while (offset < view.byteLength) {
      throwIfAborted(signal);
      const length = Math.min(kWriteFileMaxChunkSize, view.byteLength - offset);
      offset += await opPromise(() => n.write(fd, view, offset, length, null));
    }
  }

  const isCustomIterable = (obj) => {
    const has = obj !== null && obj !== undefined &&
      (typeof obj[Symbol.asyncIterator] === 'function' || typeof obj[Symbol.iterator] === 'function');
    return has && !isArrayBufferView(obj) && typeof obj !== 'string';
  };

  async function writeFileHandle(fd, data, signal, encoding) {
    throwIfAborted(signal);
    if (!isCustomIterable(data))
      return writeAll(fd, data, signal);
    for await (const buf of data) {
      throwIfAborted(signal);
      const bytes = isArrayBufferView(buf) ? buf : lazyBuffer().from(buf, encoding || 'utf8');
      await writeAll(fd, bytes, signal);
      throwIfAborted(signal);
    }
  }

  // node's readdirRecursive of the promises: the last folder found comes first, and with
  // `withFileTypes` a link to a directory is not walked.
  async function walk(basePath, { encoding, withFileTypes }) {
    const read = (path) => opPromise(() => n.readdir(path, true, kExact));
    const results = [];
    const queue = [[basePath, '', await read(basePath)]];
    while (queue.length > 0) {
      const [parent, shown, list] = queue.pop();
      for (let i = 0; i < list.length; i += 2) {
        const kind = list[i + 1];
        const full = below(parent, list[i]);
        const name = shown === '' ? list[i] : below(shown, list[i]);
        results.push(withFileTypes ?
          n.direntsOf([nameIn(list[i], encoding), kind], parent)[0] :
          nameIn(name, encoding));
        if (isFolder(kind, full, !withFileTypes))
          queue.push([full, name, await read(full)]);
      }
    }
    return results;
  }

  const promises = {
    async lstat(path, options = kEmptyObject) {
      path = getValidatedPath(path);
      const bigint = !!options.bigint;
      return n.statsOf(await opPromise(() => n.stat(path, true, false, bigint)));
    },

    async mkdir(path, options) {
      if (typeof options === 'number' || typeof options === 'string') {
        options = { mode: options };
      }
      const {
        recursive = false,
        mode = 0o777,
      } = options || kEmptyObject;
      path = getValidatedPath(path);
      validateBoolean(recursive, 'options.recursive');
      const bits = parseFileMode(mode, 'mode', 0o777);
      return opPromise(() => n.mkdir(path, bits, recursive));
    },

    async readdir(given, options) {
      options = getOptions(options);
      // Make shallow copy to prevent mutating options from affecting results
      options = copyObject(options);
      const path = getValidatedPath(given);
      return options.recursive ? walk(path, options) : opPromise(() => readEntries(path, options, given));
    },

    async readFile(path, options) {
      options = getOptions(options, { flag: 'r' });
      refuseUserBuffer(options);
      const flag = options.flag || 'r';
      throwIfAborted(options.signal);
      const fd = await open(path, flag, 0o666);
      return closeAfter(readFileHandle(fd, options), fd);
    },

    async stat(path, options = kEmptyObject) {
      path = getValidatedPath(path);
      const noThrow = options.throwIfNoEntry === false;
      const bigint = !!options.bigint;
      const stats = await opPromise(() => n.stat(path, false, noThrow, bigint));
      return stats === undefined ? undefined : n.statsOf(stats);
    },

    async writeFile(path, data, options) {
      options = getOptions(options, { encoding: 'utf8', mode: 0o666, flag: 'w', flush: false });
      const flag = options.flag || 'w';
      const flush = options.flush ?? false;
      validateBoolean(flush, 'options.flush');

      if (!isArrayBufferView(data) && !isCustomIterable(data)) {
        validateStringAfterArrayBufferView(data, 'data');
        data = lazyBuffer().from(data, options.encoding || 'utf8');
      }

      const { signal } = options;
      errors().validateAbortSignal(signal);
      throwIfAborted(signal);

      const fd = await open(path, flag, options.mode);
      const write = async () => {
        await writeFileHandle(fd, data, signal, options.encoding);
        if (flush) await opPromise(() => n.sync(fd));
      };
      return closeAfter(write(), fd);
    },
  };

  // For fs_handle.js and fs_cp.js: the promises, and the parts of readFile and writeFile that a
  // FileHandle needs.
  n.promises = promises;
  n.whole = { isCustomIterable, readFileHandle, refuseUserBuffer, writeFileHandle };
  return { lstat, readdir, readFile, stat, promises };
})
