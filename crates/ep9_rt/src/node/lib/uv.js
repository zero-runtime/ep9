// The errors of the system calls in node's form (parts of node's lib/internal/errors.js, v24.22.1: the
// classes ErrnoException, UVException and SystemError; MIT, see THIRD-PARTY-LICENSE).
//
// The completion value is a function (n, errors) -> the record `ep9:uv`. n.error(errno) (node/uv.rs) gives
// the code and the text of libuv.
(function (n, errors) {
  'use strict';

  const { makeNodeErrorWithCode, validateNumber, codes } = errors;

  // `kill ESRCH`: an error with errno, code and syscall.
  class ErrnoException extends Error {
    constructor(err, syscall, original) {
      const code = n.error(err)[0];
      super(original ? `${syscall} ${code} ${original}` : `${syscall} ${code}`);
      this.errno = err;
      this.code = code;
      this.syscall = syscall;
    }

    get ['constructor']() {
      return Error;
    }
  }

  // `ENOENT: no such file or directory, chdir 'a' -> 'b'`.
  class UVException extends Error {
    constructor(ctx) {
      const { 0: code, 1: text } = n.error(ctx.errno);
      let message = `${code}: ${ctx.message || text}, ${ctx.syscall}`;
      if (ctx.path !== undefined) message += ` '${ctx.path}'`;
      if (ctx.dest !== undefined) message += ` -> '${ctx.dest}'`;
      super(message);
      this.errno = ctx.errno;
      this.code = code;
      this.syscall = ctx.syscall;
      if (ctx.path !== undefined) this.path = ctx.path;
      if (ctx.dest !== undefined) this.dest = ctx.dest;
    }

    get ['constructor']() {
      return Error;
    }
  }

  // The class of ERR_SYSTEM_ERROR and ERR_TTY_INIT_FAILED: `context` is the object of the failed call
  // ({ errno, code, message, syscall }), which `info` shows.
  function systemError(key, prefix) {
    return class SystemError extends Error {
      constructor(context) {
        super(`${prefix}: ${context.syscall} returned ${context.code} (${context.message})`);
        this.code = key;
        const hidden = { enumerable: false, writable: true, configurable: true };
        Object.defineProperties(this, {
          name: { __proto__: null, value: 'SystemError', ...hidden },
          info: { __proto__: null, value: context, enumerable: true, configurable: true, writable: false },
          errno: {
            __proto__: null,
            get() {
              return context.errno;
            },
            set: (value) => {
              context.errno = value;
            },
            enumerable: true,
            configurable: true,
          },
          syscall: {
            __proto__: null,
            get() {
              return context.syscall;
            },
            set: (value) => {
              context.syscall = value;
            },
            enumerable: true,
            configurable: true,
          },
        });
        const { stack } = this;
        if (typeof stack === 'string' && stack.startsWith('Error: ')) {
          Object.defineProperty(this, 'stack', { __proto__: null, value: `SystemError [${key}]: ${stack.slice(7)}`, ...hidden });
        }
      }

      get ['constructor']() {
        return Error;
      }

      toString() {
        return `${this.name} [${key}]: ${this.message}`;
      }
    };
  }

  // The error of node's C++ (`ErrnoException`): the number and the text of the system.
  function credentialError(errno, syscall) {
    const { 0: code, 2: text } = n.error(errno);
    return Object.assign(new Error(`${code}, ${text}`), { errno: -errno, code, syscall });
  }

  function context(errno, syscall) {
    const { 0: code, 1: message } = n.error(errno);
    return { errno, code, message, syscall };
  }

  function validateInt32(value, name, min = -2147483648, max = 2147483647) {
    if (typeof value !== 'number') throw new codes.ERR_INVALID_ARG_TYPE(name, 'number', value);
    if (!Number.isInteger(value)) throw new codes.ERR_OUT_OF_RANGE(name, 'an integer', value);
    if (value < min || value > max) throw new codes.ERR_OUT_OF_RANGE(name, `>= ${min} && <= ${max}`, value);
  }

  return {
    ErrnoException,
    UVException,
    context,
    credentialError,
    validateInt32,
    validateNumber,
    ERR_SYSTEM_ERROR: systemError('ERR_SYSTEM_ERROR', 'A system error occurred'),
    ERR_TTY_INIT_FAILED: systemError('ERR_TTY_INIT_FAILED', 'TTY initialization failed'),
    ERR_INVALID_FD: makeNodeErrorWithCode(RangeError, 'ERR_INVALID_FD', (fd) => `"fd" must be a positive integer: ${fd}`),
    ERR_UNKNOWN_SIGNAL: makeNodeErrorWithCode(TypeError, 'ERR_UNKNOWN_SIGNAL', (signal) => n.load('node:util').format('Unknown signal: %s', signal)),
    // A function of node that ep9 does not have: the error names it.
    notBuilt: (name) => {
      const e = new Error(`ep9_rt does not have ${name} yet`);
      e.code = 'ERR_METHOD_NOT_IMPLEMENTED';
      return e;
    },
  };
})
