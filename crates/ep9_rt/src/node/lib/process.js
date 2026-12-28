// The `process` object of ep9_rt (lane L5 stage 3, design section 8: "Rust + events"). The
// host functions in `n` (node/process.rs, node/sys.rs) do the work; this file joins them to an
// EventEmitter and keeps node's rules. Written for ep9; the parts that say so are ports of node's
// (v24.22.1; MIT, see THIRD-PARTY-LICENSE). What few programs use is in lib/process_more.js, and the
// streams are in lib/tty.js: a program that does not use them does not load them.
//
// The completion value is a function (EventEmitter, n) -> { process, hooks }. Rust keeps
// `process` in K.mods["node:process"] and `hooks` in K.hooks: the runtime calls hooks.fatal for an
// uncaught error, hooks.beforeExit when the loop is empty, and hooks.exit at the end of the run.
(function (EventEmitter, n) {
  'use strict';

  // node's rule for an exit code: undefined, null, a safe integer, or a string of one.
  function exitCodeOf(code) {
    if (code === undefined || code === null) return undefined;
    return Number.isSafeInteger(code) ? code : more().exitCodeOf(code);
  }

  const { emit } = EventEmitter.prototype;
  const proto = Object.create(EventEmitter.prototype);
  const Process = function process() {};
  Process.prototype = proto;
  Object.defineProperty(proto, 'constructor', {
    value: Process,
    writable: true,
    enumerable: false,
    configurable: true,
  });
  const fixed = (value, configurable = true) => ({ __proto__: null, value, writable: false, enumerable: true, configurable });
  const process = Object.create(proto, {
    [Symbol.toStringTag]: { __proto__: null, value: 'process', writable: true, enumerable: false, configurable: false },
    version: fixed(n.version),
    versions: fixed(n.versions),
    arch: fixed(n.arch),
    platform: fixed(n.platform),
    pid: fixed(n.pid),
    argv0: fixed('node', false),
    _preload_modules: fixed([]),
  });
  EventEmitter.call(process);

  const more = () => n.load('ep9:process_more');
  let stdioRecord;
  const stdioOf = () => (stdioRecord ??= n.load('ep9:stdio'));
  const isWindows = n.platform === 'win32';

  lazyValue('release', () => more().release);
  process.argv = n.argv;
  process.execArgv = [];
  process.execPath = n.execPath;
  // The keys and their kinds are those of node 24; the values say what ep9 has. A program that finds
  // `inspector` or `tls` true asks for node:inspector or node:tls next.
  Object.defineProperty(process, 'features', {
    enumerable: true,
    value: {
      inspector: false,
      debug: false,
      uv: true,
      ipv6: true,
      tls_alpn: false,
      tls_sni: false,
      tls_ocsp: false,
      tls: false,
      openssl_is_boringssl: false,
      get cached_builtins() {
        return true;
      },
      get require_module() {
        return true;
      },
      get quic() {
        return false;
      },
      get typescript() {
        return 'transform';
      },
    },
  });
  process.debugPort = 9229;
  process.domain = null;
  // (process.env has FORCE_COLOR: the console asks for it at each write)
  let forced = false;
  const envProxy = makeEnv(n.env());
  forced = envProxy.FORCE_COLOR !== undefined;
  process.env = envProxy;

  // An own data property that is made at its first read.
  function lazyValue(name, make) {
    Object.defineProperty(process, name, {
      __proto__: null,
      enumerable: true,
      configurable: true,
      get() {
        const value = make();
        Object.defineProperty(process, name, { __proto__: null, value, writable: false, enumerable: true, configurable: true });
        return value;
      },
    });
  }

  function accessor(name, get, set) {
    Object.defineProperty(process, name, { __proto__: null, get, set, enumerable: true, configurable: true });
  }

  // node's rules for process.env (src/node_env_var.cc): a value is a string, a property is always
  // writable, enumerable and configurable; on Windows a name has no case. The object behind it is a copy
  // of the environment at the first read of `process`: nothing but process.env changes it. (A child
  // process gets process.env, not the environment of the system.)
  function makeEnv(env) {
    // node hands a C string to the system: it ends at the first NUL, and an empty name is an error that
    // node drops.
    const cut = (s) => (s.includes('\0') ? s.slice(0, s.indexOf('\0')) : s);

    // Windows: the name in capitals -> the name as it was set first.
    const names = new Map();
    let missing;
    if (isWindows) for (const key of Object.keys(env)) names.set(key.toUpperCase(), key);
    const nameOf = (key) => (typeof key === 'string' ? names.get(key.toUpperCase()) ?? key : key);

    function set(key, value) {
      key = cut(`${key}`);
      value = cut(`${value}`);
      if (key === '' || key.includes('=')) return true;
      if (isWindows) {
        key = nameOf(key);
        names.set(key.toUpperCase(), key);
        missing = undefined;
      }
      env[key] = value;
      if (key === 'TZ') n.setTimeZone(value);
      if (key.length === 11) forced = proxy.FORCE_COLOR !== undefined;
      return true;
    }

    const traps = {
      __proto__: null,
      set(target, key, value, receiver) {
        // (an object that inherits from process.env gets a property of its own)
        if (receiver !== proxy) return Reflect.set(target, nameOf(key), value, receiver);
        return set(key, value);
      },
      defineProperty(target, key, d) {
        if (!('value' in d) || !d.writable || !d.enumerable || !d.configurable) more().badEnv(d);
        return set(key, d.value);
      },
      deleteProperty(target, key) {
        key = nameOf(key);
        delete target[key];
        if (isWindows && typeof key === 'string') names.delete(key.toUpperCase());
        if (key === 'TZ') n.setTimeZone(undefined);
        if (key.length === 11) forced = proxy.FORCE_COLOR !== undefined;
        return true;
      },
      preventExtensions() {
        throw new TypeError('Cannot freeze');
      },
    };
    if (isWindows) {
      // (a name that is there as it is written needs no capitals; nor does the last one that was not there)
      traps.get = (target, key, receiver) => {
        const value = target[key];
        if (typeof value === 'string' || (value === undefined && key === missing)) return value;
        const name = nameOf(key);
        if (value === undefined && name === key) missing = key;
        return Reflect.get(target, name, receiver);
      };
      traps.has = (target, key) => nameOf(key) in target;
      traps.getOwnPropertyDescriptor = (target, key) =>
        Reflect.getOwnPropertyDescriptor(target, key) ?? Reflect.getOwnPropertyDescriptor(target, nameOf(key));
    }
    const proxy = new Proxy(env, traps);
    n.keepEnv(proxy, env);
    return proxy;
  }

  accessor('title', n.title, function(value) {
    n.setTitle(`${value}`);
  });
  accessor('ppid', n.ppid, function() {});
  accessor('_exiting', n.exiting, n.setExiting);
  // (node sets it when a CommonJS file is the entry)
  let main;
  accessor('mainModule', () => main ?? n.mainModule(), (value) => {
    main = value;
  });

  Object.defineProperty(process, 'exitCode', {
    enumerable: true,
    configurable: false,
    get() {
      return n.getExitCode();
    },
    set(v) {
      n.setExitCode(exitCodeOf(v));
    },
  });

  process.cwd = function wrappedCwd() {
    return n.cwd();
  };
  process.nextTick = n.nextTick;
  process.loadEnvFile = n.loadEnvFile;
  process.hrtime = function hrtime(time) {
    const t = n.hrtimeNs();
    let sec = Math.floor(t / 1e9);
    let ns = t - sec * 1e9;
    if (time !== undefined) {
      if (!Array.isArray(time) || time.length !== 2) more().badTime(time);
      sec -= time[0];
      ns -= time[1];
      if (ns < 0) {
        sec -= 1;
        ns += 1e9;
      }
    }
    return [sec, ns];
  };
  process.hrtime.bigint = function bigint() {
    return n.hrtimeBigint();
  };
  process.uptime = function uptime() {
    return n.hrtimeNs() / 1e9;
  };

  // process.stdin, process.stdout, process.stderr: lib/tty.js makes each at its first read.
  const streams = [undefined, undefined, undefined];
  // (of lib/stream.js: what says that a stream is quiet)
  let kState;
  let kFastFile;
  let kFastMask;
  let kFastReady;
  let write;
  function streamOf(fd) {
    if (streams[fd] === undefined) {
      const stdio = stdioOf();
      ({ kState, kFastFile, kFastMask, kFastReady, write } = n.load('ep9:fast_writes'));
      streams[fd] = fd === 0 ? stdio.makeInput() : stdio.makeOutput(fd);
      if (fd !== 0 && others[fd] === undefined) quiet[fd] = quietRecord(streams[fd]);
    }
    return streams[fd];
  }
  function getStdout() {
    return streamOf(1);
  }
  function getStdin() {
    return streamOf(0);
  }
  function getStderr() {
    return streamOf(2);
  }
  accessor('stdout', getStdout);
  accessor('stdin', getStdin);
  accessor('stderr', getStderr);

  // Signals (node's lib/internal/process/signal.js): the first listener of a signal starts a watch
  // (node/signals.rs), and the end of the last one gives the default action back. No watch keeps the loop
  // alive.
  let signals;
  // The name of a signal -> { id, run }.
  const watches = new Map();
  const signalNumber = (type) =>
    (typeof type === 'string' && type.startsWith('SIG') ? (signals ??= n.signals())[type] : undefined);

  function startListeningIfSignal(type) {
    const number = signalNumber(type);
    if (number === undefined || watches.has(type)) return;
    // (0: this is a worker, which gets no signal)
    const id = n.watchSignal(number);
    if (id < 0) throw new (n.load('ep9:uv').ErrnoException)(id, 'uv_signal_start');
    watches.set(type, { id, run: process.emit.bind(process, type, type, number) });
  }

  function stopListeningIfSignal(type) {
    const watch = watches.get(type);
    if (watch !== undefined && process.listenerCount(type) === 0) {
      n.unwatchSignal(watch.id);
      watches.delete(type);
    }
  }

  process._kill = n.kill;
  process.abort = n.abort;
  process.dlopen = n.dlopen;
  process.getBuiltinModule = function getBuiltinModule(id) {
    validateString(id, 'id');
    return n.builtin(id);
  };
  process.setUncaughtExceptionCaptureCallback = function setUncaughtExceptionCaptureCallback(fn) {
    captureFn = more().captureCallback(fn, captureFn);
  };
  process.hasUncaughtExceptionCaptureCallback = function hasUncaughtExceptionCaptureCallback() {
    return captureFn !== null;
  };

  // The functions of lib/process_more.js, by the count of their parameters: it loads at the first call of one
  // of them. (A function for each in this file makes every first use of `process` slower. And no
  // `{ [name]() {} }` here: an empty object takes 64 first names, then new kinds of objects are slow ones.)
  const forward = [
    (key) => () => more()[key](),
    (key) => (a) => more()[key](a),
    (key) => (a, b) => more()[key](a, b),
  ];
  const named = (length, key, value) => Object.defineProperty(forward[length](key), 'name', { value });
  function put(length, names) {
    for (const name of names) process[name] = named(length, name, name);
  }
  put(0, ['memoryUsage', 'resourceUsage', 'constrainedMemory', 'availableMemory', 'getActiveResourcesInfo',
    '_getActiveHandles', '_getActiveRequests', 'openStdin', 'execve']);
  put(1, ['cpuUsage', 'threadCpuUsage', 'setSourceMapsEnabled', 'ref', 'unref', 'binding']);
  put(2, ['kill']);
  if (!isWindows) {
    put(0, ['getuid', 'geteuid', 'getgid', 'getegid', 'getgroups']);
    put(1, ['setuid', 'seteuid', 'setgid', 'setegid', 'setgroups']);
    put(2, ['initgroups']);
  }
  process.chdir = named(1, 'chdir', 'wrappedChdir');
  process.umask = named(1, 'umask', 'wrappedUmask');
  process.memoryUsage.rss = named(0, 'rss', 'rss');
  process._rawDebug = function _rawDebug(...args) {
    more().rawDebug(args);
  };

  let captureFn = null;
  let finalization;
  accessor('finalization', () => (finalization ??= more().createFinalization()), (value) => {
    finalization = value;
  });
  accessor('report', () => more().report);
  accessor('sourceMapsEnabled', () => false);
  let flags;
  accessor('allowedNodeEnvironmentFlags', () => (flags ??= more().allowedFlags()), (value) => {
    flags = value;
  });
  lazyValue('config', () => more().config());

  // node's warning path (map M4 W6 piece P2 EVT needs it for the MaxListenersExceededWarning of an
  // EventTarget): emitWarning makes the warning object and emits 'warning' on the next tick; the default
  // 'warning' listener, set below as node sets it at its bootstrap, writes it to stderr.
  function validateString(value, name) {
    if (typeof value !== 'string') n.errors().validateString(value, name);
  }

  process.emitWarning = function emitWarning(warning, type, code, ctor) {
    more().emitWarning(warning, type, code, ctor);
  };
  process.on('newListener', startListeningIfSignal);
  process.on('removeListener', stopListeningIfSignal);
  process.on('warning', (warning) => more().onWarning(warning));

  // (a program may put its own functions into process.emit and process.reallyExit)
  process.reallyExit = n.reallyExit;
  process.exit = function exit(code) {
    // node sets exitCode when there is an argument: exit(undefined) and exit(null) clear it.
    if (arguments.length !== 0) process.exitCode = code;
    if (!process._exiting) {
      process._exiting = true;
      process.emit('exit', process.exitCode || 0);
    }
    process.reallyExit(process.exitCode || 0);
  };

  const hooks = {
    // A rejection that no handler took in the drain: undefined if an 'unhandledRejection'
    // listener took it, else { error }: the error for `fatal`.
    rejected(reason, promise) {
      if (process.emit('unhandledRejection', reason, promise)) return undefined;
      const own = typeof reason === 'object' && reason !== null && Object.hasOwn(reason, 'stack');
      return { error: own ? reason : new (more().UnhandledPromiseRejection)(reason) };
    },
    // An uncaught error (origin 'uncaughtException') or a rejection (origin
    // 'unhandledRejection'): true if an 'uncaughtException' listener took it. Else the 'exit'
    // event runs with code 1, as node's fatal path does before it prints the error. The
    // monitor runs first, so a monitor that removes the last listener leaves the error
    // uncaught (node 24: the result of emit('uncaughtException') decides).
    fatal(err, origin) {
      process.emit('uncaughtExceptionMonitor', err, origin);
      if (captureFn !== null) {
        captureFn(err);
        return true;
      }
      if (process.emit('uncaughtException', err, origin)) return true;
      try {
        if (n.startExit()) {
          n.setExitCode(1);
          process.emit('exit', 1);
        }
      } catch {
        // node drops an error of an 'exit' listener here.
      }
      return false;
    },
    beforeExit(code) {
      process.emit('beforeExit', code);
    },
    exit(code) {
      if (n.startExit()) process.emit('exit', code);
    },
    // A signal came for the watch `id` (it may have ended since).
    signal(id) {
      for (const watch of watches.values()) {
        if (watch.id === id) return watch.run();
      }
    },
    // An event of a stream (node/stdio.rs).
    stream(id, kind, value, data) {
      stdioOf().event(id, kind, value, data);
    },
    // A text of the console that goes through the stream.
    console(fd, text) {
      stdioOf().consoleWrite(consoleStream(fd), text);
    },
    // The end of the process: the texts that wait in the streams go to their files (node drops them).
    handOver() {
      for (const fd of [1, 2]) if (streams[fd] !== undefined) stdioOf().handOver(streams[fd]);
    },
    // console.clear()
    clear() {
      more().clear(consoleStream(1));
    },
  };

  // ---- the console (node/stdio.rs) -----------------------------------------------------------------

  // The streams that the program had put into `process` when the console wrote for the first time: node
  // reads process.stdout then (the getter Console._stdout), and keeps it.
  const others = [undefined, undefined, undefined];
  const bound = [false, false, false];
  // What consoleState looks at, once the stream of the runtime is made: it, its state and its own _write.
  const quiet = [undefined, undefined, undefined];
  const quietRecord = (s) => ({ s, w: s._writableState, own: s._writableState[kFastFile]?.own });
  const consoleStream = (fd) => (others[fd] === undefined ? streamOf(fd) : others[fd].stream);

  function bind(fd) {
    const name = fd === 2 ? 'stderr' : 'stdout';
    const get = Object.getOwnPropertyDescriptor(process, name)?.get;
    // (a program that has changed Writable.prototype.write sees each text)
    if (get !== (fd === 2 ? getStderr : getStdout) || n.loaded('ep9:fast_writes')?.changed()) {
      others[fd] = { stream: process[name] };
      quiet[fd] = undefined;
    }
    // (a getter that throws is asked again at the next write)
    bound[fd] = true;
  }

  // How the console writes to `fd` now. + 1: nobody can see a difference between a direct write to the file
  // and one through the stream. + 2: values have colors (node's shouldColorize). `known` + 1: it has the
  // stream of the runtime since its first write; + 2: the file is a terminal.
  function consoleState(fd, known) {
    if ((known & 1) === 0 && !bound[fd]) bind(fd);
    let bits = 0;
    let s;
    let tty;
    const q = quiet[fd];
    if (q !== undefined) {
      s = q.s;
      if ((q.w[kState] & kFastMask) === kFastReady && s.write === write && s._write === q.own && s.emit === emit) {
        const e = s._events;
        if (s._eventsCount === 0 || (e.error === undefined && e.drain === undefined && e.close === undefined)) bits = 1;
      }
      tty = s.isTTY;
    } else if (others[fd] !== undefined) {
      s = others[fd].stream;
      tty = s?.isTTY;
    } else {
      bits = 1;
      tty = (known & 2) !== 0;
    }
    const { env } = process;
    if (env === envProxy ? forced : env.FORCE_COLOR !== undefined) {
      if (n.load('ep9:colors').getColorDepth() > 2) bits += 2;
    } else if (tty) {
      if (s === undefined) s = n.load('ep9:colors');
      if (typeof s.getColorDepth !== 'function' || s.getColorDepth() > 2) bits += 2;
    }
    return bits;
  }

  return { process, hooks, consoleState };
})
