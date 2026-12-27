// Ported for ep9 from Node.js lib/internal/worker/io.js (the set-up of the MessagePort prototype,
// setupPortReferencing, receiveMessageOnPort, BroadcastChannel) and
// lib/internal/per_context/messageport.js (emitMessage), read from the sources of node v24.22.1
// (the e2e reference node). MIT (THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no primordials and no internal modules; the native half (node's MessagePort and
// MessageChannel of src/node_messaging.cc) is node/worker_threads.rs; the streams for the stdio
// of a Worker are not here (lib/worker_process.js); the file is one function expression.
//
// The completion value is a function (n) -> { BroadcastChannel, receiveMessageOnPort,
// setupPortReferencing, init, emit, closed, warn }. node/worker_threads.rs calls it once, at the first
// use of node:worker_threads or of one of the 3 lazy globals. n holds:
//   MessagePort                       the native class: its prototype has postMessage and start
//   ref() unref() hasRef() close()    native methods, called with a port as `this`; hasRef gives
//                                     undefined for a closed port
//   stop(port)                        the messages wait (node's stopMessagePort)
//   receive(port)                     { message }, or undefined when there is no message
//   broadcast(name)                   a port in the group of this name
//   load(id) errors() process() inspect(value, options)
(function (n) {
  'use strict';

  const {
    Event,
    EventTarget,
    NodeEventTarget,
    defineEventHandler,
    initNodeEventTarget,
    kCreateEvent,
    kNewListener,
    kRemoveListener,
  } = n.load('ep9:event_target');
  const {
    codes: {
      ERR_INVALID_THIS,
      ERR_MISSING_ARGS,
    },
    kEnumerableProperty,
  } = n.errors();
  const { MessagePort, inspect } = n;
  const ReflectApply = Reflect.apply;

  const customInspectSymbol = Symbol.for('nodejs.util.inspect.custom');
  const handleOnCloseSymbol = Symbol('handle_onclose');
  const onInitSymbol = Symbol('oninit');
  const kHandle = Symbol('kHandle');
  const kName = Symbol('kName');
  const kOnMessage = Symbol('kOnMessage');
  const kOnMessageError = Symbol('kOnMessageError');
  const kCurrentlyReceivingPorts = Symbol.for('nodejs.internal.kCurrentlyReceivingPorts');
  const kHybridDispatch = Symbol.for('nodejs.internal.kHybridDispatch');
  const kType = Symbol('kType');

  // createFastMessageEvent skips webidl argument validation when the arguments
  // passed are known to be valid.
  let fastCreateMessageEvent;
  function lazyMessageEvent(type, init) {
    fastCreateMessageEvent ??= n.load('ep9:message_event').createFastMessageEvent;
    return fastCreateMessageEvent(type, init);
  }

  // node: the methods as they are before user code can change them.
  const { start } = MessagePort.prototype;
  const { ref, unref, hasRef, close: nativeClose } = n;
  // Set up the new inheritance chain.
  Object.setPrototypeOf(MessagePort, NodeEventTarget);
  Object.setPrototypeOf(MessagePort.prototype, NodeEventTarget.prototype);
  MessagePort.prototype.ref = ref;
  MessagePort.prototype.unref = unref;
  MessagePort.prototype.hasRef = function() {
    return !!ReflectApply(hasRef, this, []);
  };
  Object.defineProperty(MessagePort.prototype.hasRef, 'name', { value: 'hasRef' });

  const originalCreateEvent = EventTarget.prototype[kCreateEvent];
  Object.defineProperty(
    MessagePort.prototype,
    kCreateEvent,
    {
      __proto__: null,
      value: Object.defineProperty(function(data, type) {
        if (type !== 'message' && type !== 'messageerror') {
          return ReflectApply(originalCreateEvent, this, arguments);
        }
        const ports = this[kCurrentlyReceivingPorts];
        this[kCurrentlyReceivingPorts] = undefined;
        return lazyMessageEvent(type, { data, ports });
      }, 'name', { value: '[kCreateEvent]', configurable: true }),
      configurable: false,
      writable: false,
      enumerable: false,
    });

  // This is called for each new port.
  function oninit() {
    initNodeEventTarget(this);
    setupPortReferencing(this, this, 'message');
    this[kCurrentlyReceivingPorts] = undefined;
  }

  defineEventHandler(MessagePort.prototype, 'message');
  defineEventHandler(MessagePort.prototype, 'messageerror');

  Object.defineProperty(MessagePort.prototype, onInitSymbol, {
    __proto__: null,
    enumerable: true,
    writable: false,
    value: oninit,
  });

  class MessagePortCloseEvent extends Event {
    constructor() {
      super('close');
    }
  }

  // This is called after the loop handle of the port has been closed.
  function onclose() {
    this.dispatchEvent(new MessagePortCloseEvent());
  }

  Object.defineProperty(MessagePort.prototype, handleOnCloseSymbol, {
    __proto__: null,
    enumerable: false,
    writable: false,
    value: onclose,
  });

  MessagePort.prototype.close = function close(cb) {
    if (typeof cb === 'function')
      this.once('close', cb);
    ReflectApply(nativeClose, this, []);
  };

  Object.defineProperty(MessagePort.prototype, customInspectSymbol, {
    __proto__: null,
    enumerable: false,
    writable: false,
    value: function inspect() {
      let ref;
      try {
        // This may throw when `this` does not refer to a native object,
        // e.g. when accessing the prototype directly.
        ref = ReflectApply(hasRef, this, []);
      } catch { return this; }
      return Object.assign({ __proto__: MessagePort.prototype },
                           ref === undefined ? {
                             active: false,
                           } : {
                             active: true,
                             refed: ref,
                           },
                           this);
    },
  });

  function setupPortReferencing(port, eventEmitter, eventName) {
    // Keep track of whether there are any workerMessage listeners:
    // If there are some, ref() the channel so it keeps the event loop alive.
    // If there are none or all are removed, unref() the channel so the worker
    // can shutdown gracefully.
    port.unref();
    eventEmitter.on('newListener', function(name) {
      if (name === eventName) newListener(eventEmitter.listenerCount(name));
    });
    eventEmitter.on('removeListener', function(name) {
      if (name === eventName) removeListener(eventEmitter.listenerCount(name));
    });
    const origNewListener = eventEmitter[kNewListener];
    setOwnProperty(eventEmitter, kNewListener, function(size, type, ...args) {
      if (type === eventName) newListener(size - 1);
      return ReflectApply(origNewListener, this, arguments);
    });
    const origRemoveListener = eventEmitter[kRemoveListener];
    setOwnProperty(eventEmitter, kRemoveListener, function(size, type, ...args) {
      if (type === eventName) removeListener(size);
      return ReflectApply(origRemoveListener, this, arguments);
    });

    function newListener(size) {
      if (size === 0) {
        port.ref();
        ReflectApply(start, port, []);
      }
    }

    function removeListener(size) {
      if (size === 0) {
        n.stop(port);
        port.unref();
      }
    }
  }

  // lib/internal/util.js setOwnProperty.
  function setOwnProperty(target, propertyKey, value) {
    return Object.defineProperty(target, propertyKey, {
      __proto__: null,
      configurable: true,
      enumerable: true,
      value,
      writable: true,
    });
  }

  function receiveMessageOnPort(port) {
    return n.receive(port?.[kHandle] ?? port);
  }

  function onMessageEvent(type, data) {
    this.dispatchEvent(lazyMessageEvent(type, { data }));
  }

  function isBroadcastChannel(value) {
    return value?.[kType] === 'BroadcastChannel';
  }

  function domException(message, name) {
    const { DOMException } = n.load('ep9:domexception');
    return new DOMException(message, name);
  }

  class BroadcastChannel extends EventTarget {
    constructor(name) {
      if (arguments.length === 0)
        throw new ERR_MISSING_ARGS('name');
      super();
      this[kType] = 'BroadcastChannel';
      this[kName] = `${name}`;
      this[kHandle] = n.broadcast(this[kName]);
      this[kOnMessage] = onMessageEvent.bind(this, 'message');
      this[kOnMessageError] = onMessageEvent.bind(this, 'messageerror');
      this[kHandle].on('message', this[kOnMessage]);
      this[kHandle].on('messageerror', this[kOnMessageError]);
    }

    [customInspectSymbol](depth, options) {
      if (!isBroadcastChannel(this))
        throw new ERR_INVALID_THIS('BroadcastChannel');
      if (depth < 0)
        return 'BroadcastChannel';

      const opts = {
        ...options,
        depth: options.depth == null ? null : options.depth - 1,
      };

      return `BroadcastChannel ${inspect({
        name: this[kName],
        active: this[kHandle] !== undefined,
      }, opts)}`;
    }

    get name() {
      if (!isBroadcastChannel(this))
        throw new ERR_INVALID_THIS('BroadcastChannel');
      return this[kName];
    }

    close() {
      if (!isBroadcastChannel(this))
        throw new ERR_INVALID_THIS('BroadcastChannel');
      if (this[kHandle] === undefined)
        return;
      this[kHandle].off('message', this[kOnMessage]);
      this[kHandle].off('messageerror', this[kOnMessageError]);
      this[kOnMessage] = undefined;
      this[kOnMessageError] = undefined;
      this[kHandle].close();
      this[kHandle] = undefined;
    }

    postMessage(message) {
      if (!isBroadcastChannel(this))
        throw new ERR_INVALID_THIS('BroadcastChannel');
      if (arguments.length === 0)
        throw new ERR_MISSING_ARGS('message');
      if (this[kHandle] === undefined)
        throw domException('BroadcastChannel is closed.', 'InvalidStateError');
      if (this[kHandle].postMessage(message) === undefined)
        throw domException('Message could not be posted.');
    }

    // The ref() method is Node.js specific and not part of the standard
    // BroadcastChannel API definition. Typically we shouldn't extend Web
    // Platform APIs with Node.js specific methods but ref and unref
    // are a bit special.
    ref() {
      if (!isBroadcastChannel(this))
        throw new ERR_INVALID_THIS('BroadcastChannel');
      if (this[kHandle])
        this[kHandle].ref();
      return this;
    }

    // The unref() method is Node.js specific and not part of the standard
    // BroadcastChannel API definition. Typically we shouldn't extend Web
    // Platform APIs with Node.js specific methods but ref and unref
    // are a bit special.
    unref() {
      if (!isBroadcastChannel(this))
        throw new ERR_INVALID_THIS('BroadcastChannel');
      if (this[kHandle])
        this[kHandle].unref();
      return this;
    }
  }

  Object.defineProperties(BroadcastChannel.prototype, {
    name: kEnumerableProperty,
    close: kEnumerableProperty,
    postMessage: kEnumerableProperty,
  });

  defineEventHandler(BroadcastChannel.prototype, 'message');
  defineEventHandler(BroadcastChannel.prototype, 'messageerror');

  // lib/internal/per_context/messageport.js: the event of a port with no EventTarget.
  class MessageEvent {
    constructor(data, target, type, ports) {
      this.data = data;
      this.target = target;
      this.type = type;
      this.ports = ports ?? [];
    }
  }

  // emitMessage: the callback of one message.
  function emit(port, data, ports, isError) {
    const type = isError ? 'messageerror' : 'message';
    if (typeof port[kHybridDispatch] === 'function') {
      port[kCurrentlyReceivingPorts] = ports;
      try {
        port[kHybridDispatch](data, type, undefined);
      } finally {
        port[kCurrentlyReceivingPorts] = undefined;
      }
      return;
    }

    const event = new MessageEvent(data, port, type, ports);
    if (type === 'message') {
      if (typeof port.onmessage === 'function')
        port.onmessage(event);
    } else {
      // eslint-disable-next-line no-lonely-if
      if (typeof port.onmessageerror === 'function')
        port.onmessageerror(event);
    }
  }

  return {
    __proto__: null,
    BroadcastChannel,
    receiveMessageOnPort,
    setupPortReferencing,
    init(port) {
      ReflectApply(oninit, port, []);
    },
    emit,
    // HandleWrap::OnClose: the callback of a closed port, if it (still) has one.
    closed(port) {
      if (handleOnCloseSymbol in port) port[handleOnCloseSymbol]();
    },
    warn(text) {
      n.process().emitWarning(text);
    },
  };
})
