// The `process` object of ep9_rt (lane L5 stage 3, design section 8: "Rust + events"). The
// host functions in `n` (node/process.rs) do the work; this file joins them to an EventEmitter
// and keeps node's rules for `exitCode` and `exit()`. Written for ep9; not a copy of node's code.
//
// The completion value is a function (EventEmitter, n) -> { process, hooks }. Rust keeps
// `process` in K.mods["node:process"] and `hooks` in K.hooks: the runtime calls hooks.fatal for an
// uncaught error, hooks.beforeExit when the loop is empty, and hooks.exit at the end of the run.
(function (EventEmitter, n) {
  'use strict';

  // node's rule for an exit code: undefined, null, a safe integer, or a string of one (M: node
  // 24.22.1 throws ERR_OUT_OF_RANGE for process.exitCode = 2 ** 53).
  function exitCodeOf(code) {
    if (code === undefined || code === null) return undefined;
    let v = code;
    if (typeof code === 'string' && code !== '' && Number.isInteger(+code)) v = +code;
    if (typeof v !== 'number') {
      throw new (n.errors().codes.ERR_INVALID_ARG_TYPE)('code', 'number', code);
    }
    if (!Number.isInteger(v)) {
      throw new (n.errors().codes.ERR_OUT_OF_RANGE)('code', 'an integer', v);
    }
    if (v < -Number.MAX_SAFE_INTEGER || v > Number.MAX_SAFE_INTEGER) {
      const range = '>= -9007199254740991 && <= 9007199254740991';
      throw new (n.errors().codes.ERR_OUT_OF_RANGE)('code', range, v);
    }
    return v;
  }

  const proto = Object.create(EventEmitter.prototype);
  Object.defineProperty(proto, 'constructor', {
    value: function process() {},
    writable: true,
    enumerable: false,
    configurable: true,
  });
  Object.defineProperty(proto, Symbol.toStringTag, {
    value: 'process',
    writable: false,
    enumerable: false,
    configurable: true,
  });
  const process = Object.create(proto);
  EventEmitter.call(process);

  process.title = 'node';
  process.version = n.version;
  process.versions = n.versions;
  process.arch = n.arch;
  process.platform = n.platform;
  process.release = { name: 'node' };
  process.argv = n.argv;
  process.execArgv = [];
  process.execPath = n.execPath;
  process.argv0 = 'node';
  process.pid = n.pid;
  process.env = n.env();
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

  process.cwd = function cwd() {
    return n.cwd();
  };
  process.nextTick = n.nextTick;
  process.hrtime = function hrtime(time) {
    const t = n.hrtimeNs();
    let sec = Math.floor(t / 1e9);
    let ns = t - sec * 1e9;
    if (time !== undefined) {
      if (!Array.isArray(time)) {
        throw new (n.errors().codes.ERR_INVALID_ARG_TYPE)('time', 'Array', time);
      }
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

  function stream(fd, write) {
    return {
      fd,
      isTTY: false,
      write(chunk, encoding, cb) {
        if (typeof encoding === 'function') cb = encoding;
        write(chunk);
        if (typeof cb === 'function') process.nextTick(cb);
        return true;
      },
    };
  }
  process.stdout = stream(1, n.writeOut);
  process.stderr = stream(2, n.writeErr);

  // node's warning path (lib/internal/process/warning.js, v24.22.1; map M4 W6 piece P2 EVT
  // needs it for the MaxListenersExceededWarning of an EventTarget): emitWarning makes the
  // warning object and emits 'warning' on the next tick; the default 'warning' listener
  // (onWarning, set below as node sets it at its bootstrap) writes it to stderr, with the
  // --trace-warnings hint once. Not here: --no-warnings, --disable-warning,
  // --redirect-warnings and the warning's stack frames (node captures them at emitWarning).
  // A bad argument throws node's ERR_INVALID_ARG_TYPE of lib/errors.js (n.errors(): the record
  // K.mods["ep9:errors"], made at the first bad argument), so the "Received" text is node's
  // determineSpecificType (undefined, 1n, -0, [Object: null prototype] {}).
  function validateString(value, name) {
    if (typeof value !== 'string') n.errors().validateString(value, name);
  }

  let traceWarningHelperShown = false;
  function onWarning(warning) {
    if (!(warning instanceof Error)) return;
    const isDeprecation = warning.name === 'DeprecationWarning';
    if (isDeprecation && process.noDeprecation) return;
    const trace = process.traceProcessWarnings || (isDeprecation && process.traceDeprecation);
    let msg = `(${process.release.name}:${process.pid}) `;
    if (warning.code) msg += `[${warning.code}] `;
    if (trace && warning.stack) {
      msg += `${warning.stack}`;
    } else {
      msg += typeof warning.toString === 'function' ? `${warning.toString()}` : Error.prototype.toString.call(warning);
    }
    if (typeof warning.detail === 'string') msg += `\n${warning.detail}`;
    if (!trace && !traceWarningHelperShown) {
      const flag = isDeprecation ? '--trace-deprecation' : '--trace-warnings';
      let argv0 = String(process.argv0 || 'node');
      argv0 = argv0.slice(argv0.lastIndexOf('/') + 1);
      if (argv0.endsWith('.exe')) argv0 = argv0.slice(0, -4);
      msg += `\n(Use \`${argv0} ${flag} ...\` to show where the warning was created)`;
      traceWarningHelperShown = true;
    }
    n.writeErr(`${msg}\n`);
  }

  process.emitWarning = function emitWarning(warning, type, code, ctor) {
    if (process.noDeprecation && type === 'DeprecationWarning') return;
    let detail;
    if (type !== null && typeof type === 'object' && !Array.isArray(type)) {
      ctor = type.ctor;
      code = type.code;
      if (typeof type.detail === 'string') detail = type.detail;
      type = type.type || 'Warning';
    } else if (typeof type === 'function') {
      ctor = type;
      code = undefined;
      type = 'Warning';
    }
    if (type !== undefined) validateString(type, 'type');
    if (typeof code === 'function') {
      ctor = code;
      code = undefined;
    } else if (code !== undefined) {
      validateString(code, 'code');
    }
    if (typeof warning === 'string') {
      warning = new Error(warning);
      warning.name = String(type || 'Warning');
      if (code !== undefined) warning.code = code;
      if (detail !== undefined) warning.detail = detail;
    } else if (!(warning instanceof Error)) {
      throw new (n.errors().codes.ERR_INVALID_ARG_TYPE)('warning', ['Error', 'string'], warning);
    }
    if (warning.name === 'DeprecationWarning') {
      if (process.noDeprecation) return;
      if (process.throwDeprecation) {
        // node: the throw waits, so the warnings before it are written first.
        return process.nextTick(() => {
          throw warning;
        });
      }
    }
    process.nextTick(() => process.emit('warning', warning));
  };
  process.on('warning', onWarning);

  process.exit = function exit(code) {
    // node sets exitCode when there is an argument: exit(undefined) and exit(null) clear it.
    if (arguments.length !== 0) process.exitCode = code;
    if (n.startExit()) process.emit('exit', n.getExitCode() ?? 0);
    n.reallyExit(n.getExitCode() ?? 0);
  };

  const functionText = Function.prototype.toString;
  const objectText = Object.prototype.toString;

  // The value of the data property `key` of `o` or of its prototypes; an accessor does not run.
  function dataOf(o, key) {
    for (; o !== null; o = Reflect.getPrototypeOf(o)) {
      const d = Reflect.getOwnPropertyDescriptor(o, key);
      if (d !== undefined) return d.value;
    }
    return undefined;
  }

  // V8's text of a value in a message: it calls no toString of the program.
  function plainText(v) {
    if (typeof v === 'function') return functionText.call(v);
    if (typeof v !== 'object' || v === null) return String(v);
    if (dataOf(v, 'toString') === objectText) {
      const c = dataOf(v, 'constructor');
      const name = typeof c === 'function' ? dataOf(c, 'name') : '';
      if (typeof name === 'string' && name !== '') return `#<${name}>`;
    }
    return objectText.call(v);
  }

  // node's error for a rejection whose reason has no stack of its own.
  class UnhandledPromiseRejection extends Error {
    code = 'ERR_UNHANDLED_REJECTION';
    constructor(reason) {
      super(
        'This error originated either by throwing inside of an async function without a catch ' +
          'block, or by rejecting a promise which was not handled with .catch(). The promise ' +
          `rejected with the reason "${plainText(reason)}".`,
      );
      this.name = 'UnhandledPromiseRejection';
    }
  }

  const hooks = {
    // A rejection that no handler took in the drain: undefined if an 'unhandledRejection'
    // listener took it, else { error }: the error for `fatal`.
    rejected(reason, promise) {
      if (process.emit('unhandledRejection', reason, promise)) return undefined;
      const own = typeof reason === 'object' && reason !== null && Object.hasOwn(reason, 'stack');
      return { error: own ? reason : new UnhandledPromiseRejection(reason) };
    },
    // An uncaught error (origin 'uncaughtException') or a rejection (origin
    // 'unhandledRejection'): true if an 'uncaughtException' listener took it. Else the 'exit'
    // event runs with code 1, as node's fatal path does before it prints the error. The
    // monitor runs first, so a monitor that removes the last listener leaves the error
    // uncaught (node 24: the result of emit('uncaughtException') decides).
    fatal(err, origin) {
      process.emit('uncaughtExceptionMonitor', err, origin);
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
  };

  return { process, hooks };
})
