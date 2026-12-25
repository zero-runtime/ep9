// Ported for ep9 from Node.js lib/internal/abort_controller.js (with createSequenceConverter and
// createInterfaceConverter of lib/internal/webidl.js for `sequence<AbortSignal>`, and
// validateUint32 of lib/internal/validators.js). Read from the sources in the node v24.22.1 binary
// (the e2e reference node), whose first lines say: "Modeled very closely on the AbortController
// implementation in https://github.com/mysticatea/abort-controller (MIT license)". MIT
// (THIRD-PARTY-LICENSE, "Node.js"):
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
// ep9 changes: no primordials and no internal modules; a signal cannot be transferred
// (util.transferableAbortSignal, util.transferableAbortController and util.aborted are not here).
//
// The completion value is a function (n) -> { AbortController, AbortSignal }.
(function (n) {
  'use strict';

  const {
    defineEventHandler,
    EventTarget,
    Event,
    kTrustEvent,
    kNewListener,
    kRemoveListener,
  } = n.eventTarget();
  const { kMaxEventTargetListeners } = n.load('node:events');
  const { clearTimeout, setTimeout } = n.load('node:timers');
  const { inspect, DOMException } = n;
  const {
    codes: { ERR_INVALID_ARG_TYPE, ERR_INVALID_THIS, ERR_OUT_OF_RANGE },
    codedTypeError,
    kEmptyObject,
    kEnumerableProperty,
    makeNodeErrorWithCode,
  } = n.errors();
  const ERR_ILLEGAL_CONSTRUCTOR =
    makeNodeErrorWithCode(TypeError, 'ERR_ILLEGAL_CONSTRUCTOR', () => 'Illegal constructor');
  const customInspectKey = Symbol.for('nodejs.util.inspect.custom');

  function validateUint32(value, name) {
    if (typeof value !== 'number') {
      throw new ERR_INVALID_ARG_TYPE(name, 'number', value);
    }
    if (!Number.isInteger(value)) {
      throw new ERR_OUT_OF_RANGE(name, 'an integer', value);
    }
    if (value < 0 || value > 4_294_967_295) {
      throw new ERR_OUT_OF_RANGE(name, '>= 0 && <= 4294967295', value);
    }
  }

  // The Web IDL type sequence<AbortSignal> of the argument of AbortSignal.any.
  let isAbortSignal;
  function signalList(signals) {
    const refuse = (what, why) => codedTypeError(`${what} ${why}`, 'ERR_INVALID_ARG_TYPE');
    const isObject = (v) => (typeof v === 'object' && v !== null) || typeof v === 'function';
    const method = isObject(signals) ? signals[Symbol.iterator] : undefined;
    const iterator = typeof method === 'function' ? method.call(signals) : undefined;
    const next = isObject(iterator) ? iterator.next : undefined;
    if (typeof next !== 'function') {
      throw refuse('signals', 'cannot be converted to sequence.');
    }
    const list = [];
    while (true) {
      const result = next.call(iterator);
      if (!isObject(result)) {
        throw refuse('signals', 'cannot be converted to sequence.');
      }
      if (result.done) return list;
      const signal = result.value;
      if (!isAbortSignal(signal)) {
        throw refuse(`signals[${list.length}]`, 'is not of type AbortSignal.');
      }
      list.push(signal);
    }
  }

  const kDontThrowSymbol = Symbol('kDontThrowSymbol');

  const clearTimeoutRegistry = new FinalizationRegistry(clearTimeout);
  const dependantSignalsCleanupRegistry = new FinalizationRegistry(
    ({ sourceSignalRef, dependantSignalRef, sourceSignalsCleanupToken }) => {
      sourceSignalsCleanupRegistry.unregister(sourceSignalsCleanupToken);

      const sourceSignal = sourceSignalRef.deref();
      if (sourceSignal === undefined) {
        return;
      }
      sourceSignal[kDependantSignals].delete(dependantSignalRef);
    });

  const gcPersistentSignals = new Set();

  const sourceSignalsCleanupRegistry = new FinalizationRegistry(({ sourceSignalRef, composedSignalRef }) => {
    const composedSignal = composedSignalRef.deref();
    if (composedSignal !== undefined) {
      composedSignal[kSourceSignals].delete(sourceSignalRef);

      if (composedSignal[kSourceSignals].size === 0) {
        // This signal will no longer abort. There's no need to keep it in the gcPersistentSignals set.
        gcPersistentSignals.delete(composedSignal);
      }
    }
  });

  const kAborted = Symbol('kAborted');
  const kReason = Symbol('kReason');
  const kTimeout = Symbol('kTimeout');
  const kComposite = Symbol('kComposite');
  const kFollowing = Symbol('kFollowing');
  const kResultSignalWeakRef = Symbol('kResultSignalWeakRef');
  const kSourceSignals = Symbol('kSourceSignals');
  const kDependantSignals = Symbol('kDependantSignals');

  function customInspect(self, obj, depth, options) {
    if (depth < 0)
      return self;

    const opts = Object.assign({}, options, {
      depth: options.depth === null ? null : options.depth - 1,
    });

    return `${self.constructor.name} ${inspect(obj, opts)}`;
  }

  function validateThisAbortSignal(obj) {
    if (obj?.[kAborted] === undefined)
      throw new ERR_INVALID_THIS('AbortSignal');
  }

  function refreshCompositeSignal(signal) {
    if (!signal[kComposite] || signal[kAborted] || !signal[kSourceSignals]?.size) {
      return;
    }

    for (const sourceSignalWeakRef of signal[kSourceSignals]) {
      const sourceSignal = sourceSignalWeakRef.deref();
      if (sourceSignal === undefined) {
        signal[kSourceSignals].delete(sourceSignalWeakRef);
        continue;
      }

      if (sourceSignal[kAborted]) {
        abortSignal(signal, sourceSignal[kReason]);
        return;
      }
    }
  }

  function followCompositeSignal(signal) {
    if (signal[kFollowing] || signal[kAborted] || !signal[kSourceSignals]?.size) {
      return;
    }

    const resultSignalWeakRef = signal[kResultSignalWeakRef] ??= new WeakRef(signal);

    for (const sourceSignalWeakRef of signal[kSourceSignals]) {
      const sourceSignal = sourceSignalWeakRef.deref();
      if (sourceSignal === undefined) {
        signal[kSourceSignals].delete(sourceSignalWeakRef);
        continue;
      }

      if (sourceSignal[kAborted]) {
        abortSignal(signal, sourceSignal[kReason]);
        return;
      }

      sourceSignal[kDependantSignals] ??= new Set();
      sourceSignal[kDependantSignals].add(resultSignalWeakRef);
      dependantSignalsCleanupRegistry.register(signal, {
        sourceSignalRef: sourceSignalWeakRef,
        dependantSignalRef: resultSignalWeakRef,
        sourceSignalsCleanupToken: sourceSignalWeakRef,
      });
      sourceSignalsCleanupRegistry.register(sourceSignal, {
        sourceSignalRef: sourceSignalWeakRef,
        composedSignalRef: resultSignalWeakRef,
      }, sourceSignalWeakRef);
    }

    signal[kFollowing] = true;
  }

  // Because the AbortSignal timeout cannot be canceled, we don't want the
  // presence of the timer alone to keep the AbortSignal from being garbage
  // collected if it otherwise no longer accessible. We also don't want the
  // timer to keep the Node.js process open on it's own. Therefore, we wrap
  // the AbortSignal in a WeakRef and have the setTimeout callback close
  // over the WeakRef rather than directly over the AbortSignal, and we unref
  // the created timer object. Separately, we add the signal to a
  // FinalizerRegistry that will clear the timeout when the signal is gc'd.
  function setWeakAbortSignalTimeout(weakRef, delay) {
    const timeout = setTimeout(() => {
      const signal = weakRef.deref();
      if (signal !== undefined) {
        clearTimeoutRegistry.unregister(signal);
        gcPersistentSignals.delete(signal);
        abortSignal(
          signal,
          new DOMException(
            'The operation was aborted due to timeout',
            'TimeoutError'));
      }
    }, delay);
    n.unref(timeout);
    return timeout;
  }

  class AbortSignal extends EventTarget {
    #brand;

    static {
      isAbortSignal = (value) => typeof value === 'object' && value !== null && #brand in value;
    }

    constructor(dontThrowSymbol = undefined, init = kEmptyObject) {
      if (dontThrowSymbol !== kDontThrowSymbol) {
        throw new ERR_ILLEGAL_CONSTRUCTOR();
      }
      super();

      this[kMaxEventTargetListeners] = 0;
      const {
        aborted = false,
        reason = undefined,
        composite = false,
      } = init;
      this[kAborted] = aborted;
      this[kReason] = reason;
      this[kComposite] = composite;
    }

    get aborted() {
      validateThisAbortSignal(this);
      refreshCompositeSignal(this);
      return !!this[kAborted];
    }

    get reason() {
      validateThisAbortSignal(this);
      refreshCompositeSignal(this);
      return this[kReason];
    }

    throwIfAborted() {
      validateThisAbortSignal(this);
      refreshCompositeSignal(this);
      if (this[kAborted]) {
        throw this[kReason];
      }
    }

    [customInspectKey](depth, options) {
      return customInspect(this, {
        aborted: this.aborted,
      }, depth, options);
    }

    static abort(
      reason = new DOMException('This operation was aborted', 'AbortError')) {
      return new AbortSignal(kDontThrowSymbol, { aborted: true, reason });
    }

    static timeout(delay) {
      validateUint32(delay, 'delay', false);
      const signal = new AbortSignal(kDontThrowSymbol);
      signal[kTimeout] = true;
      clearTimeoutRegistry.register(
        signal,
        setWeakAbortSignalTimeout(new WeakRef(signal), delay),
        signal);
      return signal;
    }

    static any(signals) {
      const signalsArray = signalList(signals);

      const resultSignal = new AbortSignal(kDontThrowSymbol, { composite: true });
      if (!signalsArray.length) {
        return resultSignal;
      }

      resultSignal[kSourceSignals] = new Set();

      // Track if we have any timeout signals
      let hasTimeoutSignals = false;

      for (let i = 0; i < signalsArray.length; i++) {
        const signal = signalsArray[i];

        // Check if this is a timeout signal
        if (signal[kTimeout]) {
          hasTimeoutSignals = true;

          // Add the timeout signal to gcPersistentSignals to keep it alive
          // This is what the kNewListener method would do when adding abort listeners
          gcPersistentSignals.add(signal);
        }

        refreshCompositeSignal(signal);
        if (signal[kAborted]) {
          abortSignal(resultSignal, signal[kReason]);
          return resultSignal;
        }

        if (!signal[kComposite]) {
          const signalWeakRef = new WeakRef(signal);
          resultSignal[kSourceSignals].add(signalWeakRef);
        } else if (!signal[kSourceSignals]) {
          continue;
        } else {
          for (const sourceSignalWeakRef of signal[kSourceSignals]) {
            const sourceSignal = sourceSignalWeakRef.deref();
            if (!sourceSignal) {
              continue;
            }
            if (sourceSignal[kAborted]) {
              abortSignal(resultSignal, sourceSignal[kReason]);
              return resultSignal;
            }

            if (resultSignal[kSourceSignals].has(sourceSignalWeakRef)) {
              continue;
            }
            resultSignal[kSourceSignals].add(sourceSignalWeakRef);
          }
        }
      }

      if (hasTimeoutSignals && resultSignal[kSourceSignals].size > 0) {
        resultSignal[kTimeout] = true;
      }

      // Preserve abort state even if sources are collected before this signal is
      // observed. Following uses weak references so unused signals can be collected.
      followCompositeSignal(resultSignal);

      return resultSignal;
    }

    [kNewListener](size, type, listener, once, capture, passive, weak) {
      super[kNewListener](size, type, listener, once, capture, passive, weak);

      if (this[kComposite] && type === 'abort' && !this.aborted && size === 1) {
        followCompositeSignal(this);
      }

      const isTimeoutOrNonEmptyCompositeSignal = this[kTimeout] || (this[kComposite] && this[kSourceSignals]?.size);
      if (isTimeoutOrNonEmptyCompositeSignal &&
          type === 'abort' &&
          !this.aborted &&
          !weak &&
          size === 1) {
        // If this is a timeout signal, or a non-empty composite signal, and we're adding a non-weak abort
        // listener, then we don't want it to be gc'd while the listener
        // is attached and the timer still hasn't fired. So, we retain a
        // strong ref that is held for as long as the listener is registered.
        gcPersistentSignals.add(this);
      }
    }

    [kRemoveListener](size, type, listener, capture) {
      super[kRemoveListener](size, type, listener, capture);
      const isTimeoutOrNonEmptyCompositeSignal = this[kTimeout] || (this[kComposite] && this[kSourceSignals]?.size);
      if (isTimeoutOrNonEmptyCompositeSignal && type === 'abort' && size === 0) {
        gcPersistentSignals.delete(this);
      }
    }
  }

  Object.defineProperties(AbortSignal.prototype, {
    aborted: kEnumerableProperty,
  });

  Object.defineProperty(AbortSignal.prototype, Symbol.toStringTag, {
    __proto__: null,
    writable: false,
    enumerable: false,
    configurable: true,
    value: 'AbortSignal',
  });

  defineEventHandler(AbortSignal.prototype, 'abort');

  // https://dom.spec.whatwg.org/#dom-abortsignal-abort
  function abortSignal(signal, reason) {
    // 1. If signal is aborted, then return.
    if (signal[kAborted]) return;

    // 2. Set signal's abort reason to reason if it is given;
    //    otherwise to a new "AbortError" DOMException.
    signal[kAborted] = true;
    signal[kReason] = reason;

    // 3. Let dependentSignalsToAbort be a new list.
    const dependentSignalsToAbort = [];

    // 4. For each dependentSignal of signal's dependent signals:
    signal[kDependantSignals]?.forEach((s) => {
      const dependentSignal = s.deref();
      // 1. If dependentSignal is not aborted, then:
      if (dependentSignal && !dependentSignal[kAborted]) {
        // 1. Set dependentSignal's abort reason to signal's abort reason.
        dependentSignal[kReason] = reason;
        dependentSignal[kAborted] = true;
        // 2. Append dependentSignal to dependentSignalsToAbort.
        dependentSignalsToAbort.push(dependentSignal);
      }
    });

    // 5. Run the abort steps for signal
    runAbort(signal);

    // 6. For each dependentSignal of dependentSignalsToAbort,
    //    run the abort steps for dependentSignal.
    for (let i = 0; i < dependentSignalsToAbort.length; i++) {
      const dependentSignal = dependentSignalsToAbort[i];
      runAbort(dependentSignal);
      // A transitively-aborted dependent signal can never abort again, so there
      // is no longer any reason to keep it alive. Dropping it from
      // gcPersistentSignals lets it be collected, which in turn prunes its
      // WeakRef from its sources' kDependantSignals sets. Otherwise, an observed
      // composite that follows a long-lived source stays retained forever and
      // its entry accumulates in that source's kDependantSignals.
      gcPersistentSignals.delete(dependentSignal);
    }

    // Clean up the signal from gcPersistentSignals
    gcPersistentSignals.delete(signal);

    // If this is a composite signal, also remove all of its source signals from gcPersistentSignals
    // when they get dereferenced from the signal's kSourceSignals set
    if (signal[kComposite] && signal[kSourceSignals]) {
      signal[kSourceSignals].forEach((sourceWeakRef) => {
        const sourceSignal = sourceWeakRef.deref();
        if (sourceSignal) {
          gcPersistentSignals.delete(sourceSignal);
        }
      });
    }
  }

  // To run the abort steps for an AbortSignal signal
  function runAbort(signal) {
    const event = new Event('abort', {
      [kTrustEvent]: true,
    });
    signal.dispatchEvent(event);
  }

  class AbortController {
    #signal;

    get signal() {
      this.#signal ??= new AbortSignal(kDontThrowSymbol);

      return this.#signal;
    }

    abort(reason = new DOMException('This operation was aborted', 'AbortError')) {
      abortSignal(this.#signal ??= new AbortSignal(kDontThrowSymbol), reason);
    }

    [customInspectKey](depth, options) {
      return customInspect(this, {
        signal: this.signal,
      }, depth, options);
    }
  }

  Object.defineProperties(AbortController.prototype, {
    signal: kEnumerableProperty,
    abort: kEnumerableProperty,
  });

  Object.defineProperty(AbortController.prototype, Symbol.toStringTag, {
    __proto__: null,
    writable: false,
    enumerable: false,
    configurable: true,
    value: 'AbortController',
  });

  return { AbortController, AbortSignal };
})
