// Ported for ep9 from Node.js lib/timers/promises.js (v24.22.1; the e2e reference node). MIT
// (THIRD-PARTY-LICENSE, "Node.js").
//
// ep9 changes: no primordials and no internal modules; a timer of ep9_rt is a number, so the 3
// functions keep { id } or the number in place of node's Timeout and Immediate; an immediate that
// does not keep the program alive is not built and throws; the file is one function expression.
//
// The completion value is a function (n) -> the exports of node:timers/promises.
(function (n) {
  'use strict';

  // (functions of its own: a program can write the ones of node:timers)
  const {
    clearImmediate,
    clearInterval,
    clearTimeout,
    setImmediate: startImmediate,
    setInterval: startInterval,
    setTimeout: startTimeout,
  } = n.timers;
  // The class of the realm: a program can have written the global, with a class that has no withResolvers().
  const { Promise } = n;
  function withResolvers() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }
  // The errors and the checks, at the first call.
  let errorsRecord;
  function errors() {
    if (errorsRecord === undefined) {
      const {
        AbortError,
        codes: { ERR_INVALID_ARG_TYPE, ERR_INVALID_THIS },
        makeNodeErrorWithCode,
        validateAbortSignal,
        validateNumber,
        validateObject,
      } = n.errors();
      errorsRecord = {
        AbortError,
        ERR_ILLEGAL_CONSTRUCTOR:
          makeNodeErrorWithCode(TypeError, 'ERR_ILLEGAL_CONSTRUCTOR', () => 'Illegal constructor'),
        ERR_INVALID_ARG_TYPE,
        ERR_INVALID_THIS,
        ERR_METHOD_NOT_IMPLEMENTED: makeNodeErrorWithCode(Error, 'ERR_METHOD_NOT_IMPLEMENTED',
          (method) => `The ${method} method is not implemented`),
        validateAbortSignal,
        validateNumber,
        validateObject,
      };
    }
    return errorsRecord;
  }
  const kEmptyObject = Object.freeze({ __proto__: null });

  function validateBoolean(value, name) {
    if (typeof value !== 'boolean') throw new (errors().ERR_INVALID_ARG_TYPE)(name, 'boolean', value);
  }

  const kScheduler = Symbol('kScheduler');

  // (this: { id }, the timer; its id is 0 after it fired: node's _destroyed)
  function cancelListenerHandler(clear, reject, signal) {
    if (this.id !== 0) {
      clear(this.id);
      this.id = 0;
      reject(new (errors().AbortError)(undefined, { cause: signal?.reason }));
    }
  }

  function setTimeout(after, value, options = kEmptyObject) {
    try {
      if (typeof after !== 'undefined') {
        errors().validateNumber(after, 'delay');
      }

      errors().validateObject(options, 'options');

      if (typeof options?.signal !== 'undefined') {
        errors().validateAbortSignal(options.signal, 'options.signal');
      }

      if (typeof options?.ref !== 'undefined') {
        validateBoolean(options.ref, 'options.ref');
      }
    } catch (err) {
      return Promise.reject(err);
    }

    const { signal, ref = true } = options;

    if (signal?.aborted) {
      return Promise.reject(new (errors().AbortError)(undefined, { cause: signal.reason }));
    }

    let oncancel;
    const { promise, resolve, reject } = withResolvers();
    const timeout = { id: 0 };
    timeout.id = startTimeout(() => {
      timeout.id = 0;
      resolve(value);
    }, after);
    if (!ref) n.unref(timeout.id);
    if (signal) {
      oncancel = cancelListenerHandler.bind(timeout, clearTimeout, reject, signal);
      signal.addEventListener('abort', oncancel, { __proto__: null, [n.eventTarget().kResistStopPropagation]: true });
    }
    return oncancel !== undefined ?
      promise.finally(() => signal.removeEventListener('abort', oncancel)) : promise;
  }

  function setImmediate(value, options = kEmptyObject) {
    try {
      errors().validateObject(options, 'options');

      if (typeof options?.signal !== 'undefined') {
        errors().validateAbortSignal(options.signal, 'options.signal');
      }

      if (typeof options?.ref !== 'undefined') {
        validateBoolean(options.ref, 'options.ref');
      }
    } catch (err) {
      return Promise.reject(err);
    }

    const { signal, ref = true } = options;

    if (signal?.aborted) {
      return Promise.reject(new (errors().AbortError)(undefined, { cause: signal.reason }));
    }

    let oncancel;
    const { promise, resolve, reject } = withResolvers();
    if (!ref) throw new (errors().ERR_METHOD_NOT_IMPLEMENTED)('timersPromises.setImmediate(value, { ref: false })');
    const immediate = { id: 0 };
    immediate.id = startImmediate(() => {
      immediate.id = 0;
      resolve(value);
    });
    if (signal) {
      oncancel = cancelListenerHandler.bind(immediate, clearImmediate, reject, signal);
      signal.addEventListener('abort', oncancel, { __proto__: null, [n.eventTarget().kResistStopPropagation]: true });
    }
    return oncancel !== undefined ?
      promise.finally(() => signal.removeEventListener('abort', oncancel)) : promise;
  }

  async function* setInterval(after, value, options = kEmptyObject) {
    if (typeof after !== 'undefined') {
      errors().validateNumber(after, 'delay');
    }

    errors().validateObject(options, 'options');

    if (typeof options?.signal !== 'undefined') {
      errors().validateAbortSignal(options.signal, 'options.signal');
    }

    if (typeof options?.ref !== 'undefined') {
      validateBoolean(options.ref, 'options.ref');
    }

    const { signal, ref = true } = options;

    if (signal?.aborted) {
      throw new (errors().AbortError)(undefined, { cause: signal.reason });
    }

    let onCancel;
    let interval;
    try {
      let notYielded = 0;
      let callback;
      interval = startInterval(() => {
        notYielded++;
        if (callback) {
          callback();
          callback = undefined;
        }
      }, after);
      if (!ref) n.unref(interval);
      if (signal) {
        onCancel = () => {
          clearInterval(interval);
          if (callback) {
            callback(
              Promise.reject(
                new (errors().AbortError)(undefined, { cause: signal.reason })));
            callback = undefined;
          }
        };
        signal.addEventListener('abort', onCancel, { __proto__: null, once: true, [n.eventTarget().kResistStopPropagation]: true });
      }

      while (!signal?.aborted) {
        if (notYielded === 0) {
          await new Promise((resolve) => callback = resolve);
        }
        for (; notYielded > 0; notYielded--) {
          yield value;
        }
      }
      throw new (errors().AbortError)(undefined, { cause: signal?.reason });
    } finally {
      clearInterval(interval);
      signal?.removeEventListener('abort', onCancel);
    }
  }

  // TODO(@jasnell): Scheduler is an API currently being discussed by WICG
  // for Web Platform standardization: https://github.com/WICG/scheduling-apis
  // The scheduler.yield() and scheduler.wait() methods correspond roughly to
  // the awaitable setTimeout and setImmediate implementations here. This api
  // should be considered to be experimental until the spec for these are
  // finalized. Note, also, that Scheduler is expected to be defined as a global,
  // but while the API is experimental we shouldn't expose it as such.
  class Scheduler {
    constructor() {
      throw new (errors().ERR_ILLEGAL_CONSTRUCTOR)();
    }

    /**
     * @returns {Promise<void>}
     */
    yield() {
      if (!this[kScheduler])
        throw new (errors().ERR_INVALID_THIS)('Scheduler');
      return setImmediate();
    }

    /**
     * @typedef {import('../internal/abort_controller').AbortSignal} AbortSignal
     * @param {number} delay
     * @param {{ signal?: AbortSignal }} [options]
     * @returns {Promise<void>}
     */
    wait(delay, options) {
      if (!this[kScheduler])
        throw new (errors().ERR_INVALID_THIS)('Scheduler');
      return setTimeout(delay, undefined, options);
    }
  }

  return {
    setTimeout,
    setImmediate,
    setInterval,
    scheduler: Reflect.construct(function() {
      this[kScheduler] = true;
    }, [], Scheduler),
  };
})
