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
// the places where an AbortSignal is asked and the phase of each callback are node's. Only a call that
// would wait for another program (a pipe with no bytes, a FIFO that nobody opened) and some large copies
// go to a thread (fs/work.rs).
//
//   readFile(path, cb):  checks now ─► POLL 1 open ─► POLL 2 size ─► POLL 3 read ─► POLL 4 close, cb
//                                                                    └ a file above 512 KB: one POLL
//                                                                      for each piece of 512 KB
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
    atCall,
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
    noRoom,
    parseFileMode,
    readdirRecursive,
    readEntries,
    stringToFlags,
    validateBoolean,
    validateStringAfterArrayBufferView,
  } = checks;

  const kReadFileBufferLength = 512 * 1024;
  const kWriteFileMaxChunkSize = 512 * 1024;

  // `work()` in the next POLL phase, then `done(err, result)`. An error of `done` is not one of `work`. A
  // host function that got `step` and gives it back did not end: `step(id)` comes in a later phase
  // (node/fs/work.rs). `early`: the program ends (`last_calls` there), so the call is made now; what it gave
  // waits for its turn.
  function op(work, done) {
    work = atCall(work);
    let made = false;
    let err = null;
    let result;
    const step = (id, early = false) => {
      if (!made) {
        try {
          result = work(step, id);
        } catch (e) {
          if (early && noRoom(e)) throw e;
          // (an earlier step gave `step`)
          result = undefined;
          err = e;
        }
      }
      made = early && result !== step;
      if (!early && result !== step) done(err, result);
    };
    n.later(step);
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

  // The step of the size: the rest of the file `fd`, to be read piece by piece. `next` reads one piece
  // and is true at the end; `result` gives the text of `encoding`, or the Buffer; `drop` ends a read
  // that has no result. The caller asks the signal before each piece, so an abort stops a long read, and
  // the timers of the program run between two pieces.
  function openedFile(fd, encoding) {
    const isUtf8 = encoding === 'utf8' || encoding === 'utf-8';
    const size = n.fileSize(fd);
    if (size === 0 || isUtf8) {
      // (a file with no size, or a text that Rust makes: Rust gathers the bytes)
      const id = n.beginPieces(size);
      return {
        // (a pipe has no size; a file with one never waits for another program)
        next: size === 0 ? (step, stepId) => n.nextPiece(id, fd, step, stepId) : () => n.nextPiece(id, fd),
        result() {
          const data = n.endPieces(id, isUtf8);
          return encoding && !isUtf8 ? data.toString(encoding) : data;
        },
        drop: () => n.dropPieces(id),
      };
    }
    // One Buffer for all pieces. The read stops at the size, whatever another program appends.
    const buffer = n.newBuffer(size);
    let pos = 0;
    return {
      next() {
        const length = size - pos;
        const bytesRead = n.read(fd, buffer, pos, length < kReadFileBufferLength ? length : kReadFileBufferLength, -1);
        pos += bytesRead;
        return bytesRead === 0 || pos === size;
      },
      result() {
        const data = pos < size ? buffer.slice(0, pos) : buffer;
        return encoding ? data.toString(encoding) : data;
      },
      drop() {},
    };
  }

  // ---- the callback forms ----

  function readFile(path, options, callback) {
    callback = makeCallback(callback || options);
    options = getOptions(options, { flag: 'r' });
    refuseUserBuffer(options);
    const { encoding, signal } = options;
    const isUserFd = isFd(path); // File descriptor ownership

    function close(fd, err, file) {
      const afterClose = (closeErr) => {
        if (err || closeErr) {
          file?.drop();
          return callback(aggregateTwoErrors(closeErr, err));
        }
        let data;
        try {
          data = file.result();
        } catch (e) {
          return callback(e);
        }
        callback(null, data);
      };
      if (isUserFd) n.process().nextTick(afterClose, null);
      else op(() => n.close(fd), afterClose);
    }

    function afterOpen(fd) {
      op(() => openedFile(fd, encoding), (err, file) => {
        if (err) return close(fd, err);
        const read = () => {
          if (signal?.aborted) return close(fd, abortError(signal), file);
          op(file.next, (err, end) => err || end ? close(fd, err, file) : read());
        };
        read();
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
    op((step, id) => n.open(path, flags, 0o666, step, id), (err, fd) => {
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
    return opPromise((step, id) => n.open(path, flags, mode, step, id));
  }

  async function readFileHandle(fd, { encoding, signal }) {
    throwIfAborted(signal);
    const file = await opPromise(() => openedFile(fd, encoding));
    try {
      do {
        throwIfAborted(signal);
      } while (!await opPromise(file.next));
      return file.result();
    } finally {
      file.drop();
    }
  }

  // (a new view for each piece, as in node: it throws if the buffer was detached meanwhile)
  // `isChunk`: a part of an iterable, where node asks the signal after each write and not before it.
  async function writeAll(fd, data, signal, isChunk) {
    data = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    let remaining = data.byteLength;
    while (remaining > 0) {
      if (!isChunk) throwIfAborted(signal);
      const length = remaining < kWriteFileMaxChunkSize ? remaining : kWriteFileMaxChunkSize;
      const bytesWritten = await opPromise((step, id) => n.write(fd, data, 0, length, null, step, id));
      remaining -= bytesWritten;
      if (isChunk) throwIfAborted(signal);
      data = new Uint8Array(data.buffer, data.byteOffset + bytesWritten, data.byteLength - bytesWritten);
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
      return writeAll(fd, data, signal, false);
    for await (const buf of data) {
      throwIfAborted(signal);
      const bytes = isArrayBufferView(buf) ? buf : lazyBuffer().from(buf, encoding || 'utf8');
      if (bytes.byteLength > 0) await writeAll(fd, bytes, signal, true);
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
      return opPromise(() => n.mkdir(path, bits, recursive, true));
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
