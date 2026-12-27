// `node:tty` and the streams of process.stdin, process.stdout and process.stderr: ports of node's
// lib/tty.js, of the parts of lib/net.js and lib/internal/stream_base_commons.js that a pipe or a terminal
// uses, of lib/internal/fs/sync_write_stream.js and of the stream part of
// lib/internal/bootstrap/switches/is_main_thread.js (v24.22.1; MIT, see THIRD-PARTY-LICENSE).
//
// The completion value is a function (process, n, uv) -> the record `ep9:stdio`. The host functions in `n`
// (node/stdio.rs) work on numbers that n.open(fd) gives; hooks.stream calls `event` for a stream.
//
//   kind of the file   stdout, stderr                  stdin
//   terminal           WriteStream (sync)              ReadStream
//   pipe, socket       Socket (async if it is full)    Socket
//   file, device       SyncWriteStream (sync)          fs.ReadStream
(function (process, n, uv) {
  'use strict';

  const errors = n.errors();
  const { codes, validateFunction, validateNumber } = errors;
  const { ErrnoException, UVException, notBuilt } = uv;
  const stream = n.load('node:stream');
  const fastWrites = n.load('ep9:fast_writes');
  const { inherit } = fastWrites;
  const { Buffer } = n.load('node:buffer');
  const { Duplex, Readable, Writable } = stream;
  const { setImmediate, setTimeout, clearTimeout } = n.load('node:timers');
  const isWindows = process.platform === 'win32';

  const kHandle = Symbol('kHandle');
  const kOwner = Symbol('owner_symbol');
  const kTimeout = Symbol('kTimeout');
  const kBytesRead = Symbol('kBytesRead');
  const kBytesWritten = Symbol('kBytesWritten');

  function noop() {}

  // ---- the handles ---------------------------------------------------------------------------------

  // The open handles by their numbers. A handle keeps the loop alive while it reads and has a reference,
  // and while a write waits (node/stdio.rs).
  const handles = new Map();
  let lastToken = 0;

  class LibuvStreamWrap {
    #id;
    #refed = true;
    #writes = new Map();
    #shut = false;

    constructor(fd) {
      this.fd = fd;
      this.reading = false;
      this.onread = null;
      this.bytesRead = 0;
      this.isStreamBase = true;
      this.#id = n.open(fd);
      handles.set(this.#id, this);
    }

    // (with the texts that the console has written past the stream)
    get bytesWritten() {
      return n.bytesWritten(this.#id);
    }

    get writeQueueSize() {
      let size = 0;
      for (const w of this.#writes.values()) size += w.bytes;
      return size;
    }

    readStart() {
      n.readStart(this.#id);
      return 0;
    }

    readStop() {
      n.readStop(this.#id);
      return 0;
    }

    ref() {
      this.#refed = true;
      n.setRef(this.#id, true);
    }

    unref() {
      this.#refed = false;
      n.setRef(this.#id, false);
    }

    hasRef() {
      return this.#refed && handles.has(this.#id);
    }

    setBlocking(on) {
      n.setBlocking(this.#id, Boolean(on));
      return 0;
    }

    // Writes a string (as UTF-8) or a Buffer. Gives 0 if all is written, an errno, or undefined: `done`
    // gets 0 or the errno later.
    write(data, done) {
      // (a pipe of Windows takes more bytes after the end, in node too)
      if (this.#shut && !isWindows) return n.EPIPE;
      const token = ++lastToken;
      const r = n.write(this.#id, data, token);
      if (r !== undefined) return r < 0 ? r : 0;
      this.#writes.set(token, { bytes: typeof data === 'string' ? Buffer.byteLength(data) : data.length, done });
      return undefined;
    }

    // No more writes; the other end gets the end of the data. `done` runs in the next turn of the loop.
    shutdown(done) {
      this.#shut = true;
      if (!isWindows) fastWrites.set(this[kOwner], undefined);
      const token = ++lastToken;
      this.#writes.set(token, { bytes: 0, done });
      n.shutdown(this.#id, token);
      return 0;
    }

    close(callback) {
      if (!handles.delete(this.#id)) return;
      const owner = this[kOwner];
      if (owner !== undefined) fastWrites.set(owner, undefined);
      n.close(this.#id);
      // (libuv never closes the numbers 0 to 2)
      if (this.fd > 2) {
        try {
          n.load('node:fs').closeSync(this.fd);
        } catch {
          // It was closed already.
        }
      }
      setImmediate(() => callback?.call(this));
    }

    getWindowSize(size) {
      const s = n.windowSize(this.fd);
      if (typeof s === 'number') return s;
      size[0] = s[0];
      size[1] = s[1];
      return 0;
    }

    setRawMode(mode) {
      return n.setMode(this.fd, mode);
    }

    getAsyncId() {
      return -1;
    }

    // An event of the loop: kind 0: `data` is a chunk; 1: the end; 2: an error of the read (its errno in
    // `value`); 3: the write `value` ended (its errno, or 0, in `data`).
    static event(id, kind, value, data) {
      const h = handles.get(id);
      if (h === undefined) return;
      if (kind === 3) {
        const w = h.#writes.get(value);
        h.#writes.delete(value);
        w?.done(data);
        return;
      }
      if (kind === 0) h.bytesRead += data.length;
      h.onread?.(kind, value, data);
    }
  }

  class Pipe extends LibuvStreamWrap {}
  class TTY extends LibuvStreamWrap {}
  const { event } = LibuvStreamWrap;

  // ---- net.Socket on a handle ----------------------------------------------------------------------

  function Socket(options) {
    if (!(this instanceof Socket)) return new Socket(options);
    this.connecting = false;
    this._hadError = false;
    this[kHandle] = null;
    this._parent = null;
    this._host = null;
    this[kTimeout] = null;
    this._closeAfterHandlingError = false;

    options = typeof options === 'number' ? { fd: options } : { ...options };
    if (options.handle === undefined && options.fd === undefined) throw notBuilt('new net.Socket() without a handle');
    // Default to *not* allowing half open sockets.
    options.allowHalfOpen = Boolean(options.allowHalfOpen);
    // For backwards compat do not emit close on destroy.
    options.emitClose = false;
    options.autoDestroy = true;
    // Handle strings directly.
    options.decodeStrings = false;
    Duplex.call(this, options);

    const { fd } = options;
    this._handle = options.handle ?? new Pipe(fd);
    if ((fd === 1 || fd === 2) && isWindows) {
      // Make stdout and stderr blocking on Windows
      this._handle.setBlocking(true);
      this._writev = null;
      this._write = syncWrite;
    }

    // Shut down the socket when we're finished with it.
    this.on('end', onReadableStreamEnd);

    this._sockname = null;
    this._handle[kOwner] = this;
    this._handle.onread = onStreamRead;

    this._pendingData = null;
    this._pendingEncoding = '';

    if (options.readable !== false && !options.manualStart) this.read(0);

    // Reserve properties
    this.server = null;
    this._server = null;

    // Used after `.destroy()`
    this[kBytesRead] = 0;
    this[kBytesWritten] = 0;
  }
  inherit(Socket, Duplex);

  Object.defineProperty(Socket.prototype, '_handle', {
    __proto__: null,
    get() {
      return this[kHandle];
    },
    set(v) {
      this[kHandle] = v;
    },
  });

  // The functions of a socket that need a connection of their own (node:net).
  for (const name of ['connect', 'resetAndDestroy']) {
    const f = () => {
      throw notBuilt(`net.Socket.prototype.${name}`);
    };
    Socket.prototype[name] = Object.defineProperty(f, 'name', { value: name });
  }

  // Refresh existing timeouts.
  Socket.prototype._unrefTimer = function _unrefTimer() {
    for (let s = this; s != null; s = s._parent) {
      if (s[kTimeout]) startTimeout(s, s[kTimeout].msecs);
    }
  };

  function startTimeout(socket, msecs) {
    clearTimeout(socket[kTimeout]?.id);
    const id = setTimeout(() => socket._onTimeout(), msecs).unref();
    socket[kTimeout] = { id, msecs };
  }

  Socket.prototype.setTimeout = function setStreamTimeout(msecs, callback) {
    if (this.destroyed) return this;
    // (each write starts the time again)
    if (this._isStdio) fastWrites.set(this, undefined);
    this.timeout = msecs;
    validateNumber(msecs, 'msecs');
    if (msecs < 0 || !Number.isFinite(msecs)) {
      throw new codes.ERR_OUT_OF_RANGE('msecs', 'a non-negative finite number', msecs);
    }
    if (callback !== undefined) validateFunction(callback, 'callback');
    clearTimeout(this[kTimeout]?.id);
    if (msecs === 0) {
      this[kTimeout] = null;
      if (callback !== undefined) this.removeListener('timeout', callback);
    } else {
      startTimeout(this, Math.min(msecs, 2 ** 31 - 1));
      if (callback !== undefined) this.once('timeout', callback);
    }
    return this;
  };

  Socket.prototype._onTimeout = function () {
    this.emit('timeout');
  };

  // (a pipe and a terminal have no such options: node does nothing for them too)
  Socket.prototype.setNoDelay = function (enable) {
    return this;
  };
  Socket.prototype.setKeepAlive = function (enable, initialDelayMsecs, intervalMsecs, count) {
    return this;
  };

  // The user has called .end(), and all the bytes have been sent out to the other side.
  Socket.prototype._final = function (cb) {
    if (!this._handle) return cb();
    this._handle.shutdown(() => cb());
  };

  // Provide a better error message when we call end() as a result of the other side sending a FIN.
  function writeAfterFIN(chunk, encoding, cb) {
    if (!this.writableEnded) return Duplex.prototype.write.call(this, chunk, encoding, cb);
    if (typeof encoding === 'function') {
      cb = encoding;
      encoding = null;
    }
    const er = new Error('This socket has been ended by the other party');
    er.code = 'EPIPE';
    if (typeof cb === 'function') process.nextTick(cb, er);
    this.destroy(er);
    return false;
  }

  Socket.prototype.address = function () {
    return this._getsockname();
  };
  Socket.prototype._getpeername = function () {
    return this._peername || {};
  };
  Socket.prototype._getsockname = function () {
    return {};
  };

  const getters = {
    _connecting() {
      return this.connecting;
    },
    pending() {
      return !this._handle || this.connecting;
    },
    readyState() {
      if (this.connecting) return 'opening';
      if (this.readable && this.writable) return 'open';
      if (this.readable && !this.writable) return 'readOnly';
      if (!this.readable && this.writable) return 'writeOnly';
      return 'closed';
    },
    bufferSize() {
      if (this._handle) return this.writableLength;
    },
  };
  for (const name of Object.keys(getters)) {
    Object.defineProperty(Socket.prototype, name, { __proto__: null, get: getters[name], configurable: name === 'pending' });
  }

  const shown = {
    bytesRead() {
      return this._handle ? this._handle.bytesRead : this[kBytesRead];
    },
    remoteAddress() {
      return this._getpeername().address;
    },
    remoteFamily() {
      return this._getpeername().family;
    },
    remotePort() {
      return this._getpeername().port;
    },
    localAddress() {
      return this._getsockname().address;
    },
    localPort() {
      return this._getsockname().port;
    },
    localFamily() {
      return this._getsockname().family;
    },
    _bytesDispatched() {
      return this._handle ? this._handle.bytesWritten : this[kBytesWritten];
    },
    bytesWritten() {
      let bytes = this._bytesDispatched;
      const { writableBuffer } = this;
      if (!writableBuffer) return undefined;
      for (const el of writableBuffer) {
        bytes += typeof el.chunk === 'string' ? Buffer.byteLength(el.chunk, el.encoding) : el.chunk.length;
      }
      return bytes;
    },
  };
  for (const name of Object.keys(shown)) {
    Object.defineProperty(Socket.prototype, name, { __proto__: null, get: shown[name], configurable: false, enumerable: true });
  }

  function tryReadStart(socket) {
    // Not already reading, start the flow
    socket._handle.reading = true;
    socket._handle.readStart();
  }

  // Just call handle.readStart until we have enough in the buffer
  Socket.prototype._read = function (size) {
    if (this._handle && !this._handle.reading) tryReadStart(this);
  };

  Socket.prototype.end = function (data, encoding, callback) {
    Duplex.prototype.end.call(this, data, encoding, callback);
    return this;
  };

  // Called when the 'end' event is emitted.
  function onReadableStreamEnd() {
    if (!this.allowHalfOpen) this.write = writeAfterFIN;
  }

  Socket.prototype.destroySoon = function () {
    if (this.writable) this.end();
    if (this.writableFinished) this.destroy();
    else this.once('finish', this.destroy);
  };

  function emitCloseNT(self) {
    self.emit('close', false);
  }

  Socket.prototype._destroy = function (exception, cb) {
    this.connecting = false;
    for (let s = this; s != null; s = s._parent) clearTimeout(s[kTimeout]?.id);
    if (this._handle) {
      const isException = exception ? true : false;
      this[kBytesRead] = this._handle.bytesRead;
      this[kBytesWritten] = this._handle.bytesWritten;
      this._handle.close(() => {
        this.emit('close', isException);
      });
      this._handle.onread = noop;
      this._handle = null;
      this._sockname = null;
      cb(exception);
    } else {
      cb(exception);
      process.nextTick(emitCloseNT, this);
    }
  };

  function ERR_SOCKET_CLOSED() {
    const e = new Error('Socket is closed');
    e.code = 'ERR_SOCKET_CLOSED';
    return e;
  }

  function dispatch(socket, data, cb) {
    if (!socket._handle) {
      cb(ERR_SOCKET_CLOSED());
      return;
    }
    socket._unrefTimer();
    const r = socket._handle.write(data, (err) => {
      if (err) return cb(new ErrnoException(err, 'write'));
      if (socket.destroyed) return cb(null);
      socket._unrefTimer();
      cb(null);
    });
    if (r === undefined) return;
    if (r !== 0) cb(new ErrnoException(r, 'write'));
    else cb();
  }

  // (the handle writes a string as UTF-8)
  function bytesOf(chunk, encoding) {
    if (typeof chunk !== 'string' || encoding === 'utf8' || encoding === 'utf-8') return chunk;
    return Buffer.from(chunk, encoding);
  }

  Socket.prototype._writev = function (chunks, cb) {
    // (large chunks go to the list one by one: no copy of all of them. An error of one is one of the next too)
    if (this._handle && this.writableLength > chunks.length * 4096) {
      const last = chunks.length - 1;
      for (let i = 0; i < last; i++) this._handle.write(bytesOf(chunks[i].chunk, chunks[i].encoding), noop);
      dispatch(this, bytesOf(chunks[last].chunk, chunks[last].encoding), cb);
      return;
    }
    const all = chunks.map(({ chunk, encoding }) => (typeof chunk === 'string' ? Buffer.from(chunk, encoding) : chunk));
    dispatch(this, Buffer.concat(all), cb);
  };

  Socket.prototype._write = function (data, encoding, cb) {
    dispatch(this, bytesOf(data, encoding), cb);
  };

  // node's makeSyncWrite: the pipes of stdout and stderr on Windows.
  function syncWrite(chunk, encoding, cb) {
    const r = this._handle.write(bytesOf(chunk, encoding), noop);
    if (r < 0) return cb(new UVException({ errno: r, syscall: 'write' }));
    cb();
  }

  Socket.prototype.ref = function () {
    this._handle?.ref();
    return this;
  };

  Socket.prototype.unref = function () {
    this._handle?.unref();
    return this;
  };

  function onStreamRead(kind, value, data) {
    const socket = this[kOwner];
    socket._unrefTimer();
    if (kind === 0) {
      if (socket.destroyed) return;
      if (!socket.push(data)) {
        this.reading = false;
        if (!socket.destroyed) this.readStop();
      }
      return;
    }
    if (kind === 2) {
      socket.destroy(new ErrnoException(value, 'read'));
      return;
    }
    if (!socket._readableState.endEmitted) {
      // Push a null to signal the end of data.
      socket.push(null);
      socket.read(0);
    }
  }

  // ---- node:tty ------------------------------------------------------------------------------------

  function isatty(fd) {
    return Number.isInteger(fd) && fd >= 0 && fd <= 2147483647 && n.isTTY(fd);
  }

  function openTTY(fd) {
    if (fd >> 0 !== fd || fd < 0) throw new uv.ERR_INVALID_FD(fd);
    if (!n.isTTY(fd)) throw new uv.ERR_TTY_INIT_FAILED(uv.context(n.EINVAL, 'uv_tty_init'));
    return new TTY(fd);
  }

  function ReadStream(fd, options) {
    if (!(this instanceof ReadStream)) return new ReadStream(fd, options);
    const handle = openTTY(fd);
    Socket.call(this, { readableHighWaterMark: 0, handle, manualStart: true, ...options });
    this.isRaw = false;
    this.rawMode = false;
    this.isTTY = true;
  }
  inherit(ReadStream, Socket);

  ReadStream.prototype.setRawMode = function (mode) {
    let rawMode;
    if (mode === 'io' || mode === 'raw') {
      rawMode = mode;
    } else if (typeof mode === 'string') {
      throw new codes.ERR_INVALID_ARG_VALUE('mode', mode, "must be true, false, 'raw', or 'io'");
    } else {
      rawMode = mode ? 'raw' : false;
    }
    const err = this._handle?.setRawMode(rawMode === 'io' ? 2 : rawMode === 'raw' ? 1 : 0);
    if (err) {
      this.emit('error', new ErrnoException(err, 'setRawMode'));
      return this;
    }
    this.isRaw = rawMode !== false;
    this.rawMode = rawMode;
    return this;
  };

  function WriteStream(fd) {
    if (!(this instanceof WriteStream)) return new WriteStream(fd);
    const handle = openTTY(fd);
    n.prepare(fd);
    Socket.call(this, { readableHighWaterMark: 0, handle, manualStart: true });
    // Prevents interleaved or dropped stdout/stderr output for terminals.
    this._handle.setBlocking(true);
    const winSize = [0, 0];
    if (!this._handle.getWindowSize(winSize)) {
      this.columns = winSize[0];
      this.rows = winSize[1];
    }
  }
  inherit(WriteStream, Socket);

  WriteStream.prototype.isTTY = true;
  // (lib/colors.js loads at the first question)
  WriteStream.prototype.getColorDepth = function getColorDepth(env = process.env) {
    return n.load('ep9:colors').getColorDepth(env);
  };
  WriteStream.prototype.hasColors = function hasColors(count, env) {
    return n.load('ep9:colors').hasColors.call(this, count, env);
  };

  WriteStream.prototype._refreshSize = function () {
    const oldCols = this.columns;
    const oldRows = this.rows;
    const winSize = [0, 0];
    const err = this._handle.getWindowSize(winSize);
    if (err) {
      this.emit('error', new ErrnoException(err, 'getWindowSize'));
      return;
    }
    const { 0: newCols, 1: newRows } = winSize;
    if (oldCols !== newCols || oldRows !== newRows) {
      this.columns = newCols;
      this.rows = newRows;
      this.emit('resize');
    }
  };

  // Backwards-compat
  WriteStream.prototype.cursorTo = function (x, y, callback) {
    return n.load('node:readline').cursorTo(this, x, y, callback);
  };
  WriteStream.prototype.moveCursor = function (dx, dy, callback) {
    return n.load('node:readline').moveCursor(this, dx, dy, callback);
  };
  WriteStream.prototype.clearLine = function (dir, callback) {
    return n.load('node:readline').clearLine(this, dir, callback);
  };
  WriteStream.prototype.clearScreenDown = function (callback) {
    return n.load('node:readline').clearScreenDown(this, callback);
  };
  WriteStream.prototype.getWindowSize = function () {
    return [this.columns, this.rows];
  };

  // ---- a file --------------------------------------------------------------------------------------

  function SyncWriteStream(fd, options) {
    Writable.call(this, { autoDestroy: true });
    options ||= {};
    this.fd = fd;
    this.readable = false;
    this.autoClose = options.autoClose === undefined ? true : options.autoClose;
  }
  inherit(SyncWriteStream, Writable);

  SyncWriteStream.prototype._write = function (chunk, encoding, cb) {
    const r = n.writeFile(this.fd, chunk);
    if (r < 0) cb(new UVException({ errno: r, syscall: 'write' }));
    else cb();
  };

  SyncWriteStream.prototype._destroy = function (err, cb) {
    if (this.fd === null) return cb(err);
    if (this.autoClose) n.load('node:fs').closeSync(this.fd);
    this.fd = null;
    cb(err);
  };

  SyncWriteStream.prototype.destroySoon = SyncWriteStream.prototype.destroy;

  // stdin that is a file, while node:fs has no ReadStream of its own.
  function FileReadStream(fd) {
    Readable.call(this, { autoDestroy: false });
    this.fd = fd;
    this.start = undefined;
    this.end = Infinity;
    this.pos = undefined;
    this.bytesRead = 0;
  }
  inherit(FileReadStream, Readable);
  Object.defineProperty(FileReadStream, 'name', { __proto__: null, value: 'ReadStream', configurable: true });

  FileReadStream.prototype._read = function () {
    if (this[kHandle] === undefined) {
      this[kHandle] = new LibuvStreamWrap(this.fd);
      this[kHandle].onread = (kind, value, data) => {
        this[kHandle].readStop();
        if (kind === 2) {
          this.destroy(new UVException({ errno: value, syscall: 'read' }));
        } else if (kind === 1) {
          this.push(null);
        } else {
          this.bytesRead += data.length;
          this.push(data);
        }
      };
    }
    this[kHandle].readStart();
  };

  // ---- process.stdin, process.stdout, process.stderr -----------------------------------------------

  function dummyDestroy(err, cb) {
    cb(err);
    this._undestroy();
    // We need to emit 'close' anyway so that the closing of the stream is observable. We just make sure we
    // are not going to do it twice.
    if (!this._writableState.emitClose) {
      process.nextTick(() => {
        this.emit('close');
      });
    }
  }

  // The handle that a stream of a worker writes with.
  const workerHandles = new WeakMap();

  // process.stdout and process.stderr of a worker (node: lib/internal/worker/io.js): no number of a file and
  // no terminal. The bytes go to the file of the process at once; in node the main thread writes them, in its
  // loop.
  class WritableWorkerStdio extends Writable {
    constructor() {
      super({ decodeStrings: false });
    }

    _write(chunk, encoding, cb) {
      const handle = workerHandles.get(this);
      if (handle === undefined) return cb();
      const done = (errno) => cb(errno === 0 ? null : new ErrnoException(errno, 'write'));
      const r = handle.write(bytesOf(chunk, encoding), done);
      if (r !== undefined) done(r);
    }
  }

  function makeWorkerOutput(fd) {
    const s = new WritableWorkerStdio();
    const kind = n.kind(fd);
    if (kind !== 'UNKNOWN') {
      const handle = new Pipe(fd);
      if (kind !== 'PIPE' || isWindows) handle.setBlocking(true);
      // (no handle of the program: process._getActiveHandles)
      handle.unref();
      workerHandles.set(s, handle);
      fastWrites.set(s, n.fast(fd));
    }
    n.madeStream(fd);
    return s;
  }

  // process.stdin of a worker has ended: the bytes of the process are those of the main thread.
  class ReadableWorkerStdio extends Readable {
    _read() {}
  }

  function makeWorkerInput() {
    const s = new ReadableWorkerStdio();
    s.push(null);
    return s;
  }

  function makeOutput(fd) {
    if (n.worker) return makeWorkerOutput(fd);
    let s;
    const kind = n.kind(fd);
    switch (kind) {
      case 'TTY':
        s = new WriteStream(fd);
        s._type = 'tty';
        break;
      case 'FILE':
        s = new SyncWriteStream(fd, { autoClose: false });
        s._type = 'fs';
        break;
      case 'PIPE':
        s = new Socket({ fd, readable: false, writable: true });
        s._type = 'pipe';
        break;
      default:
        // Provide a dummy black-hole output for e.g. non-console Windows applications.
        s = new Writable({
          write(buf, enc, cb) {
            cb();
          },
        });
    }
    // For supporting legacy API we put the FD here.
    s.fd = fd;
    s._isStdio = true;
    s.destroySoon = s.destroy;
    // Override _destroy so that the fd is never actually closed.
    s._destroy = dummyDestroy;
    if (s.isTTY) process.on('SIGWINCH', () => s._refreshSize());
    if (kind !== 'UNKNOWN') fastWrites.set(s, n.fast(fd));
    n.madeStream(fd);
    return s;
  }

  function makeInput() {
    if (n.worker) return makeWorkerInput();
    const fd = 0;
    let stdin;
    switch (n.kind(fd)) {
      case 'TTY':
        stdin = new ReadStream(fd);
        break;
      case 'FILE': {
        const fs = n.load('node:fs');
        stdin = fs.ReadStream === undefined ? new FileReadStream(fd) : new fs.ReadStream(null, { fd, autoClose: false });
        break;
      }
      case 'PIPE':
        stdin = new Socket({ fd, readable: true, writable: false, manualStart: true });
        // Make sure the stdin can't be `.end()`-ed
        stdin._writableState.ended = true;
        break;
      default:
        // Provide a dummy contentless input for e.g. non-console Windows applications.
        stdin = new Readable({ read() {} });
        stdin.push(null);
    }
    // For supporting legacy API we put the FD here.
    stdin.fd = fd;

    // If the user calls stdin.pause(), then we need to stop reading once the stream implementation does so
    // (one nextTick later), so that the process can close down.
    stdin.on('pause', () => {
      process.nextTick(onpause);
    });

    function onpause() {
      if (!stdin._handle) return;
      if (stdin._handle.reading && !stdin.readableFlowing) {
        stdin._readableState.reading = false;
        stdin._handle.reading = false;
        stdin._handle.readStop();
      }
    }
    return stdin;
  }

  // ---- the console ---------------------------------------------------------------------------------

  // node's Console[kWriteToConsole] for the stream `s`.
  function consoleWrite(s, text) {
    try {
      if (s.listenerCount('error') === 0) s.once('error', noop);
      s.write(text, (err) => {
        // An error that was not emitted yet: the listener keeps it from being an uncaught one.
        if (err !== null && !s._writableState?.errorEmitted && s.listenerCount('error') === 0) s.once('error', noop);
      });
    } catch (e) {
      // Console is a debugging utility, so it swallowing errors is not desirable even in edge cases such as
      // low stack space.
      if (e instanceof RangeError && e.message === 'Maximum call stack size exceeded') throw e;
    } finally {
      s.removeListener('error', noop);
    }
  }

  // The chunks that wait in the stream `s` go to its file, behind the one that waits there.
  function handOver(s) {
    for (const { chunk, encoding } of fastWrites.rest(s)) {
      const data = bytesOf(chunk, encoding);
      const handle = s._handle ?? workerHandles.get(s);
      if (handle) handle.write(data, noop);
      else n.writeFile(s.fd, data);
    }
  }

  return {
    tty: { isatty, ReadStream, WriteStream },
    Socket,
    SyncWriteStream,
    makeInput,
    makeOutput,
    consoleWrite,
    handOver,
    event,
    active: () => [...handles.values()].filter((h) => h.hasRef()),
    owner: (h) => h[kOwner] ?? h,
  };
})
