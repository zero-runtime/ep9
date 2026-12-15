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

// Ported for ep9 from Node.js lib/events.js, checked against tag v24.22.1 (the e2e reference
// node). MIT (THIRD-PARTY-LICENSE, "Node.js"). The port has no recorded source commit: most
// parts match v24.22.1 (init, addListener with the newListener re-read, onceWrap, the reverse
// search of removeListener, removeAllListeners); removeListener emits 'removeListener' only
// in its else branch, the form of older node releases.
// ep9 changes: no primordials and no internal modules (plain built-ins, local error objects
// with node's codes and texts); no kShapeMode and no kCapture; the file is one function
// expression.
// The EventTarget links (map M4 W6 piece P2 EVT) are ported from the v24.22.1 source in the
// node binary, in node's form: kMaxEventTargetListeners and kMaxEventTargetListenersWarned,
// the static setMaxListeners, getMaxListeners, getEventListeners and listenerCount, the async
// once (options.signal, EventTarget), on (the async iterator, with its watermarks; its 2
// queues are node's FixedQueue of lib/internal/fixed_queue.js, with the ring pool in a local
// of this file, not a static private field), addAbortListener
// (lib/internal/events/abort_listener.js) and the helpers eventTargetAgnosticAddListener and
// eventTargetAgnosticRemoveListener. Their
// error codes come from lib/errors.js (n.errors()), the EventTarget record from
// lib/event_target.js (n.eventTarget()); both are made at their first use, as node's lazy
// requires.
//
// node:events for ep9_rt (lane L5 stage 3, design section 8: embedded JS).
//
// The completion value of this script is a function (n) -> EventEmitter; node/mod.rs calls it
// once, at the first use of node:events or of `process`, and keeps the result in
// K.mods["node:events"]. n holds the host functions eventTarget(), errors(), process() and
// queueMicrotask(f) of node/event_target.rs.
// The MaxListenersExceededWarning of an EventEmitter is node's (warnMaxListenersExceeded),
// and setMaxListeners and defaultMaxListeners check the number with node's validateNumber.
// Not here yet: `captureRejections` and AbortSignal (map M4 W7: the signal options take any
// object with an `aborted` key and an addEventListener method, as node's checks do).
(function (n) {
  'use strict';

  const kErrorMonitor = Symbol('events.errorMonitor');
  const kMaxEventTargetListeners = Symbol('events.maxEventTargetListeners');
  const kMaxEventTargetListenersWarned = Symbol('events.maxEventTargetListenersWarned');
  const kWatermarkData = Symbol.for('nodejs.watermarkData');
  const kFirstEventParam = Symbol('kFirstEventParam');
  let defaultMaxListeners = 10;

  // The records of lib/errors.js and lib/event_target.js, made at their first use.
  let errorsRecord;
  function errs() {
    errorsRecord ??= n.errors();
    return errorsRecord;
  }
  let eventTargetRecord;
  function eventTargetExports() {
    eventTargetRecord ??= n.eventTarget();
    return eventTargetRecord;
  }

  function typeText(v) {
    if (v === null) return 'null';
    if (typeof v === 'function') return `function ${v.name}`;
    if (typeof v === 'object') return `an instance of ${v.constructor && v.constructor.name ? v.constructor.name : 'Object'}`;
    return `type ${typeof v} (${typeof v === 'string' ? `'${v}'` : String(v)})`;
  }

  function argTypeError(name, want, v) {
    const e = new TypeError(`The "${name}" argument must be of type ${want}. Received ${typeText(v)}`);
    e.code = 'ERR_INVALID_ARG_TYPE';
    return e;
  }

  function checkListener(listener) {
    if (typeof listener !== 'function') throw argTypeError('listener', 'function', listener);
  }

  function EventEmitter(opts) {
    EventEmitter.init.call(this, opts);
  }

  EventEmitter.prototype._events = undefined;
  EventEmitter.prototype._eventsCount = 0;
  EventEmitter.prototype._maxListeners = undefined;

  EventEmitter.init = function init() {
    if (this._events === undefined || this._events === Object.getPrototypeOf(this)._events) {
      this._events = Object.create(null);
      this._eventsCount = 0;
    }
    this._maxListeners = this._maxListeners || undefined;
  };

  Object.defineProperty(EventEmitter, 'defaultMaxListeners', {
    enumerable: true,
    get() {
      return defaultMaxListeners;
    },
    set(arg) {
      errs().validateNumber(arg, 'defaultMaxListeners', 0);
      defaultMaxListeners = arg;
    },
  });

  function maxOf(target) {
    return target._maxListeners === undefined ? defaultMaxListeners : target._maxListeners;
  }

  EventEmitter.prototype.setMaxListeners = function setMaxListeners(n) {
    errs().validateNumber(n, 'setMaxListeners', 0);
    this._maxListeners = n;
    return this;
  };

  EventEmitter.prototype.getMaxListeners = function getMaxListeners() {
    return maxOf(this);
  };

  function unhandledError(er) {
    if (er instanceof Error) return er;
    let shown;
    try {
      shown = typeof er === 'string' ? `'${er}'` : String(er);
    } catch {
      shown = typeof er;
    }
    const e = new Error(`Unhandled error. (${shown})`);
    e.code = 'ERR_UNHANDLED_ERROR';
    e.context = er;
    return e;
  }

  EventEmitter.prototype.emit = function emit(type, ...args) {
    const events = this._events;
    if (type === 'error') {
      if (events !== undefined && events[kErrorMonitor] !== undefined) this.emit(kErrorMonitor, ...args);
      if (events === undefined || events.error === undefined) throw unhandledError(args[0]);
    }
    if (events === undefined) return false;
    const handler = events[type];
    if (handler === undefined) return false;
    if (typeof handler === 'function') {
      Reflect.apply(handler, this, args);
    } else {
      const list = handler.slice();
      for (let i = 0; i < list.length; i++) Reflect.apply(list[i], this, args);
    }
    return true;
  };

  function addListener(target, type, listener, prepend) {
    checkListener(listener);
    let events = target._events;
    if (events === undefined) {
      events = target._events = Object.create(null);
      target._eventsCount = 0;
    } else if (events.newListener !== undefined) {
      target.emit('newListener', type, listener.listener ? listener.listener : listener);
      events = target._events;
    }
    let existing = events[type];
    if (existing === undefined) {
      events[type] = listener;
      target._eventsCount += 1;
      return target;
    }
    if (typeof existing === 'function') {
      existing = prepend ? [listener, existing] : [existing, listener];
      events[type] = existing;
    } else if (prepend) {
      existing.unshift(listener);
    } else {
      existing.push(listener);
    }
    // node's check for a listener leak: one warning for each list.
    const m = maxOf(target);
    if (m > 0 && existing.length > m && !existing.warned) {
      warnMaxListenersExceeded(target, type, existing, m);
    }
    return target;
  }

  // node's warnMaxListenersExceeded: a MaxListenersExceededWarning (genericNodeError, no code)
  // through process.emitWarning.
  function warnMaxListenersExceeded(target, type, existing, m) {
    existing.warned = true;
    const w = new Error(
      `Possible EventEmitter memory leak detected. ${existing.length} ${String(type)} listeners ` +
      `added to ${errs().inspectShallow(target)}. MaxListeners is ${m}. Use emitter.setMaxListeners() to increase limit`,
    );
    Object.assign(w, { name: 'MaxListenersExceededWarning', emitter: target, type, count: existing.length });
    n.process().emitWarning(w);
  }

  EventEmitter.prototype.addListener = function addListener_(type, listener) {
    return addListener(this, type, listener, false);
  };
  EventEmitter.prototype.on = EventEmitter.prototype.addListener;

  EventEmitter.prototype.prependListener = function prependListener(type, listener) {
    return addListener(this, type, listener, true);
  };

  function onceWrap(target, type, listener) {
    const state = { fired: false, target, type, listener, wrapped: undefined };
    const wrapped = function (...args) {
      if (!state.fired) {
        state.target.removeListener(state.type, state.wrapped);
        state.fired = true;
        return Reflect.apply(state.listener, state.target, args);
      }
      return undefined;
    };
    wrapped.listener = listener;
    state.wrapped = wrapped;
    return wrapped;
  }

  EventEmitter.prototype.once = function once(type, listener) {
    checkListener(listener);
    this.on(type, onceWrap(this, type, listener));
    return this;
  };

  EventEmitter.prototype.prependOnceListener = function prependOnceListener(type, listener) {
    checkListener(listener);
    this.prependListener(type, onceWrap(this, type, listener));
    return this;
  };

  EventEmitter.prototype.removeListener = function removeListener(type, listener) {
    checkListener(listener);
    const events = this._events;
    if (events === undefined) return this;
    const list = events[type];
    if (list === undefined) return this;
    if (list === listener || list.listener === listener) {
      this._eventsCount -= 1;
      if (this._eventsCount === 0) {
        this._events = Object.create(null);
      } else {
        delete events[type];
        if (events.removeListener !== undefined) this.emit('removeListener', type, list.listener || listener);
      }
    } else if (typeof list !== 'function') {
      let at = -1;
      for (let i = list.length - 1; i >= 0; i--) {
        if (list[i] === listener || list[i].listener === listener) {
          at = i;
          break;
        }
      }
      if (at < 0) return this;
      list.splice(at, 1);
      if (list.length === 1) events[type] = list[0];
      if (events.removeListener !== undefined) this.emit('removeListener', type, listener);
    }
    return this;
  };
  EventEmitter.prototype.off = EventEmitter.prototype.removeListener;

  EventEmitter.prototype.removeAllListeners = function removeAllListeners(type) {
    const events = this._events;
    if (events === undefined) return this;
    if (events.removeListener === undefined) {
      if (arguments.length === 0) {
        this._events = Object.create(null);
        this._eventsCount = 0;
      } else if (events[type] !== undefined) {
        this._eventsCount -= 1;
        if (this._eventsCount === 0) this._events = Object.create(null);
        else delete events[type];
      }
      return this;
    }
    if (arguments.length === 0) {
      for (const key of Reflect.ownKeys(events)) {
        if (key !== 'removeListener') this.removeAllListeners(key);
      }
      this.removeAllListeners('removeListener');
      this._events = Object.create(null);
      this._eventsCount = 0;
      return this;
    }
    const listeners = events[type];
    if (typeof listeners === 'function') {
      this.removeListener(type, listeners);
    } else if (listeners !== undefined) {
      for (let i = listeners.length - 1; i >= 0; i--) this.removeListener(type, listeners[i]);
    }
    return this;
  };

  function listenersOf(target, type, unwrap) {
    const events = target._events;
    if (events === undefined) return [];
    const l = events[type];
    if (l === undefined) return [];
    if (typeof l === 'function') return unwrap ? [l.listener || l] : [l];
    return unwrap ? l.map((f) => f.listener || f) : l.slice();
  }

  EventEmitter.prototype.listeners = function listeners(type) {
    return listenersOf(this, type, true);
  };

  EventEmitter.prototype.rawListeners = function rawListeners(type) {
    return listenersOf(this, type, false);
  };

  function listenerCount(type, listener) {
    const events = this._events;
    if (events === undefined) return 0;
    const l = events[type];
    if (l === undefined) return 0;
    if (typeof l === 'function') {
      return listener == null || l === listener || l.listener === listener ? 1 : 0;
    }
    if (listener == null) return l.length;
    let n = 0;
    for (const f of l) if (f === listener || f.listener === listener) n++;
    return n;
  }
  EventEmitter.prototype.listenerCount = listenerCount;

  EventEmitter.prototype.eventNames = function eventNames() {
    return this._eventsCount > 0 ? Reflect.ownKeys(this._events) : [];
  };

  EventEmitter.EventEmitter = EventEmitter;
  EventEmitter.usingDomains = false;
  EventEmitter.captureRejections = false;
  EventEmitter.errorMonitor = kErrorMonitor;

  Object.defineProperties(EventEmitter, {
    kMaxEventTargetListeners: {
      __proto__: null,
      value: kMaxEventTargetListeners,
      enumerable: false,
      configurable: false,
      writable: false,
    },
    kMaxEventTargetListenersWarned: {
      __proto__: null,
      value: kMaxEventTargetListenersWarned,
      enumerable: false,
      configurable: false,
      writable: false,
    },
  });

  // EventEmitter.setMaxListeners(n, ...eventTargets).
  EventEmitter.setMaxListeners = function (n = defaultMaxListeners, ...eventTargets) {
    errs().validateNumber(n, 'setMaxListeners', 0);
    if (eventTargets.length === 0) {
      defaultMaxListeners = n;
    } else {
      const { isEventTarget } = eventTargetExports();
      for (let i = 0; i < eventTargets.length; i++) {
        const target = eventTargets[i];
        if (isEventTarget(target)) {
          target[kMaxEventTargetListeners] = n;
          target[kMaxEventTargetListenersWarned] = false;
        } else if (typeof target.setMaxListeners === 'function') {
          target.setMaxListeners(n);
        } else {
          throw new (errs().codes.ERR_INVALID_ARG_TYPE)(
            'eventTargets',
            ['EventEmitter', 'EventTarget'],
            target);
        }
      }
    }
  };

  // A copy of the listeners of `type` (an EventEmitter or an EventTarget).
  function getEventListeners(emitterOrTarget, type) {
    // An EventEmitter first.
    if (typeof emitterOrTarget.listeners === 'function') {
      return emitterOrTarget.listeners(type);
    }
    const { isEventTarget, kEvents } = eventTargetExports();
    if (isEventTarget(emitterOrTarget)) {
      const root = emitterOrTarget[kEvents]?.get(type);
      const listeners = [];
      let handler = root?.next;
      while (handler?.listener !== undefined) {
        const listener = handler.listener?.deref ?
          handler.listener.deref() : handler.listener;
        listeners.push(listener);
        handler = handler.next;
      }
      return listeners;
    }
    throw new (errs().codes.ERR_INVALID_ARG_TYPE)('emitter',
                                                  ['EventEmitter', 'EventTarget'],
                                                  emitterOrTarget);
  }

  // The max listeners of an EventEmitter or an EventTarget.
  function getMaxListeners(emitterOrTarget) {
    if (typeof emitterOrTarget?.getMaxListeners === 'function') {
      return maxOf(emitterOrTarget);
    } else if (typeof emitterOrTarget?.[kMaxEventTargetListeners] === 'number') {
      return emitterOrTarget[kMaxEventTargetListeners];
    }
    throw new (errs().codes.ERR_INVALID_ARG_TYPE)('emitter',
                                                  ['EventEmitter', 'EventTarget'],
                                                  emitterOrTarget);
  }

  // The number of listeners of `type` (an EventEmitter or an EventTarget).
  function staticListenerCount(emitterOrTarget, type) {
    if (typeof emitterOrTarget.listenerCount === 'function') {
      return emitterOrTarget.listenerCount(type);
    }
    const { isEventTarget, kEvents } = eventTargetExports();
    if (isEventTarget(emitterOrTarget)) {
      return emitterOrTarget[kEvents]?.get(type)?.size ?? 0;
    }
    throw new (errs().codes.ERR_INVALID_ARG_TYPE)('emitter',
                                                  ['EventEmitter', 'EventTarget'],
                                                  emitterOrTarget);
  }

  // A promise that is fulfilled when the emitter emits `name`.
  async function once(emitter, name, options = errs().kEmptyObject) {
    const { validateObject, validateAbortSignal, AbortError } = errs();
    validateObject(options, 'options');
    const { signal } = options;
    validateAbortSignal(signal, 'options.signal');
    if (signal?.aborted)
      throw new AbortError(undefined, { cause: signal.reason });
    return new Promise((resolve, reject) => {
      const errorListener = (err) => {
        emitter.removeListener(name, resolver);
        if (signal != null) {
          eventTargetAgnosticRemoveListener(signal, 'abort', abortListener);
        }
        reject(err);
      };
      const resolver = (...args) => {
        if (typeof emitter.removeListener === 'function') {
          emitter.removeListener('error', errorListener);
        }
        if (signal != null) {
          eventTargetAgnosticRemoveListener(signal, 'abort', abortListener);
        }
        resolve(args);
      };

      const { kResistStopPropagation } = eventTargetExports();
      const opts = { __proto__: null, once: true, [kResistStopPropagation]: true };
      eventTargetAgnosticAddListener(emitter, name, resolver, opts);
      if (name !== 'error' && typeof emitter.once === 'function') {
        // An EventTarget has no 'error' event rule as a node EventEmitter has: the 'error'
        // listener is only for EventEmitters.
        emitter.once('error', errorListener);
      }
      function abortListener() {
        eventTargetAgnosticRemoveListener(emitter, name, resolver);
        eventTargetAgnosticRemoveListener(emitter, 'error', errorListener);
        reject(new AbortError(undefined, { cause: signal?.reason }));
      }
      if (signal != null) {
        eventTargetAgnosticAddListener(
          signal, 'abort', abortListener, { __proto__: null, once: true, [kResistStopPropagation]: true });
      }
    });
  }

  function createIterResult(value, done) {
    return { value, done };
  }

  function eventTargetAgnosticRemoveListener(emitter, name, listener, flags) {
    if (typeof emitter.removeListener === 'function') {
      emitter.removeListener(name, listener);
    } else if (typeof emitter.removeEventListener === 'function') {
      emitter.removeEventListener(name, listener, flags);
    } else {
      throw new (errs().codes.ERR_INVALID_ARG_TYPE)('emitter', 'EventEmitter', emitter);
    }
  }

  function eventTargetAgnosticAddListener(emitter, name, listener, flags) {
    if (typeof emitter.on === 'function') {
      if (flags?.once) {
        emitter.once(name, listener);
      } else {
        emitter.on(name, listener);
      }
    } else if (typeof emitter.addEventListener === 'function') {
      emitter.addEventListener(name, listener, flags);
    } else {
      throw new (errs().codes.ERR_INVALID_ARG_TYPE)('emitter', 'EventEmitter', emitter);
    }
  }

  // node's FixedQueue (lib/internal/fixed_queue.js, v24.22.1): a singly linked list of
  // fixed-size circular buffers, so push and shift are O(1) (an Array shift moves every item
  // that is left). push moves `top` forward, shift moves `bottom` forward; both wrap. A buffer
  // is empty when top === bottom and full when top + 1 === bottom (one slot stays unused).
  //
  //  tail (shift) ─► buffer ─next─► buffer ─next─► buffer ◄─ head (push)
  //
  // A buffer that shift empties while a next one exists goes to a pool of at most 64 buffers
  // (node: a static private field of the class; here a local of this file). `on` pushes only
  // arrays and objects: for an `undefined` item, node's shift gives null and stays.
  const kSize = 2048; // a power of two
  const kMask = kSize - 1;

  class FixedCircularBuffer {
    constructor() {
      this.bottom = 0;
      this.top = 0;
      this.list = new Array(kSize).fill(undefined);
      this.next = null;
    }

    isEmpty() {
      return this.top === this.bottom;
    }

    isFull() {
      return ((this.top + 1) & kMask) === this.bottom;
    }

    push(data) {
      this.list[this.top] = data;
      this.top = (this.top + 1) & kMask;
    }

    shift() {
      const nextItem = this.list[this.bottom];
      if (nextItem === undefined)
        return null;
      this.list[this.bottom] = undefined;
      this.bottom = (this.bottom + 1) & kMask;
      return nextItem;
    }
  }

  const fixedQueuePool = [];

  class FixedQueue {
    constructor() {
      this.head = this.tail = fixedQueuePool.pop() ?? new FixedCircularBuffer();
    }

    isEmpty() {
      return this.head.isEmpty();
    }

    push(data) {
      if (this.head.isFull()) {
        // The head is full: a new buffer becomes the head, after the old one.
        this.head = this.head.next = fixedQueuePool.pop() ?? new FixedCircularBuffer();
      }
      this.head.push(data);
    }

    shift() {
      const tail = this.tail;
      const next = tail.shift();
      if (tail.isEmpty() && tail.next !== null) {
        // The next buffer becomes the tail; the empty one goes to the pool.
        this.tail = tail.next;
        tail.next = null;
        tail.bottom = 0;
        tail.top = 0;

        if (fixedQueuePool.length < 64) {
          fixedQueuePool.push(tail);
        }
      }
      return next;
    }
  }

  const AsyncIteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}).prototype);

  // An AsyncIterator of the `event` events.
  function on(emitter, event, options = errs().kEmptyObject) {
    const { validateObject, validateAbortSignal, validateInteger, AbortError } = errs();
    // The checks of the parameters.
    validateObject(options, 'options');
    const signal = options.signal;
    validateAbortSignal(signal, 'options.signal');
    if (signal?.aborted)
      throw new AbortError(undefined, { cause: signal.reason });
    // Both highWaterMark and highWatermark (the old name).
    const highWatermark = options.highWaterMark ?? options.highWatermark ?? Number.MAX_SAFE_INTEGER;
    validateInteger(highWatermark, 'options.highWaterMark', 1);
    // Both lowWaterMark and lowWatermark (the old name).
    const lowWatermark = options.lowWaterMark ?? options.lowWatermark ?? 1;
    validateInteger(lowWatermark, 'options.lowWaterMark', 1);

    // The queues and the state.
    const unconsumedEvents = new FixedQueue();
    const unconsumedPromises = new FixedQueue();
    let paused = false;
    let error = null;
    let finished = false;
    let size = 0;

    const iterator = Object.setPrototypeOf({
      next() {
        // The events not read yet come first.
        if (size) {
          const value = unconsumedEvents.shift();
          size--;
          if (paused && size < lowWatermark) {
            emitter.resume(); // It cannot be finished yet.
            paused = false;
          }
          return Promise.resolve(createIterResult(value, false));
        }

        // Then the error, if one came. It comes once at most: after 'error' the listeners go.
        if (error) {
          const p = Promise.reject(error);
          // Only the first element is the error.
          error = null;
          return p;
        }

        // A finished iterator is done.
        if (finished) return closeHandler();

        // Wait for an event.
        return new Promise(function(resolve, reject) {
          unconsumedPromises.push({ resolve, reject });
        });
      },

      return() {
        return closeHandler();
      },

      throw(err) {
        if (!err || !(err instanceof Error)) {
          throw new (errs().codes.ERR_INVALID_ARG_TYPE)('EventEmitter.AsyncIterator',
                                                        'Error', err);
        }
        errorHandler(err);
      },
      [Symbol.asyncIterator]() {
        return this;
      },
      [kWatermarkData]: {
        // The size of the queue now.
        get size() {
          return size;
        },
        // The low watermark: the emitter resumes each time the size is below it.
        get low() {
          return lowWatermark;
        },
        // The high watermark: the emitter pauses each time the size is above it.
        get high() {
          return highWatermark;
        },
        // Whether the watermark control paused the emitter.
        get isPaused() {
          return paused;
        },
      },
    }, AsyncIteratorPrototype);

    // The event handlers.
    const { addEventListener, removeAll } = listenersController();
    addEventListener(emitter, event, options[kFirstEventParam] ? eventHandler : function(...args) {
      return eventHandler(args);
    });
    if (event !== 'error' && typeof emitter.on === 'function') {
      addEventListener(emitter, 'error', errorHandler);
    }
    const closeEvents = options?.close;
    if (closeEvents?.length) {
      for (let i = 0; i < closeEvents.length; i++) {
        addEventListener(emitter, closeEvents[i], closeHandler);
      }
    }

    const abortListenerDisposable = signal ? addAbortListener(signal, abortListener) : null;

    return iterator;

    function abortListener() {
      errorHandler(new AbortError(undefined, { cause: signal?.reason }));
    }

    function eventHandler(value) {
      if (unconsumedPromises.isEmpty()) {
        size++;
        if (!paused && size > highWatermark) {
          paused = true;
          emitter.pause();
        }
        unconsumedEvents.push(value);
      } else unconsumedPromises.shift().resolve(createIterResult(value, false));
    }

    function errorHandler(err) {
      if (unconsumedPromises.isEmpty()) error = err;
      else unconsumedPromises.shift().reject(err);

      closeHandler();
    }

    function closeHandler() {
      abortListenerDisposable?.[Symbol.dispose]();
      removeAll();
      finished = true;
      paused = false;
      const doneResult = createIterResult(undefined, true);
      while (!unconsumedPromises.isEmpty()) {
        unconsumedPromises.shift().resolve(doneResult);
      }

      return Promise.resolve(doneResult);
    }
  }

  function listenersController() {
    const listeners = [];

    return {
      addEventListener(emitter, event, handler, flags) {
        eventTargetAgnosticAddListener(emitter, event, handler, flags);
        listeners.push([emitter, event, handler, flags]);
      },
      removeAll() {
        while (listeners.length > 0) {
          Reflect.apply(eventTargetAgnosticRemoveListener, undefined, listeners.pop());
        }
      },
    };
  }

  // lib/internal/events/abort_listener.js: `listener` runs once when `signal` aborts (in a
  // microtask if it is aborted already); the result disposes of the listener.
  let abortListenerOptions;
  function addAbortListener(signal, listener) {
    const { codes, validateAbortSignal, validateFunction } = errs();
    if (signal === undefined) {
      throw new codes.ERR_INVALID_ARG_TYPE('signal', 'AbortSignal', signal);
    }
    validateAbortSignal(signal, 'signal');
    validateFunction(listener, 'listener');

    let removeEventListener;
    if (signal.aborted) {
      n.queueMicrotask(() => listener());
    } else {
      const { kResistStopPropagation } = eventTargetExports();
      abortListenerOptions ??= Object.freeze({ __proto__: null, once: true, [kResistStopPropagation]: true });
      signal.addEventListener('abort', listener, abortListenerOptions);
      removeEventListener = () => {
        signal.removeEventListener('abort', listener);
      };
    }
    return {
      __proto__: null,
      [Symbol.dispose]() {
        removeEventListener?.();
      },
    };
  }

  EventEmitter.addAbortListener = addAbortListener;
  EventEmitter.once = once;
  EventEmitter.on = on;
  EventEmitter.getEventListeners = getEventListeners;
  EventEmitter.getMaxListeners = getMaxListeners;
  EventEmitter.listenerCount = staticListenerCount;

  return EventEmitter;
})
