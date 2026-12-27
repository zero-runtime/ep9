// Ported for ep9 from Node.js lib/internal/worker.js (class Worker, parseResourceLimits,
// makeResourceLimits), read from the sources of node v24.22.1 (the e2e reference node).
// MIT (THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no primordials and no internal modules; node's native Worker and its internal port
// are the host functions of node/worker.rs (`Link`): the events online, error and exit come through
// one loop handle; a worker writes to the stdout and stderr of the process itself, so the options
// stdin, stdout and stderr throw an error that names them, as SHARE_ENV does, and as each method
// that reads the heap or a profile of a worker; the file is one function expression.
//
// The completion value is a function (io, n) -> { Worker, event, exit, ... }. node/worker.rs calls it at
// the first load of node:worker_threads. io is the record of lib/worker_io.js; n holds:
//   open()                     [handle, thread id, stack in MiB]: a loop handle, no reference yet
//   start(handle, o, record, transferList)   clones the record and starts the thread; from then on
//                              the handle has a reference
//   abort(handle)              the constructor failed
//   stop(handle) ref(handle) unref(handle)
//   drain(port)                gives each message that waits to the listeners now
//   idle(handle)               [start of the loop, its idle time] in ms, both 0 before the start
//   elu(start, idle, util1, util2)   `performance.eventLoopUtilization` of these numbers
//   load(id) errors() process()
(function (io, n) {
  'use strict';

  const errors = n.errors();
  const {
    codes: {
      ERR_INVALID_ARG_TYPE,
      ERR_INVALID_ARG_VALUE,
    },
    kEmptyObject,
    makeNodeErrorWithCode,
    validateString,
  } = errors;
  const EventEmitter = n.load('node:events');
  const { MessageChannel, setupPortReferencing } = io;
  // The built-ins as they are when this file runs: a program can change them later.
  const { Array: { isArray }, Boolean, Error, Map, Math: { max }, Object: { keys }, Promise, String, Symbol } = globalThis;
  const ReflectApply = Reflect.apply;
  const StringPrototypeTrim = String.prototype.trim;
  const RegExpPrototypeExec = RegExp.prototype.exec;
  const {
    delete: MapPrototypeDelete,
    get: MapPrototypeGet,
    set: MapPrototypeSet,
  } = Map.prototype;

  const ERR_METHOD_NOT_IMPLEMENTED = makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED',
    (name) => `The ${name} method is not implemented`);
  const ERR_OPTION_NOT_IMPLEMENTED = makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED',
    (name) => `The option ${name} of \`new Worker()\` is not implemented`);
  const ERR_WORKER_INIT_FAILED = makeNodeErrorWithCode(Error, 'ERR_WORKER_INIT_FAILED',
    (reason) => `Worker initialization failure: ${reason}`);
  const ERR_WORKER_PATH = makeNodeErrorWithCode(TypeError, 'ERR_WORKER_PATH', (filename) =>
    'The worker script or module filename must be an absolute path or a ' +
    'relative path starting with \'./\' or \'../\'.' +
    (filename.startsWith('file://') ? ' Wrap file:// URLs with `new URL`.' : '') +
    (filename.startsWith('data:text/javascript') ? ' Wrap data: URLs with `new URL`.' : '') +
    ` Received "${filename}"`);
  const ERR_WORKER_UNSERIALIZABLE_ERROR = makeNodeErrorWithCode(Error,
    'ERR_WORKER_UNSERIALIZABLE_ERROR', () => 'Serializing an uncaught exception failed');

  const kHandle = Symbol('kHandle');
  const kPublicPort = Symbol('kPublicPort');
  const kDispose = Symbol('kDispose');
  const kOnExit = Symbol('kOnExit');
  const kOnMessage = Symbol('kOnMessage');
  const kIsOnline = Symbol('kIsOnline');

  const SHARE_ENV = Symbol.for('nodejs.worker_threads.SHARE_ENV');

  const environmentData = new Map();

  function setEnvironmentData(key, value) {
    if (value === undefined)
      ReflectApply(MapPrototypeDelete, environmentData, [key]);
    else
      ReflectApply(MapPrototypeSet, environmentData, [key, value]);
  }

  function getEnvironmentData(key) {
    return ReflectApply(MapPrototypeGet, environmentData, [key]);
  }

  function assignEnvironmentData(data) {
    if (data === undefined) return;
    data.forEach((value, key) => setEnvironmentData(key, value));
  }

  // The workers that have not ended: handle -> Worker.
  const live = new Map();
  let liveCount = 0;

  // lib/internal/url.js isURL.
  function isURL(self) {
    return Boolean(self?.href && self.protocol && self.auth === undefined && self.path === undefined);
  }

  function validateArray(value, name) {
    if (!isArray(value)) throw new ERR_INVALID_ARG_TYPE(name, 'Array', value);
  }

  // The enumerable own pairs of an environment object, as [key, value, key, value, ...].
  function pairsOf(env) {
    const names = keys(env);
    const pairs = [];
    for (let i = 0; i < names.length; i++) {
      pairs[2 * i] = names[i];
      pairs[2 * i + 1] = `${env[names[i]]}`;
    }
    return pairs;
  }

  // `list.map(String)`.
  function texts(list) {
    const out = [];
    for (let i = 0; i < list.length; i++) out[i] = String(list[i]);
    return out;
  }

  class Worker extends EventEmitter {
    constructor(filename, options = kEmptyObject) {
      super();
      if (options.execArgv)
        validateArray(options.execArgv, 'options.execArgv');

      let argv;
      if (options.argv) {
        validateArray(options.argv, 'options.argv');
        argv = texts(options.argv);
      }

      let doEval;
      if (options.eval) {
        if (typeof filename !== 'string') {
          throw new ERR_INVALID_ARG_VALUE(
            'options.eval',
            options.eval,
            'must be false when \'filename\' is not a string',
          );
        }
        doEval = 'classic';
      } else if (isURL(filename) && filename.protocol === 'data:') {
        doEval = 'data-url';
        filename = `${filename}`;
      } else {
        doEval = 'file';
        const path = n.load('node:path');
        if (isURL(filename)) {
          filename = n.load('node:url').fileURLToPath(filename);
        } else if (typeof filename !== 'string') {
          throw new ERR_INVALID_ARG_TYPE('filename', ['string', 'URL'], filename);
        } else if (path.isAbsolute(filename) || ReflectApply(RegExpPrototypeExec, /^\.\.?[\\/]/, [filename]) !== null) {
          filename = path.resolve(filename);
        } else {
          throw new ERR_WORKER_PATH(filename);
        }
      }

      const process = n.process();
      let env;
      if (typeof options.env === 'object' && options.env !== null) {
        env = pairsOf(options.env);
      } else if (options.env == null) {
        env = pairsOf(process.env);
      } else if (options.env !== SHARE_ENV) {
        throw new ERR_INVALID_ARG_TYPE(
          'options.env',
          ['object', 'undefined', 'null', 'worker_threads.SHARE_ENV'],
          options.env);
      }

      let name = 'WorkerThread';
      if (options.name) {
        validateString(options.name, 'options.name');
        name = ReflectApply(StringPrototypeTrim, options.name, []);
      }

      if (options.env === SHARE_ENV) throw new ERR_OPTION_NOT_IMPLEMENTED('env: SHARE_ENV');
      if (options.stdin) throw new ERR_OPTION_NOT_IMPLEMENTED('stdin');
      if (options.stdout) throw new ERR_OPTION_NOT_IMPLEMENTED('stdout');
      if (options.stderr) throw new ERR_OPTION_NOT_IMPLEMENTED('stderr');
      // (the files of a worker close with it, as with node's default)
      if (!(options.trackUnmanagedFds ?? true)) throw new ERR_OPTION_NOT_IMPLEMENTED('trackUnmanagedFds: false');

      const execArgv = texts(options.execArgv || process.execArgv);
      const limits = parseResourceLimits(options.resourceLimits);

      // (the handle before the ports: POLL looks at it first, so 'online' comes before a message)
      const { 0: id, 1: threadId, 2: stack } = n.open();
      if (!(limits[3] > 0)) limits[3] = stack;
      this[kHandle] = { id, threadId, threadName: name, limits };
      const {
        port1: publicPortToParent,
        port2: publicPortToWorker,
      } = new MessageChannel();
      try {
        this[kPublicPort] = publicPortToParent;
        publicPortToParent.on('message', (message) => {
          this.emit('message', message);
        });
        publicPortToParent.on('messageerror', (message) => {
          this.emit('messageerror', message);
        });
        setupPortReferencing(publicPortToParent, this, 'message');
        this[kIsOnline] = false;
        this.performance = {
          eventLoopUtilization: eventLoopUtilization.bind(this),
        };
        ReflectApply(MapPrototypeSet, live, [id, this]);
        liveCount++;

        const transferList = [publicPortToWorker];
        const given = options.transferList;
        if (given) {
          for (let i = 0; i < given.length; i++) transferList[i + 1] = given[i];
        }
        const failed = n.start(id, {
          __proto__: null,
          kind: doEval,
          entry: filename,
          name,
          argv: argv ?? [],
          execArgv,
          env,
          limits,
        }, {
          publicPort: publicPortToWorker,
          workerData: options.workerData,
          environmentData,
        }, transferList);
        if (failed !== undefined) throw new ERR_WORKER_INIT_FAILED(failed);
      } catch (err) {
        if (ReflectApply(MapPrototypeDelete, live, [id])) liveCount--;
        n.abort(id);
        this[kHandle] = null;
        this[kPublicPort] = null;
        publicPortToParent.close();
        publicPortToWorker.close();
        throw err;
      }

      process.nextTick(() => process.emit('worker', this));
    }

    [kOnExit](code, events, customErr) {
      const publicPort = this[kPublicPort];
      n.drain(publicPort);
      for (let i = 0; i < events.length; i += 2) dispatch(this, events[i], events[i + 1]);
      this.removeAllListeners('message');
      this.removeAllListeners('messageerrors');
      publicPort.unref();
      this[kDispose]();
      if (customErr !== undefined) this.emit('error', new ERR_WORKER_INIT_FAILED(customErr));
      this.emit('exit', code);
      this.removeAllListeners();
    }

    [kOnMessage](type, data) {
      switch (type) {
        case 'online':
          this[kIsOnline] = true;
          return this.emit('online');
        case 'error':
          return this.emit('error', n.load('ep9:error_serdes').deserializeError(data));
        default:
          return this.emit('error', new ERR_WORKER_UNSERIALIZABLE_ERROR());
      }
    }

    [kDispose]() {
      this[kHandle] = null;
      this[kPublicPort] = null;
    }

    postMessage(...args) {
      if (this[kPublicPort] === null) return;

      ReflectApply(this[kPublicPort].postMessage, this[kPublicPort], args);
    }

    terminate(callback) {
      this.ref();

      if (typeof callback === 'function') {
        n.process().emitWarning(
          'Passing a callback to worker.terminate() is deprecated. ' +
          'It returns a Promise instead.',
          'DeprecationWarning', 'DEP0132');
        if (this[kHandle] === null) return Promise.resolve();
        this.once('exit', (exitCode) => callback(null, exitCode));
      }

      if (this[kHandle] === null) return Promise.resolve();

      n.stop(this[kHandle].id);

      // Do not use events.once() here, because the 'exit' event will always be
      // emitted regardless of any errors, and the point is to only resolve
      // once the thread has actually stopped.
      return new Promise((resolve) => {
        this.once('exit', resolve);
      });
    }

    async [Symbol.asyncDispose]() {
      await this.terminate();
    }

    ref() {
      if (this[kHandle] === null) return;

      n.ref(this[kHandle].id);
      this[kPublicPort].ref();
    }

    unref() {
      if (this[kHandle] === null) return;

      n.unref(this[kHandle].id);
      this[kPublicPort].unref();
    }

    get threadId() {
      if (this[kHandle] === null) return -1;

      return this[kHandle].threadId;
    }

    get threadName() {
      if (this[kHandle] === null) return null;

      return this[kHandle].threadName;
    }

    // (null, as in node without the option)
    get stdin() {
      return null;
    }

    get stdout() {
      throw new ERR_METHOD_NOT_IMPLEMENTED('worker.stdout');
    }

    get stderr() {
      throw new ERR_METHOD_NOT_IMPLEMENTED('worker.stderr');
    }

    get resourceLimits() {
      if (this[kHandle] === null) return {};

      return makeResourceLimits(this[kHandle].limits);
    }

    getHeapSnapshot(options) {
      throw new ERR_METHOD_NOT_IMPLEMENTED('worker.getHeapSnapshot()');
    }

    getHeapStatistics() {
      throw new ERR_METHOD_NOT_IMPLEMENTED('worker.getHeapStatistics()');
    }

    cpuUsage(prev) {
      throw new ERR_METHOD_NOT_IMPLEMENTED('worker.cpuUsage()');
    }

    startCpuProfile() {
      throw new ERR_METHOD_NOT_IMPLEMENTED('worker.startCpuProfile()');
    }

    startHeapProfile() {
      throw new ERR_METHOD_NOT_IMPLEMENTED('worker.startHeapProfile()');
    }
  }

  // [young generation, old generation, code range, stack] in MiB. ep9 has no limit for the first 3
  // (-1: not given); the stack of the thread gets the 4th.
  function parseResourceLimits(obj) {
    const ret = [-1, -1, -1, -1];
    if (typeof obj !== 'object' || obj === null) return ret;

    if (typeof obj.maxOldGenerationSizeMb === 'number')
      ret[1] = max(obj.maxOldGenerationSizeMb, 2);
    if (typeof obj.maxYoungGenerationSizeMb === 'number')
      ret[0] = obj.maxYoungGenerationSizeMb;
    if (typeof obj.codeRangeSizeMb === 'number')
      ret[2] = obj.codeRangeSizeMb;
    if (typeof obj.stackSizeMb === 'number')
      ret[3] = obj.stackSizeMb;
    return ret;
  }

  function makeResourceLimits(limits) {
    return {
      maxYoungGenerationSizeMb: limits[0],
      maxOldGenerationSizeMb: limits[1],
      codeRangeSizeMb: limits[2],
      stackSizeMb: limits[3],
    };
  }

  function eventLoopUtilization(util1, util2) {
    if (!this[kIsOnline] || !this[kHandle]) {
      return { idle: 0, active: 0, utilization: 0 };
    }
    const { 0: start, 1: idle } = n.idle(this[kHandle].id);
    return n.elu(start, idle, util1, util2);
  }

  // node's internal port: a listener that throws does it in a tick (lib/internal/event_target.js).
  function dispatch(worker, type, data) {
    try {
      worker[kOnMessage](type, data);
    } catch (err) {
      n.process().nextTick(() => { throw err; });
    }
  }

  return {
    __proto__: null,
    Worker,
    makeResourceLimits,
    setEnvironmentData,
    getEnvironmentData,
    assignEnvironmentData,
    hasWorkers: () => liveCount > 0,
    // An event of the worker `id` that has not ended.
    event(id, type, data) {
      const worker = ReflectApply(MapPrototypeGet, live, [id]);
      if (worker !== undefined) dispatch(worker, type, data);
    },
    // The messages of the worker `id` that wait.
    drain(id) {
      const worker = ReflectApply(MapPrototypeGet, live, [id]);
      if (worker !== undefined) n.drain(worker[kPublicPort]);
    },
    // The end of the worker `id`: `events` are the ones that nobody saw yet, `customErr` says why the
    // thread could not make its runtime.
    exit(id, code, events, customErr) {
      const worker = ReflectApply(MapPrototypeGet, live, [id]);
      if (worker === undefined) return;
      ReflectApply(MapPrototypeDelete, live, [id]);
      liveCount--;
      worker[kOnExit](code, events, customErr);
    },
  };
})
