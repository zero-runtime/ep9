// The `process` object of ep9_rt (lane L5 stage 3, design section 8: "Rust + events"). The
// host functions in `n` (node/process.rs) do the work; this file joins them to an EventEmitter
// and keeps node's rules for `exitCode` and `exit()`. Written for ep9; not a copy of node's code.
//
// The completion value is a function (EventEmitter, n) -> { process, hooks }. Rust keeps
// `process` in K.mods["node:process"] and `hooks` in K.hooks: the runtime calls hooks.fatal for an
// uncaught error, hooks.beforeExit when the loop is empty, and hooks.exit at the end of the run.
(function (EventEmitter, n) {
  'use strict';

  function typeText(v) {
    if (v === null) return 'null';
    if (typeof v === 'function') return `function ${v.name}`;
    if (typeof v === 'object') return `an instance of ${v.constructor && v.constructor.name ? v.constructor.name : 'Object'}`;
    return `type ${typeof v} (${typeof v === 'string' ? `'${v}'` : String(v)})`;
  }

  // node's text for an integer above 2^32 in size in an ERR_OUT_OF_RANGE message: groups of 3
  // characters come off the right end while 4 or more characters (not counting a '-') are
  // left, and '_' joins them, also in an exponent form (M: node 24.22.1 shows 2 ** 53 as
  // 9_007_199_254_740_992 and 1e300 as 1e+_300).
  function grouped(text) {
    const sign = text.startsWith('-') ? 1 : 0;
    const groups = [];
    let end = text.length;
    while (end - sign >= 4) {
      groups.unshift(text.slice(end - 3, end));
      end -= 3;
    }
    groups.unshift(text.slice(0, end));
    return groups.join('_');
  }

  // node's rule for an exit code: undefined, null, a safe integer, or a string of one (M: node
  // 24.22.1 throws ERR_OUT_OF_RANGE for process.exitCode = 2 ** 53).
  function exitCodeOf(code) {
    if (code === undefined || code === null) return undefined;
    let v = code;
    if (typeof code === 'string' && code !== '' && Number.isInteger(+code)) v = +code;
    if (typeof v !== 'number') {
      const e = new TypeError(`The "code" argument must be of type number. Received ${typeText(code)}`);
      e.code = 'ERR_INVALID_ARG_TYPE';
      throw e;
    }
    if (!Number.isInteger(v)) {
      const e = new RangeError(`The value of "code" is out of range. It must be an integer. Received ${String(v)}`);
      e.code = 'ERR_OUT_OF_RANGE';
      throw e;
    }
    if (v < -Number.MAX_SAFE_INTEGER || v > Number.MAX_SAFE_INTEGER) {
      const e = new RangeError(
        'The value of "code" is out of range. It must be >= -9007199254740991 && ' +
          `<= 9007199254740991. Received ${grouped(String(v))}`,
      );
      e.code = 'ERR_OUT_OF_RANGE';
      throw e;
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
        const e = new TypeError(`The "time" argument must be an instance of Array. Received ${typeText(time)}`);
        e.code = 'ERR_INVALID_ARG_TYPE';
        throw e;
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

  process.emitWarning = function emitWarning(warning, type, code) {
    let name = 'Warning';
    if (typeof type === 'string') name = type;
    else if (type !== null && typeof type === 'object' && typeof type.type === 'string') name = type.type;
    const text = warning instanceof Error ? `${warning.name}: ${warning.message}` : `${name}: ${String(warning)}`;
    const codeText = typeof code === 'string' ? `[${code}] ` : '';
    n.writeErr(`(node:${n.pid}) ${codeText}${text}\n`);
  };

  process.exit = function exit(code) {
    // node sets exitCode when there is an argument: exit(undefined) and exit(null) clear it.
    if (arguments.length !== 0) process.exitCode = code;
    if (n.startExit()) process.emit('exit', n.getExitCode() ?? 0);
    n.reallyExit(n.getExitCode() ?? 0);
  };

  const hooks = {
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
