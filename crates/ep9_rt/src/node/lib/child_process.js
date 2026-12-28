// Ported for ep9 from Node.js lib/child_process.js, lib/internal/child_process.js (ChildProcess,
// getValidStdio, spawnSync) and the parts of lib/net.js that a pipe of a child needs (Socket). Read from the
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
// ep9 changes: no primordials, no internal modules, no debug log, no diagnostics channels and no permission
// model. The process and its pipes are in Rust (node/child.rs, node/child/). Not here: fork and an 'ipc'
// stream, a pipe for the descriptors from 3 on, and an object of node:net as a stream of the child. Each
// throws an error that names it.
//
// The completion value is a function (n) -> { exports, dispatch }: the exports of node:child_process, and the
// function that gets the events of the children (node/child.rs `turn`).
(function (n) {
  'use strict';

  const EventEmitter = n.load('node:events');
  const { Buffer } = n.load('node:buffer');
  const process = n.load('node:process');
  const {
    AbortError,
    codes: { ERR_INVALID_ARG_TYPE, ERR_INVALID_ARG_VALUE, ERR_OUT_OF_RANGE },
    kEmptyObject,
    makeNodeErrorWithCode,
    validateAbortSignal,
    validateFunction,
    validateObject,
    validateString,
  } = n.errors();
  const isArrayBufferView = ArrayBuffer.isView;
  const isWindows = process.platform === 'win32';
  const kCustomPromisify = Symbol.for('nodejs.util.promisify.custom');

  const ERR_CHILD_PROCESS_STDIO_MAXBUFFER = makeNodeErrorWithCode(RangeError,
    'ERR_CHILD_PROCESS_STDIO_MAXBUFFER', (name) => `${name} maxBuffer length exceeded`);
  const ERR_INVALID_SYNC_FORK_INPUT = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_SYNC_FORK_INPUT',
    (input) => `Asynchronous forks do not support Buffer, TypedArray, DataView or string input: ${input}`);
  const ERR_CHILD_PROCESS_IPC_REQUIRED = makeNodeErrorWithCode(Error,
    'ERR_CHILD_PROCESS_IPC_REQUIRED',
    (name) => `Forked processes must have an IPC channel, missing value 'ipc' in ${name}`);
  const ERR_IPC_ONE_PIPE = makeNodeErrorWithCode(Error, 'ERR_IPC_ONE_PIPE',
    () => 'Child process can have only one IPC pipe');
  const ERR_IPC_SYNC_FORK = makeNodeErrorWithCode(Error, 'ERR_IPC_SYNC_FORK',
    () => 'IPC cannot be used with synchronous forks');
  const ERR_UNKNOWN_SIGNAL = makeNodeErrorWithCode(TypeError, 'ERR_UNKNOWN_SIGNAL',
    (signal) => `Unknown signal: ${signal}`);
  const ERR_UNKNOWN_ENCODING = makeNodeErrorWithCode(TypeError, 'ERR_UNKNOWN_ENCODING',
    (encoding) => `Unknown encoding: ${encoding}`);

  function notBuilt(what) {
    const e = new Error(`ep9_rt has no body for ${what} yet`);
    e.code = 'ERR_METHOD_NOT_IMPLEMENTED';
    return e;
  }

  // node's ErrnoException of the pair `[code, errno]` of a host function.
  function errnoException([code, errno], syscall) {
    const ex = new Error(`${syscall} ${code}`);
    ex.errno = errno;
    ex.code = code;
    ex.syscall = syscall;
    return ex;
  }

  // node's genericNodeError.
  function genericNodeError(message, errorProperties) {
    const err = new Error(message);
    Object.assign(err, errorProperties);
    return err;
  }

  // ---- lib/internal/util.js, lib/internal/validators.js ----

  function convertToValidSignal(signal) {
    if (typeof signal === 'number' && signal !== 0 && Object.values(n.signals).includes(signal))
      return signal;

    if (typeof signal === 'string') {
      const name = signal.toUpperCase();
      if (Object.hasOwn(n.signals, name)) return n.signals[name];
    }

    throw new ERR_UNKNOWN_SIGNAL(signal);
  }

  function validateBoolean(value, name) {
    if (typeof value !== 'boolean')
      throw new ERR_INVALID_ARG_TYPE(name, 'boolean', value);
  }

  function validateArray(value, name) {
    if (!Array.isArray(value)) throw new ERR_INVALID_ARG_TYPE(name, 'Array', value);
  }

  // lib/internal/fs/utils.js getValidatedPath, and the text of the path.
  function getValidatedPath(fileURLOrPath, propName) {
    let path = fileURLOrPath;
    if (path?.href && path.protocol && path.auth === undefined && path.path === undefined)
      path = n.load('node:url').fileURLToPath(path);
    if (typeof path !== 'string' && !(path instanceof Uint8Array)) {
      throw new ERR_INVALID_ARG_TYPE(propName, ['string', 'Buffer', 'URL'], path);
    }
    const text = typeof path === 'string' ? path : Buffer.from(path).toString();
    if (text.includes('\u0000'))
      throw new ERR_INVALID_ARG_VALUE(propName, path, 'must be a string, Uint8Array, or URL without null bytes');
    return text;
  }

  // ---- lib/net.js: the end of a pipe that this process has ----

  // The children by the number of their handle: the ChildProcess and its streams.
  const children = new Map();
  let Socket;

  function makeSocketClass() {
    const { Duplex } = n.load('node:stream');
    const kChild = Symbol('kChild');
    const kIndex = Symbol('kIndex');
    const kReading = Symbol('kReading');
    const kOnClosed = Symbol('kOnClosed');
    const kOnWritten = Symbol('kOnWritten');
    const kOnShut = Symbol('kOnShut');
    const kBytes = Symbol('kBytes');

    // (`handle` is null after the end of the stream)
    Socket = class Socket extends Duplex {
      constructor(child, index) {
        super({
          allowHalfOpen: false,
          autoDestroy: true,
          // The close of the handle says when it is.
          emitClose: false,
          decodeStrings: false,
          readable: index > 0,
        });
        this.connecting = false;
        this[kChild] = child;
        this[kIndex] = index;
        // (the thread of the pipe reads from the start)
        this[kReading] = index > 0;
        this[kOnWritten] = [];
        this[kOnShut] = null;
        this[kBytes] = 0;
        if (index > 0) this.read(0);
      }

      get _handle() {
        const child = this[kChild];
        return child === null ? null : { fd: -1, reading: this[kReading] };
      }

      get bytesRead() {
        return this[kIndex] > 0 ? this[kBytes] : 0;
      }

      get bytesWritten() {
        return this[kIndex] > 0 ? 0 : this[kBytes];
      }

      get pending() {
        return this[kChild] === null;
      }

      get readyState() {
        if (this.readable && this.writable) return 'open';
        if (this.readable) return 'readOnly';
        return this.writable ? 'writeOnly' : 'closed';
      }

      _read() {
        if (this[kChild] !== null && !this[kReading]) {
          this[kReading] = true;
          n.read(this[kChild], this[kIndex], true);
        }
      }

      _write(chunk, encoding, cb) {
        if (this[kChild] === null) {
          const error = new Error('This socket has been ended by the other party');
          error.code = 'EPIPE';
          cb(error);
          return;
        }
        if (this[kIndex] > 0) {
          // (the reading end of a pipe of one direction)
          cb(errnoException(['EPIPE', n.systemError('EPIPE')], 'write'));
          return;
        }
        const bytes = typeof chunk === 'string' ? Buffer.from(chunk, encoding) : chunk;
        const result = n.write(this[kChild], bytes);
        if (typeof result === 'object') {
          cb(errnoException(result, 'write'));
          return;
        }
        this[kBytes] += bytes.byteLength;
        // (true: the pipe took all bytes in the call)
        if (result) cb();
        else this[kOnWritten].push(cb);
      }

      _final(cb) {
        // The shutdown of a pipe ends in a later phase of the loop, but before all other events of the child, also
        // before its 'exit': the program made it when the child was there (node: a pending request of libuv).
        this[kOnShut] = cb;
        if (this[kChild] !== null && this[kIndex] === 0) n.shut(this[kChild]);
        n.load('node:timers').setImmediate(() => Socket.onShut(this));
      }

      _destroy(exception, cb) {
        this.connecting = false;
        const child = this[kChild];
        if (child !== null) {
          this[kChild] = null;
          this[kOnClosed] = () => {
            this.emit('close', !!exception);
          };
          // (a write that waits hears of it in the CLOSE phase, before the 'close': ECANCELED)
          n.close(child, this[kIndex]);
          cb(exception);
        } else {
          cb(exception);
          process.nextTick(() => this.emit('close', false));
        }
      }

      destroySoon() {
        if (this.writable)
          this.end();

        if (this.writableFinished)
          this.destroy();
        else
          this.once('finish', this.destroy);
      }

      ref() {
        if (this[kChild] !== null) n.setRef(this[kChild], this[kIndex], true);
        return this;
      }

      unref() {
        if (this[kChild] !== null) n.setRef(this[kChild], this[kIndex], false);
        return this;
      }

      setTimeout() {
        throw notBuilt('the method setTimeout() of a stream of a child process');
      }

      // The events of the pipe (`dispatch`).

      static onData(stream, bytes) {
        if (stream[kChild] === null) return;
        stream[kBytes] += bytes.length;
        if (!stream.push(bytes) && stream[kReading]) {
          stream[kReading] = false;
          if (!stream.destroyed) n.read(stream[kChild], stream[kIndex], false);
        }
      }

      static onEnd(stream, error) {
        if (stream[kChild] === null) return;
        if (error !== undefined) {
          stream.destroy(errnoException(error, 'read'));
          return;
        }
        // Push a null to signal the end of stream, and read(0) so that a stream with no data ends.
        stream.push(null);
        stream.read(0);
      }

      static onWritten(stream, error) {
        const cb = stream[kOnWritten].shift();
        if (cb === undefined) return;
        // (node's onWriteComplete: the callback of the write comes first, and the stream ends itself after it)
        if (error !== undefined) cb(errnoException(error, 'write'));
        else cb();
      }

      static onShut(stream) {
        const cb = stream[kOnShut];
        stream[kOnShut] = null;
        if (cb !== null) cb();
      }

      static onClosed(stream) {
        stream[kOnClosed]();
      }
    };
    // (node: writable, and the names of a function that the Duplex calls)
    return Socket;
  }

  const kData = 0;
  const kClosed = 1;
  const kWritten = 2;
  const kEnded = 3;
  const kClose = 4;
  const kShut = 5;

  // One event of the child `id` (node/child.rs `turn`, `close_turn`).
  function dispatch(id, kind, a, b) {
    const child = children.get(id);
    if (child === undefined) return;
    switch (kind) {
      case kData:
        Socket.onData(child.streams[a], b);
        break;
      case kClosed:
        Socket.onEnd(child.streams[a], b);
        break;
      case kWritten:
        Socket.onWritten(child.streams[0], a);
        break;
      case kEnded:
        done(child, id);
        child.handle.onexit(a, b);
        break;
      case kClose:
        done(child, id);
        Socket.onClosed(child.streams[a]);
        break;
      case kShut:
        Socket.onShut(child.streams[0]);
        break;
    }
  }

  // One part of a child, its process or a stream, is gone.
  function done(child, id) {
    if (--child.open === 0) children.delete(id);
  }

  // ---- lib/internal/child_process.js ----

  // node's process_wrap Process.
  class Process {
    #id = 0;
    onexit = null;

    // The error `[code, errno]`, or undefined.
    spawn(options, slots) {
      const [id, ...rest] = n.spawn({ __proto__: null, ...options, slots });
      const started = rest.length === 1;
      const child = { handle: this, streams: [], open: started ? 1 : 0 };
      this.stream = (i) => {
        if (Socket === undefined) makeSocketClass();
        // (one that did not start has only its streams)
        if (child.open++ === 0) children.set(id, child);
        return child.streams[i] = new Socket(id, i);
      };
      if (!started) return rest;
      this.#id = id;
      this.pid = rest[0];
      children.set(id, child);
      return undefined;
    }

    kill(signal) {
      return this.#id === 0 ? false : n.kill(this.#id, signal);
    }

    ref() {
      if (this.#id !== 0) n.setRef(this.#id, undefined, true);
    }

    unref() {
      if (this.#id !== 0) n.setRef(this.#id, undefined, false);
    }
  }

  // The kinds of a stream that are no descriptor (node/child.rs).
  const kPipe = -1;
  const kIgnore = -2;
  const kInherit = -3;

  function stdioStringToArray(stdio, channel) {
    const options = [];

    switch (stdio) {
      case 'ignore':
      case 'overlapped':
      case 'pipe': options.push(stdio, stdio, stdio); break;
      case 'inherit': options.push(0, 1, 2); break;
      default:
        throw new ERR_INVALID_ARG_VALUE('stdio', stdio);
    }

    if (channel) options.push(channel);

    return options;
  }

  function getValidStdio(stdio, sync) {
    // Replace shortcut with an array
    if (typeof stdio === 'string') {
      stdio = stdioStringToArray(stdio);
    } else if (!Array.isArray(stdio)) {
      throw new ERR_INVALID_ARG_VALUE('stdio', stdio);
    }

    // At least 3 stdio will be created
    while (stdio.length < 3) stdio.push(undefined);

    const all = [];
    for (let i = 0; i < stdio.length; i++) {
      // Defaults
      const one = stdio[i] ?? (i < 3 ? 'pipe' : 'ignore');

      if (one === 'ignore') {
        all.push({ type: 'ignore' });
      } else if (one === 'pipe' || one === 'overlapped' || (typeof one === 'number' && one < 0)) {
        all.push({
          type: one === 'overlapped' ? 'overlapped' : 'pipe',
          readable: i === 0,
          writable: i !== 0,
        });
      } else if (one === 'ipc') {
        if (sync) throw new ERR_IPC_SYNC_FORK();
        if (all.some(({ type }) => type === 'ipc')) throw new ERR_IPC_ONE_PIPE();
        all.push({ type: 'ipc' });
      } else if (one === 'inherit') {
        all.push({ type: 'inherit', fd: i });
      } else if (typeof one === 'number' || typeof one.fd === 'number') {
        all.push({ type: 'fd', fd: typeof one === 'number' ? one : one.fd });
      } else if (isArrayBufferView(one) || typeof one === 'string') {
        // (node: a synchronous form takes no slot for it)
        if (!sync) throw new ERR_INVALID_SYNC_FORK_INPUT(n.load('node:util').inspect(one));
      } else if (Socket !== undefined && one instanceof Socket) {
        all.push({ type: 'wrap' });
      } else {
        throw new ERR_INVALID_ARG_VALUE('stdio', one);
      }
    }
    return all;
  }

  // The numbers of the 3 streams for node/child.rs.
  function slotsOf(stdio) {
    return stdio.map((one, i) => {
      if (one.type === 'ignore') return kIgnore;
      if (one.type === 'ipc') throw notBuilt("child_process.fork() and a child process with an 'ipc' stream");
      if (one.type === 'wrap')
        throw notBuilt('a stream of a child process as the stdio of another one');
      if (i > 2) throw notBuilt(`a child process with a stream for the descriptor ${i}`);
      if (one.type === 'inherit') return kInherit;
      return one.type === 'fd' ? one.fd : kPipe;
    });
  }

  function ChildProcess() {
    Reflect.apply(EventEmitter, this, []);

    this._closesNeeded = 1;
    this._closesGot = 0;
    this.connected = false;

    this.signalCode = null;
    this.exitCode = null;
    this.killed = false;
    this.spawnfile = null;

    this._handle = new Process();

    // (`exitCode`: a pair `[code, errno]` if the child did not start, or if nobody knows how it ended)
    this._handle.onexit = (exitCode, signalCode) => {
      const failed = typeof exitCode === 'object' && exitCode !== null ? exitCode : undefined;
      if (signalCode) {
        this.signalCode = signalCode;
      } else {
        this.exitCode = failed === undefined ? exitCode : failed[1];
      }

      if (this.stdin) {
        this.stdin.destroy();
      }

      this._handle = null;

      if (failed !== undefined) {
        const syscall = this.spawnfile ? 'spawn ' + this.spawnfile : 'spawn';
        const err = errnoException(failed, syscall);

        if (this.spawnfile)
          err.path = this.spawnfile;

        err.spawnargs = this.spawnargs.slice(1);
        this.emit('error', err);
      } else {
        this.emit('exit', this.exitCode, this.signalCode);
      }

      // If any of the stdio streams have not been touched,
      // then pull all the data through so that it can get the
      // eof and emit a 'close' event.
      // Do it on nextTick so that the user has one last chance
      // to consume the output, if for example they only want to
      // start reading the data once the process exits.
      process.nextTick(flushStdio, this);

      maybeClose(this);
    };
  }
  Object.setPrototypeOf(ChildProcess.prototype, EventEmitter.prototype);
  Object.setPrototypeOf(ChildProcess, EventEmitter);

  function flushStdio(subprocess) {
    const stdio = subprocess.stdio;

    if (stdio == null) return;

    for (let i = 0; i < stdio.length; i++) {
      const stream = stdio[i];
      if (!stream || !stream.readable) {
        continue;
      }
      stream.resume();
    }
  }

  ChildProcess.prototype.spawn = function spawn(options) {
    validateObject(options, 'options');

    // If no `stdio` option was given - use default
    const stdio = options.stdio = getValidStdio(options.stdio || 'pipe', false);

    if (options.serialization !== undefined && options.serialization !== 'json' &&
        options.serialization !== 'advanced') {
      throw new ERR_INVALID_ARG_VALUE('options.serialization', options.serialization,
                                      "must be one of: undefined, 'json', 'advanced'");
    }

    if (options.envPairs !== undefined && stdio.some(({ type }) => type === 'ipc'))
      validateArray(options.envPairs, 'options.envPairs');

    validateString(options.file, 'options.file');
    this.spawnfile = options.file;

    if (options.args === undefined) {
      this.spawnargs = [];
    } else {
      validateArray(options.args, 'options.args');
      this.spawnargs = options.args;
    }

    const slots = slotsOf(stdio);
    const err = this._handle.spawn(options, slots);

    // Run-time errors should emit an error, not throw an exception.
    if (err === undefined) {
      process.nextTick(onSpawnNT, this);
    } else if (err[0] === 'EACCES' || err[0] === 'EAGAIN' || err[0] === 'EMFILE' ||
               err[0] === 'ENFILE' || err[0] === 'ENOENT') {
      process.nextTick(onErrorNT, this, err);

      // There is no point in continuing when we've hit EMFILE or ENFILE
      // because we won't be able to set up the stdio file descriptors.
      if (err[0] === 'EMFILE' || err[0] === 'ENFILE')
        return err[1];
    } else {
      this._handle = null;

      throw errnoException(err, 'spawn');
    }

    this.pid = this._handle.pid;

    this.stdio = stdio.map((stream, i) => {
      if (slots[i] !== kPipe) return null;
      const socket = this._handle.stream(i);
      if (i > 0) {
        this._closesNeeded++;
        socket.on('close', () => {
          maybeClose(this);
        });
      }
      return socket;
    });
    const [stdin, stdout, stderr] = this.stdio;
    // (node: in this order, before `stdio`)
    delete this.stdio;
    this.stdin = stdin;
    this.stdout = stdout;
    this.stderr = stderr;
    this.stdio = [stdin, stdout, stderr, ...stdio.slice(3).map(() => null)];

    return err === undefined ? 0 : err[1];
  };

  function onErrorNT(self, err) {
    self._handle.onexit(err);
  }

  function onSpawnNT(self) {
    self.emit('spawn');
  }

  ChildProcess.prototype.kill = function kill(sig) {

    const signal = sig === 0 ? sig :
      convertToValidSignal(sig === undefined ? 'SIGTERM' : sig);

    if (this._handle) {
      const sent = this._handle.kill(signal);
      if (sent === true) {
        /* Success. */
        this.killed = true;
        return true;
      }
      if (sent === false || sent[0] === 'ESRCH') {
        /* Already dead. */
      } else if (sent[0] === 'EINVAL' || sent[0] === 'ENOSYS') {
        /* The underlying platform doesn't support this signal. */
        throw errnoException(sent, 'kill');
      } else {
        /* Other error, almost certainly EPERM. */
        this.emit('error', errnoException(sent, 'kill'));
      }
    }

    /* Kill didn't succeed. */
    return false;
  };

  if (Symbol.dispose !== undefined) {
    Object.defineProperty(ChildProcess.prototype, Symbol.dispose, {
      __proto__: null,
      enumerable: true,
      configurable: true,
      writable: true,
      value: function() {
        if (!this.killed) {
          this.kill();
        }
      },
    });
  }

  ChildProcess.prototype.ref = function ref() {
    if (this._handle) this._handle.ref();
  };

  ChildProcess.prototype.unref = function unref() {
    if (this._handle) this._handle.unref();
  };

  function maybeClose(subprocess) {
    subprocess._closesGot++;

    if (subprocess._closesGot === subprocess._closesNeeded) {
      subprocess.emit('close', subprocess.exitCode, subprocess.signalCode);
    }
  }

  // ---- lib/child_process.js ----

  const MAX_BUFFER = 1024 * 1024;

  // (There is no channel between two processes yet: `slotsOf` refuses it after node's checks.)
  function fork(modulePath, args = [], options) {
    modulePath = getValidatedPath(modulePath, 'modulePath');

    // Get options and args arguments.
    let execArgv;

    if (args == null) {
      args = [];
    } else if (typeof args === 'object' && !Array.isArray(args)) {
      options = args;
      args = [];
    } else {
      validateArray(args, 'args');
    }

    if (options != null) {
      validateObject(options, 'options');
    }
    options = { __proto__: null, ...options, shell: false };
    options.execPath ||= process.execPath;
    validateArgumentNullCheck(options.execPath, 'options.execPath');

    // Prepare arguments for fork:
    execArgv = options.execArgv || process.execArgv;
    validateArgumentsNullCheck(execArgv, 'options.execArgv');

    if (execArgv === process.execArgv && process._eval != null) {
      const index = execArgv.lastIndexOf(process._eval);
      if (index > 0) {
        // Remove the -e switch to avoid fork bombing ourselves.
        execArgv = execArgv.slice();
        execArgv.splice(index - 1, 2);
      }
    }

    args = [...execArgv, modulePath, ...args];

    if (typeof options.stdio === 'string') {
      options.stdio = stdioStringToArray(options.stdio, 'ipc');
    } else if (!Array.isArray(options.stdio)) {
      // Use a separate fd=3 for the IPC channel. Inherit stdin, stdout,
      // and stderr from the parent if silent isn't set.
      options.stdio = stdioStringToArray(options.silent ? 'pipe' : 'inherit', 'ipc');
    } else if (!options.stdio.includes('ipc')) {
      throw new ERR_CHILD_PROCESS_IPC_REQUIRED('options.stdio');
    }

    return spawn(options.execPath, args, options);
  }

  function _forkChild(fd, serializationMode) {
    throw notBuilt('child_process._forkChild()');
  }

  function normalizeExecArgs(command, options, callback) {
    validateString(command, 'command');
    validateArgumentNullCheck(command, 'command');

    if (typeof options === 'function') {
      callback = options;
      options = undefined;
    }

    // Make a shallow copy so we don't clobber the user's options object.
    options = { __proto__: null, ...options };
    options.shell = typeof options.shell === 'string' ? options.shell : true;

    return {
      file: command,
      options: options,
      callback: callback,
    };
  }

  function exec(command, options, callback) {
    const opts = normalizeExecArgs(command, options, callback);
    return exports.execFile(opts.file,
                            opts.options,
                            opts.callback);
  }

  function customPromiseExecFunction(orig) {
    return Object.defineProperty(function(...args) {
      const { promise, resolve, reject } = Promise.withResolvers();

      promise.child = orig(...args, (err, stdout, stderr) => {
        if (err !== null) {
          err.stdout = stdout;
          err.stderr = stderr;
          reject(err);
        } else {
          resolve({ stdout, stderr });
        }
      });

      return promise;
    }, 'name', { __proto__: null, value: orig.name });
  }

  Object.defineProperty(exec, kCustomPromisify, {
    __proto__: null,
    enumerable: false,
    value: customPromiseExecFunction(exec),
  });

  function normalizeExecFileArgs(file, args, options, callback) {
    if (Array.isArray(args)) {
      args = args.slice();
    } else if (args != null && typeof args === 'object') {
      callback = options;
      options = args;
      args = null;
    } else if (typeof args === 'function') {
      callback = args;
      options = null;
      args = null;
    }

    args ??= [];

    if (typeof options === 'function') {
      callback = options;
    } else if (options != null) {
      validateObject(options, 'options');
    }

    options ??= kEmptyObject;

    if (callback != null) {
      validateFunction(callback, 'callback');
    }

    // Validate argv0, if present.
    if (options.argv0 != null) {
      validateString(options.argv0, 'options.argv0');
      validateArgumentNullCheck(options.argv0, 'options.argv0');
    }

    return { file, args, options, callback };
  }

  function execFile(file, args, options, callback) {
    ({ file, args, options, callback } = normalizeExecFileArgs(file, args, options, callback));

    options = {
      __proto__: null,
      encoding: 'utf8',
      timeout: 0,
      maxBuffer: MAX_BUFFER,
      killSignal: 'SIGTERM',
      cwd: null,
      env: null,
      shell: false,
      ...options,
    };

    // Validate the timeout, if present.
    validateTimeout(options.timeout);

    // Validate maxBuffer, if present.
    validateMaxBuffer(options.maxBuffer);

    options.killSignal = sanitizeKillSignal(options.killSignal);

    const child = spawn(file, args, {
      cwd: options.cwd,
      env: options.env,
      gid: options.gid,
      shell: options.shell,
      signal: options.signal,
      uid: options.uid,
      windowsHide: !!options.windowsHide,
      windowsVerbatimArguments: !!options.windowsVerbatimArguments,
    });

    let encoding;
    const _stdout = [];
    const _stderr = [];
    if (options.encoding !== 'buffer' && Buffer.isEncoding(options.encoding)) {
      encoding = options.encoding;
    } else {
      encoding = null;
    }
    let stdoutLen = 0;
    let stderrLen = 0;
    let killed = false;
    let exited = false;
    let timeoutId;

    let ex = null;

    let cmd = file;

    function exithandler(code, signal) {
      if (exited) return;
      exited = true;

      if (timeoutId) {
        clearTimeout(timeoutId);
        timeoutId = null;
      }

      if (!callback) return;

      // merge chunks
      let stdout;
      let stderr;
      if (encoding || child.stdout?.readableEncoding) {
        stdout = _stdout.join('');
      } else {
        stdout = Buffer.concat(_stdout);
      }
      if (encoding || child.stderr?.readableEncoding) {
        stderr = _stderr.join('');
      } else {
        stderr = Buffer.concat(_stderr);
      }

      if (!ex && code === 0 && signal === null) {
        callback(null, stdout, stderr);
        return;
      }

      if (args?.length)
        cmd += ` ${args.join(' ')}`;

      ex ||= genericNodeError(`Command failed: ${cmd}\n${stderr}`, {
        code: code < 0 ? n.errorName(code) : code,
        killed: child.killed || killed,
        signal: signal,
      });

      ex.cmd = cmd;
      callback(ex, stdout, stderr);
    }

    function errorhandler(e) {
      ex = e;

      if (child.stdout)
        child.stdout.destroy();

      if (child.stderr)
        child.stderr.destroy();

      exithandler();
    }

    function kill() {
      if (child.stdout)
        child.stdout.destroy();

      if (child.stderr)
        child.stderr.destroy();

      killed = true;
      try {
        child.kill(options.killSignal);
      } catch (e) {
        ex = e;
        exithandler();
      }
    }

    if (options.timeout > 0) {
      timeoutId = setTimeout(function delayedKill() {
        kill();
        timeoutId = null;
      }, options.timeout);
    }

    if (child.stdout) {
      if (encoding)
        child.stdout.setEncoding(encoding);

      child.stdout.on('data', function onChildStdout(chunk) {
        // Do not need to count the length
        if (options.maxBuffer === Infinity) {
          _stdout.push(chunk);
          return;
        }
        const encoding = child.stdout.readableEncoding;
        const length = encoding ?
          Buffer.byteLength(chunk, encoding) :
          chunk.length;
        stdoutLen += length;

        if (stdoutLen > options.maxBuffer) {
          const truncatedLen = options.maxBuffer - (stdoutLen - length);
          _stdout.push(chunk.slice(0, truncatedLen));

          ex = new ERR_CHILD_PROCESS_STDIO_MAXBUFFER('stdout');
          kill();
        } else {
          _stdout.push(chunk);
        }
      });
    }

    if (child.stderr) {
      if (encoding)
        child.stderr.setEncoding(encoding);

      child.stderr.on('data', function onChildStderr(chunk) {
        // Do not need to count the length
        if (options.maxBuffer === Infinity) {
          _stderr.push(chunk);
          return;
        }
        const encoding = child.stderr.readableEncoding;
        const length = encoding ?
          Buffer.byteLength(chunk, encoding) :
          chunk.length;
        stderrLen += length;

        if (stderrLen > options.maxBuffer) {
          const truncatedLen = options.maxBuffer - (stderrLen - length);
          _stderr.push(chunk.slice(0, truncatedLen));

          ex = new ERR_CHILD_PROCESS_STDIO_MAXBUFFER('stderr');
          kill();
        } else {
          _stderr.push(chunk);
        }
      });
    }

    child.addListener('close', exithandler);
    child.addListener('error', errorhandler);

    return child;
  }

  Object.defineProperty(execFile, kCustomPromisify, {
    __proto__: null,
    enumerable: false,
    value: customPromiseExecFunction(execFile),
  });

  function copyProcessEnvToEnv(env, name, optionEnv) {
    if (process.env[name] &&
        (!optionEnv ||
         !Object.prototype.hasOwnProperty.call(optionEnv, name))) {
      env[name] = process.env[name];
    }
  }

  let emittedDEP0190Already = false;
  function normalizeSpawnArguments(file, args, options) {
    validateString(file, 'file');
    validateArgumentNullCheck(file, 'file');

    if (file.length === 0)
      throw new ERR_INVALID_ARG_VALUE('file', file, 'cannot be empty');

    if (Array.isArray(args)) {
      args = args.slice();
    } else if (args == null) {
      args = [];
    } else if (typeof args !== 'object') {
      throw new ERR_INVALID_ARG_TYPE('args', 'object', args);
    } else {
      options = args;
      args = [];
    }

    validateArgumentsNullCheck(args, 'args');

    if (options === undefined)
      options = kEmptyObject;
    else
      validateObject(options, 'options');

    options = { __proto__: null, ...options };
    let cwd = options.cwd;

    // Validate the cwd, if present.
    if (cwd != null) {
      cwd = getValidatedPath(cwd, 'options.cwd');
    }

    // Validate detached, if present.
    if (options.detached != null) {
      validateBoolean(options.detached, 'options.detached');
    }

    // Validate the uid, if present.
    if (options.uid != null && !isInt32(options.uid)) {
      throw new ERR_INVALID_ARG_TYPE('options.uid', 'int32', options.uid);
    }

    // Validate the gid, if present.
    if (options.gid != null && !isInt32(options.gid)) {
      throw new ERR_INVALID_ARG_TYPE('options.gid', 'int32', options.gid);
    }

    // Validate the shell, if present.
    if (options.shell != null &&
        typeof options.shell !== 'boolean' &&
        typeof options.shell !== 'string') {
      throw new ERR_INVALID_ARG_TYPE('options.shell',
                                     ['boolean', 'string'], options.shell);
    }

    // Validate argv0, if present.
    if (options.argv0 != null) {
      validateString(options.argv0, 'options.argv0');
      validateArgumentNullCheck(options.argv0, 'options.argv0');
    }

    // Validate windowsHide, if present.
    if (options.windowsHide != null) {
      validateBoolean(options.windowsHide, 'options.windowsHide');
    }

    // Validate windowsVerbatimArguments, if present.
    let { windowsVerbatimArguments } = options;
    if (windowsVerbatimArguments != null) {
      validateBoolean(windowsVerbatimArguments,
                      'options.windowsVerbatimArguments');
    }

    if (options.shell) {
      validateArgumentNullCheck(options.shell, 'options.shell');
      if (args.length > 0 && !emittedDEP0190Already) {
        process.emitWarning(
          'Passing args to a child process with shell option true can lead to security ' +
          'vulnerabilities, as the arguments are not escaped, only concatenated.',
          'DeprecationWarning',
          'DEP0190');
        emittedDEP0190Already = true;
      }

      const command = args.length > 0 ? `${file} ${args.join(' ')}` : file;
      // Set the shell, switches, and commands.
      if (isWindows) {
        if (typeof options.shell === 'string')
          file = options.shell;
        else
          file = process.env.comspec || 'cmd.exe';
        // '/d /s /c' is used only for cmd.exe.
        if (/^(?:.*\\)?cmd(?:\.exe)?$/i.exec(file) !== null) {
          args = ['/d', '/s', '/c', `"${command}"`];
          windowsVerbatimArguments = true;
        } else {
          args = ['-c', command];
        }
      } else {
        if (typeof options.shell === 'string')
          file = options.shell;
        else
          file = '/bin/sh';
        args = ['-c', command];
      }
    }

    if (typeof options.argv0 === 'string') {
      args.unshift(options.argv0);
    } else {
      args.unshift(file);
    }

    // Shallow copy to guarantee changes won't impact process.env
    const env = options.env || { ...process.env };
    const envPairs = [];

    // process.env.NODE_V8_COVERAGE always propagates, making it possible to
    // collect coverage for programs that spawn with white-listed environment.
    copyProcessEnvToEnv(env, 'NODE_V8_COVERAGE', options.env);

    let envKeys = [];
    // Prototype values are intentionally included.
    for (const key in env) {
      envKeys.push(key);
    }

    if (isWindows) {
      // On Windows env keys are case insensitive. Filter out duplicates,
      // keeping only the first one (in lexicographic order)
      const sawKey = new Set();
      envKeys = envKeys.sort().filter(
        (key) => {
          const uppercaseKey = key.toUpperCase();
          if (sawKey.has(uppercaseKey)) {
            return false;
          }
          sawKey.add(uppercaseKey);
          return true;
        },
      );
    }

    for (const key of envKeys) {
      const value = env[key];
      if (value !== undefined) {
        validateArgumentNullCheck(key, `options.env['${key}']`);
        validateArgumentNullCheck(value, `options.env['${key}']`);
        envPairs.push(`${key}=${value}`);
      }
    }

    return {
      // Make a shallow copy so we don't clobber the user's options object.
      __proto__: null,
      ...options,
      args,
      cwd,
      detached: !!options.detached,
      envPairs,
      file,
      windowsHide: !!options.windowsHide,
      windowsVerbatimArguments: !!windowsVerbatimArguments,
    };
  }

  function isInt32(value) {
    return value === (value | 0);
  }

  function abortChildProcess(child, killSignal, reason) {
    if (!child)
      return;
    try {
      if (child.kill(killSignal)) {
        child.emit('error', new AbortError(undefined, { cause: reason }));
      }
    } catch (err) {
      child.emit('error', err);
    }
  }

  function spawn(file, args, options) {
    options = normalizeSpawnArguments(file, args, options);
    validateTimeout(options.timeout);
    validateAbortSignal(options.signal, 'options.signal');
    const killSignal = sanitizeKillSignal(options.killSignal);
    const child = new ChildProcess();

    child.spawn(options);

    if (options.timeout > 0) {
      let timeoutId = setTimeout(() => {
        if (timeoutId) {
          try {
            child.kill(killSignal);
          } catch (err) {
            child.emit('error', err);
          }
          timeoutId = null;
        }
      }, options.timeout);

      // 'close' always fires after 'exit', or after 'error' on a spawn failure.
      child.once('close', () => {
        if (timeoutId) {
          clearTimeout(timeoutId);
          timeoutId = null;
        }
      });
    }

    if (options.signal) {
      const signal = options.signal;
      if (signal.aborted) {
        process.nextTick(onAbortListener);
      } else {
        const disposable = EventEmitter.addAbortListener(signal, onAbortListener);
        child.once('exit', disposable[Symbol.dispose]);
      }

      function onAbortListener() {
        abortChildProcess(child, killSignal, options.signal.reason);
      }
    }

    return child;
  }

  function spawnSync(file, args, options) {
    options = {
      __proto__: null,
      maxBuffer: MAX_BUFFER,
      ...normalizeSpawnArguments(file, args, options),
    };

    // Validate the timeout, if present.
    validateTimeout(options.timeout);

    // Validate maxBuffer, if present.
    validateMaxBuffer(options.maxBuffer);

    // Validate and translate the kill signal, if present.
    options.killSignal = sanitizeKillSignal(options.killSignal);

    options.stdio = getValidStdio(options.stdio || 'pipe', true);

    if (options.input) {
      const stdin = options.stdio[0] = { ...options.stdio[0] };
      stdin.input = options.input;
    }

    // We may want to pass data in on any given fd, ensure it is a valid buffer
    for (let i = 0; i < options.stdio.length; i++) {
      const input = options.stdio[i]?.input;
      if (input != null) {
        const pipe = options.stdio[i] = { ...options.stdio[i] };
        if (isArrayBufferView(input)) {
          pipe.input = input;
        } else if (typeof input === 'string') {
          // (node's Buffer.from)
          if (typeof options.encoding === 'string' && options.encoding !== '' &&
              !Buffer.isEncoding(options.encoding)) {
            throw new ERR_UNKNOWN_ENCODING(options.encoding);
          }
          pipe.input = Buffer.from(input, options.encoding);
        } else {
          throw new ERR_INVALID_ARG_TYPE(`options.stdio[${i}]`,
                                         ['Buffer',
                                          'TypedArray',
                                          'DataView',
                                          'string'],
                                         input);
        }
      }
    }

    return runSync(options);
  }

  // lib/internal/child_process.js spawnSync
  function runSync(options) {
    const slots = slotsOf(options.stdio);
    const result = n.spawnSync({ __proto__: null, ...options, slots, input: options.stdio[0].input });

    if (result.output) {
      // (one for each stream: null for those that are no pipe)
      while (result.output.length < slots.length) result.output.push(null);
      if (options.encoding && options.encoding !== 'buffer') {
        for (let i = 0; i < result.output.length; i++) {
          if (!result.output[i])
            continue;
          result.output[i] = result.output[i].toString(options.encoding);
        }
      }
    }

    result.stdout = result.output?.[1];
    result.stderr = result.output?.[2];

    if (result.error) {
      result.error = errnoException(result.error, 'spawnSync ' + options.file);
      result.error.path = options.file;
      result.error.spawnargs = options.args.slice(1);
    }

    return result;
  }

  function checkExecSyncError(ret, args, cmd) {
    let err;
    if (ret.error) {
      err = ret.error;
      Object.assign(err, ret);
    } else if (ret.status !== 0) {
      let msg = 'Command failed: ';
      msg += cmd || args.join(' ');
      if (ret.stderr && ret.stderr.length > 0)
        msg += `\n${ret.stderr.toString()}`;
      err = genericNodeError(msg, ret);
    }
    return err;
  }

  function execFileSync(file, args, options) {
    ({ file, args, options } = normalizeExecFileArgs(file, args, options));

    const inheritStderr = !options.stdio;
    const ret = spawnSync(file, args, options);

    if (inheritStderr && ret.stderr)
      process.stderr.write(ret.stderr);

    const errArgs = [options.argv0 || file, ...args];
    const err = checkExecSyncError(ret, errArgs);

    if (err)
      throw err;

    return ret.stdout;
  }

  function execSync(command, options) {
    const opts = normalizeExecArgs(command, options, null);
    const inheritStderr = !opts.options.stdio;

    const ret = spawnSync(opts.file, opts.options);

    if (inheritStderr && ret.stderr)
      process.stderr.write(ret.stderr);

    const err = checkExecSyncError(ret, undefined, command);

    if (err)
      throw err;

    return ret.stdout;
  }

  function validateArgumentNullCheck(arg, propName) {
    if (typeof arg === 'string' && arg.includes('\u0000')) {
      throw new ERR_INVALID_ARG_VALUE(propName, arg, 'must be a string without null bytes');
    }
  }

  function validateArgumentsNullCheck(args, propName) {
    for (let i = 0; i < args.length; ++i) {
      validateArgumentNullCheck(args[i], `${propName}[${i}]`);
    }
  }

  function validateTimeout(timeout) {
    if (timeout != null && !(Number.isInteger(timeout) && timeout >= 0)) {
      throw new ERR_OUT_OF_RANGE('timeout', 'an unsigned integer', timeout);
    }
  }

  function validateMaxBuffer(maxBuffer) {
    if (maxBuffer != null && !(typeof maxBuffer === 'number' && maxBuffer >= 0)) {
      throw new ERR_OUT_OF_RANGE('options.maxBuffer',
                                 'a positive number',
                                 maxBuffer);
    }
  }

  function sanitizeKillSignal(killSignal) {
    if (typeof killSignal === 'string' || typeof killSignal === 'number') {
      return convertToValidSignal(killSignal);
    } else if (killSignal != null) {
      throw new ERR_INVALID_ARG_TYPE('options.killSignal',
                                     ['string', 'number'],
                                     killSignal);
    }
  }

  const exports = {
    _forkChild,
    ChildProcess,
    exec,
    execFile,
    execFileSync,
    execSync,
    fork,
    spawn,
    spawnSync,
  };

  return { exports, dispatch };
})
