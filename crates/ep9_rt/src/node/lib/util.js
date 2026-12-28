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

// Ported for ep9 from Node.js lib/util.js (styleText with its style caches, inherits, _extend,
// callbackify, deprecate, markPromiseAsHandled, the exports object), lib/internal/util.js
// (deprecate with getDeprecationWarningEmitter, promisify, the custom promisify symbols),
// lib/internal/util/debuglog.js (initializeDebugEnv, debuglogImpl, debuglog),
// lib/internal/util/inspect.js (stripVTControlCharacters and its ANSI regexp, MIT by Sindre
// Sorhus as node notes), lib/internal/util/colors.js (shouldColorize), lib/internal/tty.js
// (the FORCE_COLOR part of getColorDepth), lib/internal/streams/utils.js (isNodeStream,
// isReadableStream, isWritableStream), lib/internal/validators.js (the checks used here),
// lib/internal/errors.js (ERR_FALSY_VALUE_REJECTION) and lib/timers/promises.js (setTimeout
// and setImmediate, the util.promisify.custom of the timer globals). MIT (THIRD-PARTY-LICENSE,
// "Node.js"). Read from the sources in the node v24.22.1 binary (the e2e reference node). No
// recorded source commit.
// ep9 changes: no primordials (the built-ins below are read when the file runs, RT-PRIMORDIALS);
// no internal modules: format, formatWithOptions, inspect, markPromiseAsHandled and the
// util.types checks are host functions of node/util.rs and node/inspect.rs, the error builders
// are those of lib/inspect.js (n.errors); NODE_DEBUG is the value of the environment variable
// when the process started (n.nodeDebug), as node reads it at its start; styleText takes the
// process.stdout of ep9_rt (not a node Stream yet) as the default stream; the
// util.promisify.custom getters of setTimeout and setImmediate are defined when node:util is
// made (node: at its start), their promise forms ignore `ref: false` (an ep9_rt timer has no
// unref) and take an AbortSignal; the
// --no-deprecation, --throw-deprecation and --pending-deprecation flags do not exist in ep9rt
// (process.noDeprecation set by the program works); the file is one function expression.
//
// The node:util module of ep9_rt (map M4 S4 RT-NODE-B; lane L5 design section 8).
//
// The completion value is a function (n) -> the exports of node:util; node/util.rs calls it
// once, at the first use of node:util. n holds:
//   inspect, errors      util.inspect and the error builders (the record of lib/inspect.js)
//   format, formatWithOptions, markPromiseAsHandled   host functions (node/util.rs)
//   types                the util.types object (node:util/types)
//   comparisons()        the record of lib/comparisons.js (made at the first deep compare)
//   process              the process object; timers: the node:timers object
//   TextDecoder, TextEncoder   the classes of web/encoding/class.rs
//   nodeDebug            NODE_DEBUG at the start of the process (a string or undefined)
// Not here (left for later pieces; see the crate README): _errnoException,
// _exceptionWithHostPort, convertProcessSignalToExitCode, getCallSites, getSystemErrorMap,
// getSystemErrorName, getSystemErrorMessage, transferableAbortSignal,
// transferableAbortController, aborted, parseEnv, parseArgs, MIMEType, MIMEParams, diff, debounce,
// throttle, setTraceSigInt.
// Captured when the file runs: Array.isArray, Array.prototype.pop and .push, Object.defineProperty,
// .defineProperties, .getOwnPropertyDescriptor, .getOwnPropertyDescriptors, .getOwnPropertyNames,
// .getPrototypeOf, .keys, .setPrototypeOf, .values, Reflect.apply, Reflect.construct,
// Function.prototype.bind, Promise, RegExp, RegExp.prototype.exec, RegExp.prototype[@@replace],
// String.prototype.indexOf, .slice, .toLowerCase, .toUpperCase, .replaceAll, .toWellFormed,
// Number.parseInt, Set.prototype.add and .has, Map and its get, set, delete, keys, size and its
// key iterator's next, Error, Symbol.for; each method is called through an uncurried call.
// Not captured (as in node): the methods of the user's values (a promise's then, a stream's
// write), process.emitWarning, process.nextTick and process.stderr.write (node reads them at
// each call too).
(function (n) {
  'use strict';

  const uncurryThis = Function.prototype.bind.bind(Function.prototype.call);

  const ArrayIsArray = Array.isArray;
  const ArrayPrototypePop = uncurryThis(Array.prototype.pop);
  const ArrayPrototypePush = uncurryThis(Array.prototype.push);
  const ErrorCtor = Error;
  const FunctionPrototypeBind = uncurryThis(Function.prototype.bind);
  const MapCtor = Map;
  const MapPrototypeDelete = uncurryThis(Map.prototype.delete);
  const MapPrototypeGet = uncurryThis(Map.prototype.get);
  const MapPrototypeKeys = uncurryThis(Map.prototype.keys);
  const MapPrototypeSet = uncurryThis(Map.prototype.set);
  const MapIteratorNext = uncurryThis(Object.getPrototypeOf(new Map().keys()).next);
  const MapPrototypeGetSize = uncurryThis(Object.getOwnPropertyDescriptor(Map.prototype, 'size').get);
  const NumberParseInt = Number.parseInt;
  const ObjectDefineProperties = Object.defineProperties;
  const ObjectDefineProperty = Object.defineProperty;
  const ObjectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  const ObjectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
  const ObjectGetOwnPropertyNames = Object.getOwnPropertyNames;
  const ObjectGetPrototypeOf = Object.getPrototypeOf;
  const ObjectKeys = Object.keys;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const ObjectValues = Object.values;
  const PromiseCtor = Promise;
  const ReflectApply = Reflect.apply;
  const ReflectConstruct = Reflect.construct;
  const RegExpCtor = RegExp;
  const RegExpPrototypeExec = uncurryThis(RegExp.prototype.exec);
  const RegExpPrototypeSymbolReplace = uncurryThis(RegExp.prototype[Symbol.replace]);
  const SetPrototypeAdd = uncurryThis(Set.prototype.add);
  const SetPrototypeHas = uncurryThis(Set.prototype.has);
  const StringPrototypeIndexOf = uncurryThis(String.prototype.indexOf);
  const StringPrototypeReplaceAll = uncurryThis(String.prototype.replaceAll);
  const StringPrototypeSlice = uncurryThis(String.prototype.slice);
  const StringPrototypeToLowerCase = uncurryThis(String.prototype.toLowerCase);
  const StringPrototypeToUpperCase = uncurryThis(String.prototype.toUpperCase);
  const StringPrototypeToWellFormed = uncurryThis(String.prototype.toWellFormed);
  const SymbolFor = Symbol.for;

  const inspect = n.inspect;
  const format = n.format;
  const formatWithOptions = n.formatWithOptions;
  const types = n.types;
  const isPromise = types.isPromise;
  const process = n.process;
  const { invalidArgType, invalidArgValue, outOfRange, codeError } = n.errors;

  // ---- lib/internal/validators.js ------------------------------------------------------------

  function validateString(value, name) {
    if (typeof value !== 'string')
      throw invalidArgType(name, 'string', value);
  }

  function validateFunction(value, name) {
    if (typeof value !== 'function')
      throw invalidArgType(name, 'Function', value);
  }

  function validateBoolean(value, name) {
    if (typeof value !== 'boolean')
      throw invalidArgType(name, 'boolean', value);
  }

  function validateNumber(value, name) {
    if (typeof value !== 'number')
      throw invalidArgType(name, 'number', value);
  }

  // validateObject with kValidateObjectNone: not null, not an array, typeof 'object'.
  function validateObject(value, name) {
    if (value === null || ArrayIsArray(value) || typeof value !== 'object') {
      throw invalidArgType(name, 'Object', value);
    }
  }

  function validateOneOf(value, name, oneOf) {
    let found = false;
    for (let i = 0; i < oneOf.length; i++) {
      if (oneOf[i] === value) {
        found = true;
        break;
      }
    }
    if (!found) {
      let allowed = '';
      for (let i = 0; i < oneOf.length; i++) {
        const v = oneOf[i];
        if (i > 0) allowed += ', ';
        allowed += typeof v === 'string' ? `'${v}'` : `${v}`;
      }
      throw invalidArgValue(name, value, 'must be one of: ' + allowed);
    }
  }

  function validateAbortSignal(signal, name) {
    if (signal !== undefined &&
        (signal === null ||
         typeof signal !== 'object' ||
         !('aborted' in signal))) {
      throw invalidArgType(name, 'AbortSignal', signal);
    }
  }

  // ---- lib/internal/util/colors.js, lib/internal/tty.js ----------------------------------------

  // The FORCE_COLOR step of getColorDepth (node's warning about NO_COLOR is not written).
  function forcedColorDepth(force) {
    switch (force) {
      case '':
      case '1':
      case 'true':
        return 4;
      case '2':
        return 8;
      case '3':
        return 24;
      default:
        return 1;
    }
  }

  function shouldColorize(stream) {
    const force = process.env.FORCE_COLOR;
    if (force !== undefined) {
      return forcedColorDepth(force) > 2;
    }
    return stream?.isTTY && (
      typeof stream.getColorDepth === 'function' ?
        stream.getColorDepth() > 2 : true);
  }

  // ---- lib/internal/streams/utils.js ---------------------------------------------------------

  function isNodeStream(obj) {
    return (
      obj &&
      (
        obj._readableState ||
        obj._writableState ||
        (typeof obj.write === 'function' && typeof obj.on === 'function') ||
        (typeof obj.pipe === 'function' && typeof obj.on === 'function')
      )
    );
  }

  function isReadableStream(obj) {
    return !!(
      obj &&
      !isNodeStream(obj) &&
      typeof obj.pipeThrough === 'function' &&
      typeof obj.getReader === 'function' &&
      typeof obj.cancel === 'function'
    );
  }

  function isWritableStream(obj) {
    return !!(
      obj &&
      !isNodeStream(obj) &&
      typeof obj.getWriter === 'function' &&
      typeof obj.abort === 'function'
    );
  }

  // ---- lib/internal/util.js: deprecate -------------------------------------------------------

  // Keep a list of deprecation codes that have been warned on so we only warn on
  // each one once.
  const codesWarned = new Set();

  function getDeprecationWarningEmitter(
    code, msg, deprecated,
    shouldEmitWarning = () => true,
  ) {
    let warned = false;
    return function(arg) {
      if (!warned && shouldEmitWarning(arg)) {
        warned = true;
        if (code === 'ExperimentalWarning') {
          process.emitWarning(msg, code, deprecated);
        } else if (code !== undefined) {
          if (!SetPrototypeHas(codesWarned, code)) {
            process.emitWarning(msg, 'DeprecationWarning', code, deprecated);
            SetPrototypeAdd(codesWarned, code);
          }
        } else {
          process.emitWarning(msg, 'DeprecationWarning', deprecated);
        }
      }
    };
  }

  // Mark that a method should not be used.
  // Returns a modified function which warns once by default.
  // If --no-deprecation is set, then it is a no-op.
  function internalDeprecate(fn, msg, code, useEmitSync, modifyPrototype = true) {
    if (code !== undefined)
      validateString(code, 'code');

    const emitDeprecationWarning = getDeprecationWarningEmitter(
      code, msg, deprecated,
    );

    function deprecated(...args) {
      if (!process.noDeprecation) {
        emitDeprecationWarning();
      }
      if (new.target) {
        return ReflectConstruct(fn, args, new.target);
      }
      return ReflectApply(fn, this, args);
    }

    if (modifyPrototype) {
      // The wrapper will keep the same prototype as fn to maintain prototype chain
      // Modifying the prototype does alter the object chains, and as observed in
      // most cases, it slows the code.
      ObjectSetPrototypeOf(deprecated, fn);
      if (fn.prototype) {
        // Setting this (rather than using Object.setPrototype, as above) ensures
        // that calling the unwrapped constructor gives an instanceof the wrapped
        // constructor.
        deprecated.prototype = fn.prototype;
      }

      ObjectDefineProperty(deprecated, 'length', {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor(fn, 'length'),
      });
    }

    return deprecated;
  }

  // Public util.deprecate API
  function deprecate(fn, msg, code, { modifyPrototype } = {}) {
    return internalDeprecate(fn, msg, code, undefined, modifyPrototype);
  }

  // ---- lib/internal/util.js: promisify -------------------------------------------------------

  const kCustomPromisifiedSymbol = SymbolFor('nodejs.util.promisify.custom');

  function promisify(original) {
    validateFunction(original, 'original');

    if (original[kCustomPromisifiedSymbol]) {
      const fn = original[kCustomPromisifiedSymbol];

      validateFunction(fn, 'util.promisify.custom');

      return ObjectDefineProperty(fn, kCustomPromisifiedSymbol, {
        __proto__: null,
        value: fn, enumerable: false, writable: false, configurable: true,
      });
    }

    // Names to create an object from in case the callback receives multiple
    // arguments, e.g. ['bytesRead', 'buffer'] for fs.read. (ep9: node/fs/more.rs defines them, on a
    // key of the global registry; node's kCustomPromisifyArgsSymbol is not registered.)
    const argumentNames = original[SymbolFor('nodejs.util.promisify.args')];

    function fn(...args) {
      return new PromiseCtor((resolve, reject) => {
        ArrayPrototypePush(args, (err, ...values) => {
          if (err) {
            return reject(err);
          }
          if (argumentNames !== undefined && values.length > 1) {
            const obj = {};
            for (let i = 0; i < argumentNames.length; i++)
              obj[argumentNames[i]] = values[i];
            resolve(obj);
          } else {
            resolve(values[0]);
          }
        });
        if (isPromise(ReflectApply(original, this, args))) {
          process.emitWarning('Calling promisify on a function that returns a Promise is likely a mistake.',
                              'DeprecationWarning', 'DEP0174');
        }
      });
    }

    ObjectSetPrototypeOf(fn, ObjectGetPrototypeOf(original));

    ObjectDefineProperty(fn, kCustomPromisifiedSymbol, {
      __proto__: null,
      value: fn, enumerable: false, writable: false, configurable: true,
    });

    const descriptors = ObjectGetOwnPropertyDescriptors(original);
    const propertiesValues = ObjectValues(descriptors);
    for (let i = 0; i < propertiesValues.length; i++) {
      // We want to use null-prototype objects to not rely on globally mutable
      // %Object.prototype%.
      ObjectSetPrototypeOf(propertiesValues[i], null);
    }
    return ObjectDefineProperties(fn, descriptors);
  }

  promisify.custom = kCustomPromisifiedSymbol;

  // ---- lib/timers/promises.js: the util.promisify.custom of setTimeout and setImmediate -------

  function abortError(signal) {
    // node's AbortError of lib/internal/errors.js.
    const e = new ErrorCtor('The operation was aborted', { cause: signal?.reason });
    e.code = 'ABORT_ERR';
    e.name = 'AbortError';
    return e;
  }

  function timerPromise(schedule, clear, value, options) {
    const { signal } = options;
    if (signal?.aborted) {
      return PromiseCtor.reject(abortError(signal));
    }
    return new PromiseCtor((resolve, reject) => {
      let onAbort;
      const timer = schedule(() => {
        if (onAbort !== undefined) signal.removeEventListener('abort', onAbort);
        resolve(value);
      });
      if (options.ref === false) timer.unref();
      if (signal !== undefined && typeof signal.addEventListener === 'function') {
        onAbort = () => {
          clear(timer);
          reject(abortError(signal));
        };
        signal.addEventListener('abort', onAbort, { __proto__: null, once: true });
      }
    });
  }

  function checkTimerOptions(options) {
    validateObject(options, 'options');
    if (typeof options?.signal !== 'undefined') {
      validateAbortSignal(options.signal, 'options.signal');
    }
    if (typeof options?.ref !== 'undefined') {
      validateBoolean(options.ref, 'options.ref');
    }
  }

  const timers = n.timers;
  const timerSetTimeout = timers.setTimeout;
  const timerClearTimeout = timers.clearTimeout;
  const timerSetImmediate = timers.setImmediate;
  const timerClearImmediate = timers.clearImmediate;

  const timersPromises = {
    setTimeout: function setTimeout(after, value, options = {}) {
      try {
        if (typeof after !== 'undefined') {
          validateNumber(after, 'delay');
        }
        checkTimerOptions(options);
      } catch (err) {
        return PromiseCtor.reject(err);
      }
      return timerPromise((cb) => timerSetTimeout(cb, after), timerClearTimeout, value, options);
    },
    setImmediate: function setImmediate(value, options = {}) {
      try {
        checkTimerOptions(options);
      } catch (err) {
        return PromiseCtor.reject(err);
      }
      return timerPromise((cb) => timerSetImmediate(cb), timerClearImmediate, value, options);
    },
  };

  // node (lib/timers.js): an enumerable getter on each global timer function.
  for (const name of ['setTimeout', 'setImmediate']) {
    const f = timers[name];
    if (typeof f === 'function' && ObjectGetOwnPropertyDescriptor(f, kCustomPromisifiedSymbol) === undefined) {
      ObjectDefineProperty(f, kCustomPromisifiedSymbol, {
        __proto__: null,
        enumerable: true,
        get() {
          return timersPromises[name];
        },
      });
    }
  }

  // ---- lib/util.js: callbackify ----------------------------------------------------------------

  // ERR_FALSY_VALUE_REJECTION: `reason` is set before `code`, as node's message function does.
  function falsyValueRejection(reason) {
    return codeError(ErrorCtor, 'ERR_FALSY_VALUE_REJECTION', 'Promise was rejected with falsy value',
                     (e) => { e.reason = reason; });
  }

  const callbackifyOnRejected = (reason, cb) => {
    // `!reason` guard inspired by bluebird (Ref: https://goo.gl/t5IS6M).
    // Because `null` is a special error value in callbacks which means "no error
    // occurred", we error-wrap so the callback consumer can distinguish between
    // "the promise rejected with null" or "the promise fulfilled with undefined".
    if (!reason) {
      reason = falsyValueRejection(reason);
    }
    return cb(reason);
  };

  function callbackify(original) {
    validateFunction(original, 'original');

    // We DO NOT return the promise as it gives the user a false sense that
    // the promise is actually somehow related to the callback's execution
    // and that the callback throwing will reject the promise.
    function callbackified(...args) {
      const maybeCb = ArrayPrototypePop(args);
      validateFunction(maybeCb, 'last argument');
      const cb = FunctionPrototypeBind(maybeCb, this);
      // In true node style we process the callback on `nextTick` with all the
      // implications (stack, `uncaughtException`, `async_hooks`)
      ReflectApply(original, this, args)
        .then((ret) => process.nextTick(cb, null, ret),
              (rej) => process.nextTick(callbackifyOnRejected, rej, cb));
    }

    const descriptors = ObjectGetOwnPropertyDescriptors(original);
    // It is possible to manipulate a functions `length` or `name` property. This
    // guards against the manipulation.
    if (typeof descriptors.length.value === 'number') {
      descriptors.length.value++;
    }
    if (typeof descriptors.name.value === 'string') {
      descriptors.name.value += 'Callbackified';
    }
    const propertiesValues = ObjectValues(descriptors);
    for (let i = 0; i < propertiesValues.length; i++) {
    // We want to use null-prototype objects to not rely on globally mutable
    // %Object.prototype%.
      ObjectSetPrototypeOf(propertiesValues[i], null);
    }
    ObjectDefineProperties(callbackified, descriptors);
    return callbackified;
  }

  // ---- lib/util.js: inherits, _extend ----------------------------------------------------------

  function inherits(ctor, superCtor) {

    if (ctor === undefined || ctor === null)
      throw invalidArgType('ctor', 'Function', ctor);

    if (superCtor === undefined || superCtor === null)
      throw invalidArgType('superCtor', 'Function', superCtor);

    if (superCtor.prototype === undefined) {
      throw invalidArgType('superCtor.prototype',
                           'Object', superCtor.prototype);
    }
    ObjectDefineProperty(ctor, 'super_', {
      __proto__: null,
      value: superCtor,
      writable: true,
      configurable: true,
    });
    ObjectSetPrototypeOf(ctor.prototype, superCtor.prototype);
  }

  function _extend(target, source) {
    // Don't do anything if source isn't an object
    if (source === null || typeof source !== 'object') return target;

    const keys = ObjectKeys(source);
    let i = keys.length;
    while (i--) {
      target[keys[i]] = source[keys[i]];
    }
    return target;
  }

  // ---- lib/internal/util/debuglog.js ---------------------------------------------------------

  let debugImpls;
  let testEnabled;

  // `debugEnv` is initial value of process.env.NODE_DEBUG
  function initializeDebugEnv(debugEnv) {
    debugImpls = { __proto__: null };
    if (debugEnv) {
      debugEnv = StringPrototypeReplaceAll(
        StringPrototypeReplaceAll(
          RegExpPrototypeSymbolReplace(/[|\\{}()[\]^$+?.]/g, debugEnv, '\\$&'),
          '*', '.*'),
        ',', '$|^');
      const debugEnvRegex = new RegExpCtor(`^${debugEnv}$`, 'i');
      testEnabled = (str) => RegExpPrototypeExec(debugEnvRegex, str) !== null;
    } else {
      testEnabled = () => false;
    }
  }
  initializeDebugEnv(n.nodeDebug);

  // Emits warning when user sets
  // NODE_DEBUG=http or NODE_DEBUG=http2.
  function emitWarningIfNeeded(set) {
    if ('HTTP' === set || 'HTTP2' === set) {
      process.emitWarning('Setting the NODE_DEBUG environment variable ' +
        'to \'' + StringPrototypeToLowerCase(set) + '\' can expose sensitive ' +
        'data (such as passwords, tokens and authentication headers) ' +
        'in the resulting log.');
    }
  }

  const noop = () => {};

  function debuglogImpl(enabled, set) {
    if (debugImpls[set] === undefined) {
      if (enabled) {
        const pid = process.pid;
        emitWarningIfNeeded(set);
        debugImpls[set] = function debug(...args) {
          const colors = shouldColorize(process.stderr);
          const msg = ReflectApply(formatWithOptions, undefined, [{ colors }, ...args]);
          const coloredPID = inspect(pid, { colors });
          process.stderr.write(format('%s %s: %s\n', set, coloredPID, msg));
        };
      } else {
        debugImpls[set] = noop;
      }
    }
    return debugImpls[set];
  }

  // debuglogImpl depends on process.pid and process.env.NODE_DEBUG,
  // so it needs to be called lazily in top scopes of internal modules
  // that may be loaded before these run time states are allowed to
  // be accessed.
  function debuglog(set, cb) {
    function init() {
      set = StringPrototypeToUpperCase(set);
      enabled = testEnabled(set);
    }
    let debug = (...args) => {
      init();
      // Only invokes debuglogImpl() when the debug function is
      // called for the first time.
      debug = debuglogImpl(enabled, set);
      if (typeof cb === 'function') {
        ObjectDefineProperty(debug, 'enabled', {
          __proto__: null,
          get() {
            return enabled;
          },
          configurable: true,
          enumerable: true,
        });
        cb(debug);
      }
      switch (args.length) {
        case 1: return debug(args[0]);
        case 2: return debug(args[0], args[1]);
        default: return ReflectApply(debug, undefined, args);
      }
    };
    let enabled;
    let test = () => {
      init();
      test = () => enabled;
      return enabled;
    };
    const logger = (...args) => {
      // Improve performance when debug is disabled, avoid calling `new SafeArrayIterator(args)`
      if (enabled === false) return;
      switch (args.length) {
        case 1: return debug(args[0]);
        case 2: return debug(args[0], args[1]);
        default: return ReflectApply(debug, undefined, args);
      }
    };
    ObjectDefineProperty(logger, 'enabled', {
      __proto__: null,
      get() {
        return test();
      },
      configurable: true,
      enumerable: true,
    });
    return logger;
  }

  // ---- lib/internal/util/inspect.js: stripVTControlCharacters ----------------------------------

  // Regex used for ansi escape code splitting
  // Ref: https://github.com/chalk/ansi-regex/blob/72bc570aaf25fca25541b49c6a8564f3ec63e835/index.js
  // License: MIT by Sindre Sorhus
  // Matches all ansi escape code sequences in a string
  const ansi = new RegExpCtor(
    '(?:\\u001B\\][\\s\\S]*?(?:\\u0007|\\u001B\\u005C|\\u009C))' +
    '|[\\u001B\\u009B][[\\]()#;?]*' +
    '(?:\\d{1,4}(?:[;:]\\d{0,4})*)?' +
    '[\\dA-PR-TZcf-nq-uy=><~]', 'g',
  );

  function stripVTControlCharacters(str) {
    validateString(str, 'str');

    // Short-circuit: all ANSI escape sequences start with either
    // ESC (\u001B, 7-bit) or CSI (\u009B, 8-bit) introducer.
    // If neither is present, the string has no VT control characters.
    if (StringPrototypeIndexOf(str, '\u001B') === -1 &&
        StringPrototypeIndexOf(str, '\u009B') === -1)
      return str;

    return RegExpPrototypeSymbolReplace(ansi, str, '');
  }

  // ---- lib/util.js: styleText ------------------------------------------------------------------

  // Pre-computed ANSI escape code constants
  const kEscape = '\u001b[';
  const kEscapeEnd = 'm';

  // Codes for dim (2) and bold (1) - these share close code 22
  const kDimCode = 2;
  const kBoldCode = 1;

  // Close sequence for 24-bit foreground colors (reset to default foreground)
  const kHexCloseSeq = kEscape + '39' + kEscapeEnd;

  let styleCache;

  const kHexStyleCacheMax = 256;

  let hexStyleCache;

  function getHexStyleCache() {
    hexStyleCache ??= new MapCtor();
    return hexStyleCache;
  }

  function codesToStyle(codes) {
    const openNum = codes[0];
    return {
      __proto__: null,
      openSeq: kEscape + openNum + kEscapeEnd,
      closeSeq: kEscape + codes[1] + kEscapeEnd,
      keepClose: openNum === kDimCode || openNum === kBoldCode,
    };
  }

  function getStyleCache() {
    if (styleCache === undefined) {
      styleCache = { __proto__: null };
      const colors = inspect.colors;
      for (const key of ObjectGetOwnPropertyNames(colors)) {
        const codes = colors[key];
        if (codes) {
          styleCache[key] = codesToStyle(codes);
        }
      }
    }
    return styleCache;
  }

  function getHexStyle(hex) {
    const cache = getHexStyleCache();
    const cached = MapPrototypeGet(cache, hex);
    if (cached !== undefined) return cached;
    const { 0: r, 1: g, 2: b } = hexToRgb(hex);
    const style = {
      __proto__: null,
      openSeq: kEscape + rgbToAnsi24Bit(r, g, b) + kEscapeEnd,
      closeSeq: kHexCloseSeq,
    };
    if (MapPrototypeGetSize(cache) >= kHexStyleCacheMax)
      MapPrototypeDelete(cache, MapIteratorNext(MapPrototypeKeys(cache)).value);
    MapPrototypeSet(cache, hex, style);
    return style;
  }

  function replaceCloseCode(str, closeSeq, openSeq, keepClose) {
    const closeLen = closeSeq.length;
    let index = StringPrototypeIndexOf(str, closeSeq);
    if (index === -1) return str;

    let result = '';
    let lastIndex = 0;
    const replacement = keepClose ? closeSeq + openSeq : openSeq;

    do {
      const afterClose = index + closeLen;
      if (afterClose < str.length) {
        result += StringPrototypeSlice(str, lastIndex, index) + replacement;
        lastIndex = afterClose;
      } else {
        break;
      }
      index = StringPrototypeIndexOf(str, closeSeq, lastIndex);
    } while (index !== -1);

    return result + StringPrototypeSlice(str, lastIndex);
  }

  // Matches #RGB or #RRGGBB
  const hexColorRegExp = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/;

  // ep9: node reads the 3 bytes with Buffer.from(hexStr, 'hex'); a valid color has only hex
  // digits, so each pair is a byte.
  function hexToRgb(hex) {
    // Normalize to 6 digits
    let hexStr;
    if (hex.length === 4) {
      // Expand #RGB to #RRGGBB
      hexStr = hex[1] + hex[1] + hex[2] + hex[2] + hex[3] + hex[3];
    } else if (hex.length === 7) {
      hexStr = StringPrototypeSlice(hex, 1);
    } else {
      throw outOfRange('hex', '#RGB or #RRGGBB', hex);
    }
    return [
      NumberParseInt(StringPrototypeSlice(hexStr, 0, 2), 16),
      NumberParseInt(StringPrototypeSlice(hexStr, 2, 4), 16),
      NumberParseInt(StringPrototypeSlice(hexStr, 4, 6), 16),
    ];
  }

  function rgbToAnsi24Bit(r, g, b) {
    return `38;2;${r};${g};${b}`;
  }

  function styleText(format, text, options) {
    const validateStream = options?.validateStream ?? true;

    // Fast path: single format string with validateStream=false
    if (!validateStream && typeof format === 'string' && typeof text === 'string') {
      const cache = getStyleCache();
      if (format === 'none') return text;
      const style = cache[format];
      if (style !== undefined) {
        const processed = replaceCloseCode(text, style.closeSeq, style.openSeq, style.keepClose);
        return style.openSeq + processed + style.closeSeq;
      }

      if (format[0] === '#') {
        let hexStyle = MapPrototypeGet(getHexStyleCache(), format);
        if (hexStyle === undefined && RegExpPrototypeExec(hexColorRegExp, format) !== null) {
          hexStyle = getHexStyle(format);
        }
        if (hexStyle !== undefined) {
          const processed = replaceCloseCode(text, hexStyle.closeSeq, hexStyle.openSeq, false);
          return hexStyle.openSeq + processed + hexStyle.closeSeq;
        }
      }
    }

    validateString(text, 'text');
    if (options !== undefined) {
      validateObject(options, 'options');
    }
    validateBoolean(validateStream, 'options.validateStream');

    let skipColorize;
    if (validateStream) {
      const given = options?.stream;
      const stream = given ?? process.stdout;
      // ep9: process.stdout is not a node Stream yet, so the default stream is not checked.
      if (
        given !== undefined && given !== null &&
        !isReadableStream(stream) &&
        !isWritableStream(stream) &&
        !isNodeStream(stream)
      ) {
        throw invalidArgType('stream', ['ReadableStream', 'WritableStream', 'Stream'], stream);
      }
      skipColorize = !shouldColorize(stream);
    }

    const formatArray = ArrayIsArray(format) ? format : [format];
    const colors = inspect.colors;

    let openCodes = '';
    let closeCodes = '';
    let processedText = text;

    for (const key of formatArray) {
      if (key === 'none') continue;

      if (typeof key === 'string' && key[0] === '#') {
        if (RegExpPrototypeExec(hexColorRegExp, key) === null) {
          throw invalidArgValue('format', key,
                                'must be a valid hex color (#RGB or #RRGGBB)');
        }
        if (skipColorize) continue;
        const { 0: r, 1: g, 2: b } = hexToRgb(key);
        const hexOpenSeq = kEscape + rgbToAnsi24Bit(r, g, b) + kEscapeEnd;
        openCodes += hexOpenSeq;
        closeCodes = kHexCloseSeq + closeCodes;
        processedText = replaceCloseCode(processedText, kHexCloseSeq, hexOpenSeq, false);
        continue;
      }

      const codes = colors[key];
      if (!codes) {
        validateOneOf(key, 'format', ObjectGetOwnPropertyNames(inspect.colors));
      }
      const { openSeq, closeSeq, keepClose } = codesToStyle(codes);
      openCodes += openSeq;
      closeCodes = closeSeq + closeCodes;
      processedText = replaceCloseCode(processedText, closeSeq, openSeq, keepClose);
    }

    if (skipColorize) return text;

    return `${openCodes}${processedText}${closeCodes}`;
  }

  // ---- lib/util.js: the exports ----------------------------------------------------------------

  let internalDeepEqual;

  // Keep the `exports =` so that various functions can still be monkeypatched
  return {
    _extend: internalDeprecate(_extend,
                               'The `util._extend` API is deprecated. Please use Object.assign() instead.',
                               'DEP0060'),
    callbackify,
    debug: debuglog,
    debuglog,
    deprecate,
    format,
    styleText,
    formatWithOptions,
    inherits,
    inspect,
    isArray: internalDeprecate(ArrayIsArray,
                               'The `util.isArray` API is deprecated. Please use `Array.isArray()` instead.',
                               'DEP0044'),
    isDeepStrictEqual(a, b, skipPrototype) {
      if (internalDeepEqual === undefined) {
        internalDeepEqual = n.comparisons().isDeepStrictEqual;
      }
      return internalDeepEqual(a, b, skipPrototype);
    },
    markPromiseAsHandled: n.markPromiseAsHandled,
    parseEnv: n.parseEnv,
    promisify,
    stripVTControlCharacters,
    toUSVString(input) {
      return StringPrototypeToWellFormed(`${input}`);
    },
    TextDecoder: n.TextDecoder,
    TextEncoder: n.TextEncoder,
    types,
  };
})
