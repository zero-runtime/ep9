// Ported for ep9 from Node.js lib/internal/event_target.js (Event, CustomEvent, the Listener
// list, EventTarget, NodeEventTarget, defineEventHandler and the helpers), read from the
// sources in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE,
// "Node.js"). The steps and their order are node's v24.22.1. The v26.14.0 source differs:
// the isTrusted brand is a private field (a WeakSet here); a Listener reads its flags from
// the flag bits only (v24.22.1 also keeps `removed` and reads `weak` as fields);
// removeEventListener reads a boolean third argument as `capture` (v24.22.1 reads
// `options?.capture`, so `true` removes the listener with capture false; e2e program
// remove_capture_bool.js); defineEventHandler stores null for a value that is not an object
// or a function; the module also exports kIsBeingDispatched and kTarget.
// ep9 changes: no primordials and no internal modules (plain built-ins; the error codes come
// from lib/errors.js); `inspect` is the host function n.inspect (the small inspect of
// node/inspect.rs); `now()` is n.now() (ms since the runtime started, as node's
// performance.now()); `process` is the runtime's own process object (n.process());
// webidl.converters.DOMString is inlined; the file is one function expression.
//
// EventTarget for ep9_rt (map M4 W6 piece P2 EVT; also the EventTarget piece of map M4 W7).
// The completion value is a function (EventEmitter, errors, n) -> the record below (the
// module.exports of node's file). node/event_target.rs calls it once, at the first read of a
// global of this file or the first EventTarget use of node:events, and keeps the record in
// K.mods["ep9:event_target"]. The record also holds the hooks of the later pieces: MessagePort
// (P3 PORT: NodeEventTarget, defineEventHandler, kCreateEvent, kNewListener, kRemoveListener)
// and AbortSignal (W7: kTrustEvent, kWeakHandler, kResistStopPropagation).
(function (EventEmitter, errors, n) {
  'use strict';

  const {
    codes: {
      ERR_EVENT_RECURSION,
      ERR_INVALID_ARG_TYPE,
      ERR_INVALID_THIS,
      ERR_MISSING_ARGS,
    },
    codedTypeError,
    kEmptyObject,
    kEnumerableProperty,
    kValidateObjectAllowObjects,
    validateAbortSignal,
    validateObject,
    validateString,
    validateThisInternalField,
  } = errors;

  const ReflectApply = Reflect.apply;
  const customInspectSymbol = Symbol.for('nodejs.util.inspect.custom');

  // util.inspect(value, opts) on the small inspect of ep9_rt: the depth only. A negative depth
  // gives the custom inspect string or the bracketed name (errors.inspectShallow).
  function inspect(value, opts) {
    let depth = opts?.depth;
    if (typeof depth === 'number' && depth < 0) return errors.inspectShallow(value);
    if (depth === null || depth === Infinity) depth = 1000;
    if (typeof depth !== 'number' || !(depth >= 0)) depth = 2;
    return n.inspect(value, Math.trunc(depth));
  }

  // webidl.converters.DOMString of lib/internal/webidl.js.
  function DOMString(V) {
    if (typeof V === 'symbol') {
      throw codedTypeError('Value is a Symbol and cannot be converted to a string.', 'ERR_INVALID_ARG_TYPE');
    }
    return String(V);
  }

  const kIsEventTarget = Symbol.for('nodejs.event_target');
  const kIsNodeEventTarget = Symbol('kIsNodeEventTarget');

  const {
    kMaxEventTargetListeners,
    kMaxEventTargetListenersWarned,
  } = EventEmitter;

  const kEvents = Symbol('kEvents');
  const kIsBeingDispatched = Symbol('kIsBeingDispatched');
  const kStop = Symbol('kStop');
  const kTarget = Symbol('kTarget');
  const kHandlers = Symbol('kHandlers');
  const kWeakHandler = Symbol('kWeak');
  const kResistStopPropagation = Symbol('kResistStopPropagation');

  const kHybridDispatch = Symbol.for('nodejs.internal.kHybridDispatch');
  const kRemoveWeakListenerHelper = Symbol('kRemoveWeakListenerHelper');
  const kCreateEvent = Symbol('kCreateEvent');
  const kNewListener = Symbol('kNewListener');
  const kRemoveListener = Symbol('kRemoveListener');
  const kIsNodeStyleListener = Symbol('kIsNodeStyleListener');
  const kTrustEvent = Symbol('kTrustEvent');

  const now = () => n.now();

  const kType = Symbol('type');
  const kDetail = Symbol('detail');
  const kInPassiveListener = Symbol('kInPassiveListener');

  const isTrustedSet = new WeakSet();
  const isTrusted = Object.getOwnPropertyDescriptor({
    get isTrusted() {
      return isTrustedSet.has(this);
    },
  }, 'isTrusted').get;

  const isTrustedDescriptor = {
    __proto__: null,
    configurable: false,
    enumerable: true,
    get: isTrusted,
  };

  function isEvent(value) {
    return typeof value?.[kType] === 'string';
  }

  class Event {
    #cancelable = false;
    #bubbles = false;
    #composed = false;
    #defaultPrevented = false;
    #timestamp = now();
    #propagationStopped = false;

    constructor(type, options = undefined) {
      if (arguments.length === 0)
        throw new ERR_MISSING_ARGS('type');
      if (options != null)
        validateObject(options, 'options');
      this.#bubbles = !!options?.bubbles;
      this.#cancelable = !!options?.cancelable;
      this.#composed = !!options?.composed;

      this[kType] = `${type}`;
      if (options?.[kTrustEvent]) {
        isTrustedSet.add(this);
      }

      this[kTarget] = null;
      this[kIsBeingDispatched] = false;
      this[kInPassiveListener] = false;
    }

    initEvent(type, bubbles = false, cancelable = false) {
      if (arguments.length === 0)
        throw new ERR_MISSING_ARGS('type');

      if (this[kIsBeingDispatched]) {
        return;
      }
      this[kType] = `${type}`;
      this.#bubbles = !!bubbles;
      this.#cancelable = !!cancelable;
    }

    [customInspectSymbol](depth, options) {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      const name = this.constructor.name;
      if (depth < 0)
        return name;

      const opts = Object.assign({}, options, {
        depth: Number.isInteger(options.depth) ? options.depth - 1 : options.depth,
      });

      return `${name} ${inspect({
        type: this[kType],
        defaultPrevented: this.#defaultPrevented,
        cancelable: this.#cancelable,
        timeStamp: this.#timestamp,
      }, opts)}`;
    }

    stopImmediatePropagation() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      // The spec: stopImmediatePropagation sets both the "stop propagation" and the "stop
      // immediate propagation" flags (https://dom.spec.whatwg.org/#dom-event-stopimmediatepropagation).
      this.stopPropagation();
      this[kStop] = true;
    }

    preventDefault() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      if (!this.#cancelable || this[kInPassiveListener]) return;
      this.#defaultPrevented = true;
    }

    get target() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this[kTarget];
    }

    get currentTarget() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this[kIsBeingDispatched] ? this[kTarget] : null;
    }

    get srcElement() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this[kTarget];
    }

    get type() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this[kType];
    }

    get cancelable() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this.#cancelable;
    }

    get defaultPrevented() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this.#cancelable && this.#defaultPrevented;
    }

    get timeStamp() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this.#timestamp;
    }

    // node: the following are no-op and unused properties and methods of the Web API Event,
    // there for API completeness.
    composedPath() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this[kIsBeingDispatched] ? [this[kTarget]] : [];
    }

    get returnValue() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return !this.#cancelable || !this.#defaultPrevented;
    }

    set returnValue(value) {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');

      if (!value) {
        if (!this.#cancelable || this[kInPassiveListener]) return;
        this.#defaultPrevented = true;
      }
    }

    get bubbles() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this.#bubbles;
    }

    get composed() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this.#composed;
    }

    get eventPhase() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this[kIsBeingDispatched] ? Event.AT_TARGET : Event.NONE;
    }

    get cancelBubble() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      return this.#propagationStopped;
    }

    set cancelBubble(value) {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      if (value) {
        this.#propagationStopped = true;
      }
    }

    stopPropagation() {
      if (!isEvent(this))
        throw new ERR_INVALID_THIS('Event');
      this.#propagationStopped = true;
    }
  }

  Object.defineProperties(
    Event.prototype, {
      [Symbol.toStringTag]: {
        __proto__: null,
        writable: false,
        enumerable: false,
        configurable: true,
        value: 'Event',
      },
      initEvent: kEnumerableProperty,
      stopImmediatePropagation: kEnumerableProperty,
      preventDefault: kEnumerableProperty,
      target: kEnumerableProperty,
      currentTarget: kEnumerableProperty,
      srcElement: kEnumerableProperty,
      type: kEnumerableProperty,
      cancelable: kEnumerableProperty,
      defaultPrevented: kEnumerableProperty,
      timeStamp: kEnumerableProperty,
      composedPath: kEnumerableProperty,
      returnValue: kEnumerableProperty,
      bubbles: kEnumerableProperty,
      composed: kEnumerableProperty,
      eventPhase: kEnumerableProperty,
      cancelBubble: kEnumerableProperty,
      stopPropagation: kEnumerableProperty,
      // node: isTrusted does not follow the spec (LegacyUnforgeable); an own property in the
      // constructor costs too much.
      isTrusted: isTrustedDescriptor,
    });

  const staticProps = ['NONE', 'CAPTURING_PHASE', 'AT_TARGET', 'BUBBLING_PHASE'];

  Object.defineProperties(
    Event,
    staticProps.reduce((result, staticProp, index = 0) => {
      result[staticProp] = {
        __proto__: null,
        writable: false,
        configurable: false,
        enumerable: true,
        value: index,
      };
      return result;
    }, {}),
  );

  function isCustomEvent(value) {
    return isEvent(value) && (value?.[kDetail] !== undefined);
  }

  class CustomEvent extends Event {
    constructor(type, options = kEmptyObject) {
      if (arguments.length === 0)
        throw new ERR_MISSING_ARGS('type');
      super(type, options);
      this[kDetail] = options?.detail ?? null;
    }

    get detail() {
      if (!isCustomEvent(this))
        throw new ERR_INVALID_THIS('CustomEvent');
      return this[kDetail];
    }
  }

  Object.defineProperties(CustomEvent.prototype, {
    [Symbol.toStringTag]: {
      __proto__: null,
      writable: false,
      enumerable: false,
      configurable: true,
      value: 'CustomEvent',
    },
    detail: kEnumerableProperty,
  });

  // The cleanup of weak listeners (made at first use, as node).
  let weakListenersState = null;
  // The resource keeps the callback alive now that the listener is weak.
  let objectToWeakListenerMap = null;
  function weakListeners() {
    weakListenersState ??= new FinalizationRegistry(
      ({ eventTarget, listener, eventType }) => eventTarget.deref()?.[kRemoveWeakListenerHelper](eventType, listener),
    );
    objectToWeakListenerMap ??= new WeakMap();
    return { registry: weakListenersState, map: objectToWeakListenerMap };
  }

  const kFlagOnce = 1 << 0;
  const kFlagCapture = 1 << 1;
  const kFlagPassive = 1 << 2;
  const kFlagNodeStyle = 1 << 3;
  const kFlagWeak = 1 << 4;
  const kFlagRemoved = 1 << 5;
  const kFlagResistStopPropagation = 1 << 6;

  // The listeners of an EventTarget are a linked list per type. A listener is the pair
  // [handler, capture]: there is no capture or bubbling here, but the pair is the spec's key.
  class Listener {
    constructor(eventTarget, eventType, previous, listener, once, capture, passive,
                isNodeStyleListener, weak, resistStopPropagation) {
      this.next = undefined;
      if (previous !== undefined)
        previous.next = this;
      this.previous = previous;
      this.listener = listener;

      let flags = 0b0;
      if (once)
        flags |= kFlagOnce;
      if (capture)
        flags |= kFlagCapture;
      if (passive)
        flags |= kFlagPassive;
      if (isNodeStyleListener)
        flags |= kFlagNodeStyle;
      if (weak)
        flags |= kFlagWeak;
      if (resistStopPropagation)
        flags |= kFlagResistStopPropagation;
      this.flags = flags;

      this.removed = false;

      if (this.weak) {
        this.callback = new WeakRef(listener);
        weakListeners().registry.register(listener, {
          __proto__: null,
          // A weak ref, so the listener does not keep the eventTarget alive.
          eventTarget: new WeakRef(eventTarget),
          listener: this,
          eventType,
        }, this);
        // Only a WeakRef to the retainer: the list keeps each Listener alive while it is
        // registered, so a strong reference would keep the retainer (and the listener) alive.
        this.weakKeyRef = new WeakRef(weak);
        let retained = weakListeners().map.get(weak);
        if (retained === undefined) {
          retained = new Set();
          weakListeners().map.set(weak, retained);
        }
        retained.add(listener);
        this.listener = this.callback;
      } else if (typeof listener === 'function') {
        this.callback = listener;
        this.listener = listener;
      } else {
        this.callback = async (...args) => {
          if (listener.handleEvent)
            await ReflectApply(listener.handleEvent, listener, args);
        };
        this.listener = listener;
      }
    }

    get once() {
      return Boolean(this.flags & kFlagOnce);
    }
    get capture() {
      return Boolean(this.flags & kFlagCapture);
    }
    get passive() {
      return Boolean(this.flags & kFlagPassive);
    }
    get isNodeStyleListener() {
      return Boolean(this.flags & kFlagNodeStyle);
    }
    get weak() {
      return Boolean(this.flags & kFlagWeak);
    }
    get resistStopPropagation() {
      return Boolean(this.flags & kFlagResistStopPropagation);
    }
    get removed() {
      return Boolean(this.flags & kFlagRemoved);
    }
    set removed(value) {
      if (value)
        this.flags |= kFlagRemoved;
      else
        this.flags &= ~kFlagRemoved;
    }

    same(listener, capture) {
      const myListener = this.weak ? this.listener.deref() : this.listener;
      return myListener === listener && this.capture === capture;
    }

    remove() {
      if (this.previous !== undefined)
        this.previous.next = this.next;
      if (this.next !== undefined)
        this.next.previous = this.previous;
      this.removed = true;
      if (this.weak) {
        weakListeners().registry.unregister(this);
        const weakKey = this.weakKeyRef?.deref();
        const listener = this.callback?.deref();
        if (weakKey !== undefined && listener !== undefined) {
          const retained = weakListeners().map.get(weakKey);
          if (retained !== undefined) {
            retained.delete(listener);
            if (retained.size === 0)
              weakListeners().map.delete(weakKey);
          }
        }
      }
    }
  }

  function initEventTarget(self) {
    self[kEvents] = undefined;
    self[kMaxEventTargetListeners] = EventEmitter.defaultMaxListeners;
    self[kMaxEventTargetListenersWarned] = false;
    self[kHandlers] = undefined;
  }

  function getEventsMap(self) {
    if (self[kEvents] === undefined)
      self[kEvents] = new Map();
    return self[kEvents];
  }

  class EventTarget {
    // The test of isEventTarget. A well-known symbol, as EventTarget can be used across realms
    // (node PR #33661).
    static [kIsEventTarget] = true;

    constructor() {
      initEventTarget(this);
    }

    [kNewListener](size, type, listener, once, capture, passive, weak) {
      if (this[kMaxEventTargetListeners] > 0 &&
          size > this[kMaxEventTargetListeners] &&
          !this[kMaxEventTargetListenersWarned]) {
        this[kMaxEventTargetListenersWarned] = true;
        // No error code: it is a warning.
        const w = new Error('Possible EventTarget memory leak detected. ' +
                            `${size} ${type} listeners ` +
                            `added to ${inspect(this, { depth: -1 })}. MaxListeners is ${this[kMaxEventTargetListeners]}. Use ` +
                            'events.setMaxListeners() to increase limit');
        w.name = 'MaxListenersExceededWarning';
        w.target = this;
        w.type = type;
        w.count = size;
        n.process().emitWarning(w);
      }
    }
    [kRemoveListener](size, type, listener, capture) {}

    addEventListener(type, listener, options = kEmptyObject) {
      if (!isEventTarget(this))
        throw new ERR_INVALID_THIS('EventTarget');
      if (arguments.length < 2)
        throw new ERR_MISSING_ARGS('type', 'listener');

      let once = false;
      let capture = false;
      let passive = false;
      let isNodeStyleListener = false;
      let weak = false;
      let resistStopPropagation = false;

      if (options !== kEmptyObject) {
        // The options come before the listener check: the spec runs their getters first.
        options = validateEventListenerOptions(options);

        once = options.once;
        capture = options.capture;
        passive = options.passive;
        isNodeStyleListener = options.isNodeStyleListener;
        weak = options.weak;
        resistStopPropagation = options.resistStopPropagation;

        const signal = options.signal;

        validateAbortSignal(signal, 'options.signal');

        if (signal) {
          if (signal.aborted) {
            return;
          }
          signal.addEventListener('abort', () => {
            this.removeEventListener(type, listener, options);
          }, { __proto__: null, once: true, [kWeakHandler]: this, [kResistStopPropagation]: true });
        }
      }

      if (!validateEventListener(listener)) {
        // The DOM allows undefined as the second argument. No error code: it is a warning.
        const w = new Error(`addEventListener called with ${listener}` +
                            ' which has no effect.');
        w.name = 'AddEventListenerArgumentTypeWarning';
        w.target = this;
        w.type = type;
        n.process().emitWarning(w);
        return;
      }

      type = DOMString(type);

      const eventsMap = getEventsMap(this);
      let root = eventsMap.get(type);

      if (root === undefined) {
        root = { size: 1, next: undefined, resistStopPropagation: Boolean(resistStopPropagation) };
        // The first handler of the list.
        new Listener(this, type, root, listener, once, capture, passive,
                     isNodeStyleListener, weak, resistStopPropagation);
        this[kNewListener](
          root.size,
          type,
          listener,
          once,
          capture,
          passive,
          weak);
        eventsMap.set(type, root);
        return;
      }

      let handler = root.next;
      let previous = root;

      // Walk the list to find a match.
      while (handler !== undefined && !handler.same(listener, capture)) {
        previous = handler;
        handler = handler.next;
      }

      if (handler !== undefined) { // A duplicate: ignored.
        return;
      }

      new Listener(this, type, previous, listener, once, capture, passive,
                   isNodeStyleListener, weak, resistStopPropagation);
      root.size++;
      root.resistStopPropagation ||= Boolean(resistStopPropagation);
      this[kNewListener](root.size, type, listener, once, capture, passive, weak);
    }

    removeEventListener(type, listener, options = kEmptyObject) {
      if (!isEventTarget(this))
        throw new ERR_INVALID_THIS('EventTarget');
      if (arguments.length < 2)
        throw new ERR_MISSING_ARGS('type', 'listener');
      if (!validateEventListener(listener))
        return;

      type = DOMString(type);
      const capture = options?.capture === true;

      if (this[kEvents] === undefined)
        return;

      const root = this[kEvents].get(type);
      if (root === undefined || root.next === undefined)
        return;

      let handler = root.next;
      while (handler !== undefined) {
        if (handler.same(listener, capture)) {
          handler.remove();
          root.size--;
          if (root.size === 0)
            this[kEvents].delete(type);
          this[kRemoveListener](root.size, type, listener, capture);
          break;
        }
        handler = handler.next;
      }
    }

    [kRemoveWeakListenerHelper](type, listener) {
      if (this[kEvents] === undefined)
        return;

      const root = this[kEvents].get(type);
      if (root === undefined || root.next === undefined)
        return;

      const capture = listener.capture === true;

      let handler = root.next;
      while (handler !== undefined) {
        if (handler === listener) {
          handler.remove();
          root.size--;
          if (root.size === 0)
            this[kEvents].delete(type);
          // The listener was collected: undefined goes as the listener.
          this[kRemoveListener](root.size, type, undefined, capture);
          break;
        }
        handler = handler.next;
      }
    }

    dispatchEvent(event) {
      if (!isEventTarget(this))
        throw new ERR_INVALID_THIS('EventTarget');
      if (arguments.length < 1)
        throw new ERR_MISSING_ARGS('event');

      if (!(event instanceof Event))
        throw new ERR_INVALID_ARG_TYPE('event', 'Event', event);

      if (event[kIsBeingDispatched])
        throw new ERR_EVENT_RECURSION(event.type);

      this[kHybridDispatch](event, event.type, event);
      return event.defaultPrevented !== true;
    }

    [kHybridDispatch](nodeValue, type, event) {
      if (event !== undefined) {
        event[kTarget] = this;
        event[kIsBeingDispatched] = true;
      }

      const root = this[kEvents]?.get(type);
      if (root === undefined || root.next === undefined) {
        if (event !== undefined)
          event[kIsBeingDispatched] = false;
        return true;
      }

      let handler = root.next;
      let next;

      while (handler !== undefined &&
             (root.resistStopPropagation || handler.passive || event?.[kStop] !== true)) {
        // Keep the next item: this step can remove the current one.
        next = handler.next;

        if (handler.removed || (event?.[kStop] === true && !handler.resistStopPropagation)) {
          // A listener removed while the handlers run (removeEventListener in a listener), or
          // stopImmediatePropagation() for a listener without resistStopPropagation.
          handler = next;
          continue;
        }
        if (handler.once) {
          handler.remove();
          root.size--;
          const { listener, capture } = handler;
          this[kRemoveListener](root.size, type, listener, capture);
        }

        let arg;
        try {
          if (handler.isNodeStyleListener) {
            arg = nodeValue;
          } else {
            if (event === undefined) {
              event = this[kCreateEvent](nodeValue, type);
              event[kTarget] = this;
              event[kIsBeingDispatched] = true;
            }
            arg = event;
          }
          const callback = handler.weak ?
            handler.callback.deref() : handler.callback;
          let result;
          if (callback) {
            if (handler.passive && !handler.isNodeStyleListener) {
              arg[kInPassiveListener] = true;
            }
            result = ReflectApply(callback, this, [arg]);
            if (!handler.isNodeStyleListener) {
              arg[kIsBeingDispatched] = false;
            }
          }
          if (result !== undefined && result !== null)
            addCatch(result);
        } catch (err) {
          emitUncaughtException(err);
        } finally {
          if (arg?.[kInPassiveListener])
            arg[kInPassiveListener] = false;
        }

        handler = next;
      }

      if (event !== undefined)
        event[kIsBeingDispatched] = false;
    }

    [kCreateEvent](nodeValue, type) {
      return new CustomEvent(type, { detail: nodeValue });
    }
    [customInspectSymbol](depth, options) {
      const name = this.constructor.name;
      if (depth < 0)
        return name;

      const opts = Object.assign({}, options, {
        depth: Number.isInteger(options.depth) ? options.depth - 1 : options.depth,
      });

      return `${name} ${inspect({}, opts)}`;
    }
  }

  Object.defineProperties(EventTarget.prototype, {
    addEventListener: kEnumerableProperty,
    removeEventListener: kEnumerableProperty,
    dispatchEvent: kEnumerableProperty,
    [Symbol.toStringTag]: {
      __proto__: null,
      writable: false,
      enumerable: false,
      configurable: true,
      value: 'EventTarget',
    },
  });

  function initNodeEventTarget(self) {
    initEventTarget(self);
  }

  class NodeEventTarget extends EventTarget {
    static [kIsNodeEventTarget] = true;
    static defaultMaxListeners = 10;

    constructor() {
      super();
      initNodeEventTarget(this);
    }

    setMaxListeners(n) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      EventEmitter.setMaxListeners(n, this);
    }

    getMaxListeners() {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      return this[kMaxEventTargetListeners];
    }

    eventNames() {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      if (this[kEvents] === undefined)
        return [];
      return Array.from(this[kEvents].keys());
    }

    listenerCount(type) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      if (this[kEvents] === undefined)
        return 0;
      const root = this[kEvents].get(String(type));
      return root !== undefined ? root.size : 0;
    }

    off(type, listener, options) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      this.removeEventListener(type, listener, options);
      return this;
    }

    removeListener(type, listener, options) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      this.removeEventListener(type, listener, options);
      return this;
    }

    on(type, listener) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      this.addEventListener(type, listener, { [kIsNodeStyleListener]: true });
      return this;
    }

    addListener(type, listener) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      this.addEventListener(type, listener, { [kIsNodeStyleListener]: true });
      return this;
    }

    emit(type, arg) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      validateString(type, 'type');
      const hadListeners = this.listenerCount(type) > 0;
      this[kHybridDispatch](arg, type);
      return hadListeners;
    }

    once(type, listener) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      this.addEventListener(type, listener,
                            { once: true, [kIsNodeStyleListener]: true });
      return this;
    }

    removeAllListeners(type) {
      if (!isNodeEventTarget(this))
        throw new ERR_INVALID_THIS('NodeEventTarget');
      if (this[kEvents] === undefined)
        return this;
      if (type !== undefined)
        this[kEvents].delete(String(type));
      else
        this[kEvents].clear();

      return this;
    }
  }

  Object.defineProperties(NodeEventTarget.prototype, {
    setMaxListeners: kEnumerableProperty,
    getMaxListeners: kEnumerableProperty,
    eventNames: kEnumerableProperty,
    listenerCount: kEnumerableProperty,
    off: kEnumerableProperty,
    removeListener: kEnumerableProperty,
    on: kEnumerableProperty,
    addListener: kEnumerableProperty,
    once: kEnumerableProperty,
    emit: kEnumerableProperty,
    removeAllListeners: kEnumerableProperty,
  });

  // The EventTarget API.

  function validateEventListener(listener) {
    if (typeof listener === 'function' ||
        typeof listener?.handleEvent === 'function') {
      return true;
    }

    if (listener == null)
      return false;

    if (typeof listener === 'object') {
      // handleEvent is read at dispatch time.
      return true;
    }

    throw new ERR_INVALID_ARG_TYPE('listener', 'EventListener', listener);
  }

  function validateEventListenerOptions(options) {
    if (typeof options === 'boolean')
      return { capture: options };

    if (options === null)
      return kEmptyObject;
    validateObject(options, 'options', kValidateObjectAllowObjects);
    return {
      once: Boolean(options.once),
      capture: Boolean(options.capture),
      passive: Boolean(options.passive),
      signal: options.signal,
      weak: options[kWeakHandler],
      resistStopPropagation: options[kResistStopPropagation] ?? false,
      isNodeStyleListener: Boolean(options[kIsNodeStyleListener]),
    };
  }

  // node: a test of whether the argument is an event target. Not fool-proof
  // (`isEventTarget({ constructor: EventTarget })` is true); a compromise (node PR #33661).
  function isEventTarget(obj) {
    return obj?.constructor?.[kIsEventTarget];
  }

  function isNodeEventTarget(obj) {
    return obj?.constructor?.[kIsNodeEventTarget];
  }

  function addCatch(promise) {
    const then = promise.then;
    if (typeof then === 'function') {
      ReflectApply(then, promise, [undefined, function(err) {
        // Reported through nextTick, so this promise gets no follow-up rejection.
        emitUncaughtException(err);
      }]);
    }
  }

  // node: a listener's throw is an uncaught exception on the next tick (the process
  // 'uncaughtException' rule of node/lib/process.js and turn.rs).
  function emitUncaughtException(err) {
    n.process().nextTick(() => { throw err; });
  }

  function makeEventHandler(handler) {
    // Event handlers run in the order in which they were first set (node PR #35949).
    function eventHandler(...args) {
      if (typeof eventHandler.handler !== 'function') {
        return;
      }
      return ReflectApply(eventHandler.handler, this, args);
    }
    eventHandler.handler = handler;
    return eventHandler;
  }

  function defineEventHandler(emitter, name, event = name) {
    // The event handlers of the HTML standard: the `on${name}` attributes.
    const propName = `on${name}`;
    function get() {
      validateThisInternalField(this, kHandlers, 'EventTarget');
      return this[kHandlers]?.get(event)?.handler ?? null;
    }
    Object.defineProperty(get, 'name', {
      __proto__: null,
      value: `get ${propName}`,
    });

    function set(value) {
      validateThisInternalField(this, kHandlers, 'EventTarget');
      if (this[kHandlers] === undefined)
        this[kHandlers] = new Map();
      let wrappedHandler = this[kHandlers].get(event);
      if (wrappedHandler) {
        const eventsMap = getEventsMap(this);
        if (typeof wrappedHandler.handler === 'function') {
          const root = eventsMap.get(event);
          if (root !== undefined) {
            root.size--;
            this[kRemoveListener](root.size, event, wrappedHandler.handler, false);
          }
        }
        wrappedHandler.handler = value;
        if (typeof wrappedHandler.handler === 'function') {
          const root = eventsMap.get(event);
          if (root !== undefined) {
            root.size++;
            this[kNewListener](root.size, event, value, false, false, false, false);
          } else {
            // The wrapper left kEvents (removeEventListener): it goes back, so the handler runs.
            this.addEventListener(event, wrappedHandler);
          }
        }
      } else {
        wrappedHandler = makeEventHandler(value);
        this.addEventListener(event, wrappedHandler);
      }
      this[kHandlers].set(event, wrappedHandler);
    }
    Object.defineProperty(set, 'name', {
      __proto__: null,
      value: `set ${propName}`,
    });

    Object.defineProperty(emitter, propName, {
      __proto__: null,
      get,
      set,
      configurable: true,
      enumerable: true,
    });
  }

  return {
    __proto__: null,
    Event,
    CustomEvent,
    EventTarget,
    NodeEventTarget,
    defineEventHandler,
    initEventTarget,
    initNodeEventTarget,
    kCreateEvent,
    kNewListener,
    kTrustEvent,
    kRemoveListener,
    kEvents,
    kWeakHandler,
    kResistStopPropagation,
    isEventTarget,
  };
})
