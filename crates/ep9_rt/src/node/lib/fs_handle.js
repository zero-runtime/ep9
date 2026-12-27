// Ported for ep9 from Node.js lib/internal/fs/promises.js: the class FileHandle and the functions of
// node:fs/promises that make or take one. Read from the source in the node v24.22.1 binary (the e2e
// reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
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
// ep9 changes: no primordials and no internal modules. readLines gives an object with an async iterator
// and close(), not the Interface of node:readline. Not here: readableWebStream (it needs web streams) and
// the transfer to another thread. A FileHandle that the program forgets stays open until the end of the
// process (node closes it when it collects the object, and warns).
//
//   open(path) ─► FileHandle ─► each method: fsCall counts it as a use ─► one step in the next POLL phase
//   close()    ─► waits until no method runs ─► the close of the file
//
// The completion value is a function (n, checks, m, more) -> { promises, FileHandle, readFile, writeFile,
// kRef, kUnref }.
(function (n, checks, m, more) {
  'use strict';

  const {
    errors,
    getOptions,
    getValidatedPath,
    isArrayBufferView,
    kEmptyObject,
    lazyBuffer,
    parseFileMode,
    stringToFlags,
    validateBoolean,
    validateStringAfterArrayBufferView,
  } = checks;
  const {
    abortError,
    opPromise,
    plans,
    readRange,
    takeBuffers,
    validateBuffer,
    validateBufferArray,
    validateObjectOrNull,
    writeRange,
    writeText,
  } = more.inner;
  // The reads and the writes of whole files of fs_async.js, by the number of the file.
  const { whole } = n;
  const EventEmitter = m.load('node:events');

  const none = () => {};

  const kHandle = Symbol('kHandle');
  const kFd = Symbol('kFd');
  const kRefs = Symbol('kRefs');
  const kClosePromise = Symbol('kClosePromise');
  const kCloseResolve = Symbol('kCloseResolve');
  const kCloseReject = Symbol('kCloseReject');
  const kRef = Symbol('kRef');
  const kUnref = Symbol('kUnref');

  const notBuilt = (name) => {
    throw new Error(`ep9_rt has no FileHandle.${name} of node:fs/promises yet`);
  };

  class FileHandle extends EventEmitter {
    #brandCheck = undefined;

    static isFileHandle(value) {
      return (value != null && typeof value === 'object' && #brandCheck in value);
    }

    // `fd`: the number of an open file.
    constructor(fd) {
      super();
      this[kHandle] = fd;
      this[kFd] = fd === undefined ? -1 : fd;
      this[kRefs] = 1;
      this[kClosePromise] = null;
    }

    getAsyncId() {
      return notBuilt('getAsyncId');
    }

    get fd() {
      return this[kFd];
    }

    appendFile(data, options) {
      return fsCall(writeFile, this, data, options);
    }

    chmod(mode) {
      return fsCall(fchmod, this, mode);
    }

    chown(uid, gid) {
      return fsCall(fchown, this, uid, gid);
    }

    datasync() {
      return fsCall(fdatasync, this);
    }

    sync() {
      return fsCall(fsync, this);
    }

    read(buffer, offset, length, position) {
      return fsCall(read, this, buffer, offset, length, position);
    }

    readv(buffers, position) {
      return fsCall(readv, this, buffers, position);
    }

    readFile(options) {
      return fsCall(readFile, this, options);
    }

    readLines(options = undefined) {
      return new Lines(this.createReadStream(options));
    }

    stat(options) {
      return fsCall(fstat, this, options);
    }

    truncate(len = 0) {
      return fsCall(ftruncate, this, len);
    }

    utimes(atime, mtime) {
      return fsCall(futimes, this, atime, mtime);
    }

    write(buffer, offset, length, position) {
      return fsCall(write, this, buffer, offset, length, position);
    }

    writev(buffers, position) {
      return fsCall(writev, this, buffers, position);
    }

    writeFile(data, options) {
      return fsCall(writeFile, this, data, options);
    }

    close = () => {
      if (this[kFd] === -1) {
        return Promise.resolve();
      }

      if (this[kClosePromise]) {
        return this[kClosePromise];
      }

      this[kRefs]--;
      if (this[kRefs] === 0) {
        this[kFd] = -1;
        this[kClosePromise] = closed(this, closeNow(this));
      } else {
        this[kClosePromise] = closed(this, new Promise((resolve, reject) => {
          this[kCloseResolve] = resolve;
          this[kCloseReject] = reject;
        }));
      }

      this.emit('close');
      return this[kClosePromise];
    };

    async [Symbol.asyncDispose]() {
      await this.close();
    }

    readableWebStream() {
      return notBuilt('readableWebStream');
    }

    createReadStream(options = undefined) {
      const { FileReadStream: ReadStream } = m.streams();
      return new ReadStream(undefined, { ...options, fd: this });
    }

    createWriteStream(options = undefined) {
      const { FileWriteStream: WriteStream } = m.streams();
      return new WriteStream(undefined, { ...options, fd: this });
    }

    [kRef]() {
      this[kRefs]++;
    }

    [kUnref]() {
      this[kRefs]--;
      if (this[kRefs] === 0) {
        this[kFd] = -1;
        settle(closeNow(this), this[kCloseResolve], this[kCloseReject]);
      }
    }
  }

  const closeNow = (handle) => {
    const fd = handle[kHandle];
    return opPromise(() => n.close(fd));
  };

  async function settle(work, resolve, reject) {
    try {
      await work;
    } catch (err) {
      reject(err);
      return;
    }
    resolve();
  }

  // `work`, then the handle forgets the promise of its close.
  async function closed(handle, work) {
    try {
      await work;
    } finally {
      handle[kClosePromise] = undefined;
      handle[kCloseResolve] = undefined;
      handle[kCloseReject] = undefined;
    }
  }

  async function fsCall(fn, handle, ...args) {
    if (handle[kRefs] === undefined) throw new Error('handle must be an instance of FileHandle');

    if (handle.fd === -1) {
      const err = new Error('file closed');
      err.code = 'EBADF';
      err.syscall = fn.name;
      throw err;
    }

    try {
      handle[kRef]();
      return await fn(handle, ...args);
    } finally {
      handle[kUnref]();
    }
  }

  // The lines of a stream, with the ends of lines that node:readline knows.
  class Lines {
    #input;

    constructor(input) {
      this.#input = input;
    }

    close() {
      this.#input.destroy();
    }

    async *[Symbol.asyncIterator]() {
      const { StringDecoder } = m.load('node:string_decoder');
      const decoder = new StringDecoder('utf8');
      let rest = '';
      for await (const chunk of this.#input) {
        // (a \r at the end can be the first half of \r\n)
        const lines = (rest + decoder.write(chunk)).split(/\r\n|\n|\r(?!$)|\u2028|\u2029/);
        rest = lines.pop();
        yield* lines;
      }
      rest += decoder.end();
      if (rest.endsWith('\r')) rest = rest.slice(0, -1);
      else if (rest === '') return;
      yield rest;
    }
  }

  // ---- the methods: `handle` is open while they run ----

  const fchmod = async (handle, mode) => opPromise(plans.fchmod(none, handle.fd, mode));
  const fchown = async (handle, uid, gid) => opPromise(plans.fchown(none, handle.fd, uid, gid));
  const fdatasync = async (handle) => opPromise(plans.fdatasync(none, handle.fd));
  const fsync = async (handle) => opPromise(plans.fsync(none, handle.fd));
  const ftruncate = async (handle, len) => opPromise(plans.ftruncate(none, handle.fd, len));
  const futimes = async (handle, atime, mtime) => opPromise(plans.futimes(none, handle.fd, atime, mtime));

  async function fstat(handle, options = kEmptyObject) {
    const bigint = !!options.bigint;
    const { fd } = handle;
    return opPromise(() => n.statsOf(n.fstat(fd, bigint)));
  }

  async function read(handle, bufferOrParams, offset, length, position) {
    let buffer = bufferOrParams;
    if (!isArrayBufferView(buffer)) {
      // This is fh.read(params)
      validateObjectOrNull(bufferOrParams);
      ({
        buffer = lazyBuffer().alloc(16384),
        offset = 0,
        length = buffer.byteLength - offset,
        position = null,
      } = bufferOrParams ?? kEmptyObject);
      validateBuffer(buffer);
    }

    if (offset !== null && typeof offset === 'object') {
      // This is fh.read(buffer, options)
      ({
        offset = 0,
        length = buffer.byteLength - offset,
        position = null,
      } = offset);
    }

    [offset, length, position] =
      readRange(buffer, offset, length ?? buffer.byteLength - (offset ?? 0), position);
    if (length === 0)
      return { __proto__: null, bytesRead: length, buffer };

    const { fd } = handle;
    const bytesRead = await opPromise(
      (step, id) => n.read(fd, buffer, offset, length, position, step, id));
    return { __proto__: null, bytesRead, buffer };
  }

  const placeOf = (position) => typeof position === 'number' ? position : null;

  async function readv(handle, buffers, position) {
    validateBufferArray(buffers);
    const { fd } = handle;
    const { list } = takeBuffers(buffers);
    const bytesRead = await opPromise(
      (step, id) => m.readv(fd, list, placeOf(position), step, id));
    return { __proto__: null, bytesRead, buffers };
  }

  async function write(handle, buffer, offset, length, position) {
    if (buffer?.byteLength === 0)
      return { __proto__: null, bytesWritten: 0, buffer };

    const { fd } = handle;
    let bytes = buffer;
    if (isArrayBufferView(buffer)) {
      if (typeof offset === 'object') {
        ({
          offset = 0,
          length = buffer.byteLength - offset,
          position = null,
        } = offset ?? kEmptyObject);
      }
      [offset, length, position] = writeRange(buffer, offset, length, position);
    } else {
      // This is fh.write(string, position, encoding)
      [bytes, position] = writeText(buffer, offset, length);
      offset = 0;
      length = bytes.byteLength;
    }
    const bytesWritten = await opPromise(
      (step, id) => n.write(fd, bytes, offset, length, position, step, id));
    return { __proto__: null, bytesWritten, buffer };
  }

  async function writev(handle, buffers, position) {
    validateBufferArray(buffers);
    if (buffers.length === 0)
      return { __proto__: null, bytesWritten: 0, buffers };
    const { fd } = handle;
    const { list, size } = takeBuffers(buffers);
    const bytesWritten = await opPromise(
      (step, id) => m.writev(fd, list, placeOf(position), step, id, size));
    return { __proto__: null, bytesWritten, buffers };
  }

  // ---- functions of node:fs/promises ----

  async function open(file, flags, mode) {
    file = getValidatedPath(file);
    const bits = stringToFlags(flags);
    mode = parseFileMode(mode, 'mode', 0o666);
    return new FileHandle(await opPromise((step, id) => n.open(file, bits, mode, step, id)));
  }

  // readFile and writeFile of a FileHandle, from its place in the file on; any other path: fs_async.js.
  async function readFile(file, options) {
    if (!FileHandle.isFileHandle(file)) return n.promises.readFile(file, options);
    options = getOptions(options, { flag: 'r' });
    whole.refuseUserBuffer(options);
    return whole.readFileHandle(file.fd, options);
  }

  async function writeFile(file, data, options) {
    if (!FileHandle.isFileHandle(file)) return n.promises.writeFile(file, data, options);
    options = getOptions(options, { encoding: 'utf8', mode: 0o666, flag: 'w', flush: false });
    validateBoolean(options.flush ?? false, 'options.flush');
    if (!isArrayBufferView(data) && !whole.isCustomIterable(data)) {
      validateStringAfterArrayBufferView(data, 'data');
      data = lazyBuffer().from(data, options.encoding || 'utf8');
    }
    const { signal } = options;
    errors().validateAbortSignal(signal);
    if (signal?.aborted) throw abortError(signal);
    return whole.writeFileHandle(file.fd, data, signal, options.encoding);
  }

  return { promises: { open }, FileHandle, readFile, writeFile, kRef, kUnref };
})
