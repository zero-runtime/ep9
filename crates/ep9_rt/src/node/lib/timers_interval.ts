// Ported for ep9 from Node.js lib/timers/promises.js (v24.22.1, MIT:
// THIRD-PARTY-LICENSE, "Node.js").
//
// R2 (plans/STD-RUST.md section 4): stays TypeScript because an async generator
// host form requires a new VM object kind (~25 KB + ~11 KB body vs ~9 KB removed)
// for under 2% speed gain. Loaded lazily when node:timers/promises settles via
// run_lib_ts.
(function (h: Ep9TimersIntervalHost): Ep9TimersPromisesSetInterval { // ep9: host bridge
  'use strict';
  const {
    startInterval,
    clearInterval,
    unref,
    SafePromise,
    kEmptyObject,
    validateNumber,
    validateObject,
    validateAbortSignal,
    validateBoolean,
    abortError,
    addAbort,
  } = h; // ep9: host helpers

  async function* setInterval(
    after?: number,
    value?: unknown,
    options: Ep9TimerOptions = kEmptyObject,
  ): AsyncGenerator<unknown, void, undefined> {
    if (typeof after !== 'undefined') {
      validateNumber(after, 'delay');
    }

    validateObject(options, 'options');

    if (typeof options?.signal !== 'undefined') {
      validateAbortSignal(options.signal, 'options.signal');
    }

    if (typeof options?.ref !== 'undefined') {
      validateBoolean(options.ref, 'options.ref');
    }

    const { signal, ref = true } = options;

    if (signal?.aborted) {
      throw abortError(signal.reason); // ep9: host AbortError
    }

    let onCancel: (() => void) | undefined;
    let interval: object | undefined;
    try {
      let notYielded = 0;
      let callback: ((v: void | PromiseLike<void>) => void) | undefined;
      interval = startInterval((): void => {
        notYielded++;
        if (callback) {
          callback(undefined); // ep9: explicit void arg for strict typing
          callback = undefined;
        }
      }, after);
      if (!ref) unref(interval); // ep9: host unref
      if (signal) {
        onCancel = (): void => {
          clearInterval(interval);
          if (callback) {
            callback(SafePromise.reject(abortError(signal.reason))); // ep9: SafePromise + host AbortError
            callback = undefined;
          }
        };
        addAbort(signal, onCancel); // ep9: host addEventListener with kResistStopPropagation
      }

      while (!signal?.aborted) {
        if (notYielded === 0) {
          await new SafePromise<void>((resolve): void => {
            callback = resolve;
          });
        }
        for (; notYielded > 0; notYielded--) {
          yield value;
        }
      }
      throw abortError(signal?.reason); // ep9: host AbortError
    } finally {
      clearInterval(interval);
      signal?.removeEventListener('abort', onCancel);
    }
  }

  return setInterval;
})
