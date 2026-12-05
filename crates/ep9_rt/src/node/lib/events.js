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
//
// node:events for ep9_rt (lane L5 stage 3, design section 8: embedded JS).
//
// The completion value of this script is a function; node/mod.rs calls it once, at the first
// use of node:events or of `process`, and keeps the result in K.mods["node:events"].
// Not here yet: the MaxListenersExceededWarning text, `captureRejections`, `EventEmitter.on`
// (the async iterator), AbortSignal options and EventTarget.
(function () {
  'use strict';

  const kErrorMonitor = Symbol('events.errorMonitor');
  let defaultMaxListeners = 10;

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

  function checkCount(name, n) {
    if (typeof n !== 'number' || n < 0 || Number.isNaN(n)) {
      const e = new RangeError(`The value of "${name}" is out of range. It must be a non-negative number. Received ${String(n)}`);
      e.code = 'ERR_OUT_OF_RANGE';
      throw e;
    }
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
    set(n) {
      checkCount('defaultMaxListeners', n);
      defaultMaxListeners = n;
    },
  });

  function maxOf(target) {
    return target._maxListeners === undefined ? defaultMaxListeners : target._maxListeners;
  }

  EventEmitter.prototype.setMaxListeners = function setMaxListeners(n) {
    checkCount('n', n);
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
    const existing = events[type];
    if (existing === undefined) {
      events[type] = listener;
      target._eventsCount += 1;
    } else if (typeof existing === 'function') {
      events[type] = prepend ? [listener, existing] : [existing, listener];
    } else if (prepend) {
      existing.unshift(listener);
    } else {
      existing.push(listener);
    }
    return target;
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

  EventEmitter.listenerCount = function (emitter, type) {
    return typeof emitter.listenerCount === 'function'
      ? emitter.listenerCount(type)
      : Reflect.apply(listenerCount, emitter, [type]);
  };

  EventEmitter.getEventListeners = function getEventListeners(emitter, type) {
    return emitter.listeners(type);
  };

  EventEmitter.once = function once(emitter, name) {
    return new Promise((resolve, reject) => {
      const onError = (err) => {
        emitter.removeListener(name, onEvent);
        reject(err);
      };
      const onEvent = (...args) => {
        if (name !== 'error') emitter.removeListener('error', onError);
        resolve(args);
      };
      emitter.once(name, onEvent);
      if (name !== 'error') emitter.once('error', onError);
    });
  };

  return EventEmitter;
})
