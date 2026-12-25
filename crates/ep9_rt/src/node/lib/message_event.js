// MIT License
//
// Copyright (c) Matteo Collina and Undici contributors
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

// Ported for ep9 from undici lib/web/websocket/events.js (the MessageEvent class, its
// MessageEventInit converter and createFastMessageEvent) and lib/web/webidl/index.js (the
// converters and checks that MessageEvent uses), as bundled in node v24.22.1
// (lib/internal/deps/undici/undici.js, undici 7.30.1; node's global MessageEvent is this
// class). THIRD-PARTY-LICENSE, "undici".
// ep9 changes: only the parts that MessageEvent uses; `util.inspect` is the host function
// n.inspect; the file is one function expression; esbuild's `__name` helper is written out.
// The MessagePort test is the `setMessagePort` hook below: node/worker_threads.rs gives the class
// when it is made (until then no value is a MessagePort, so a `source` other than null and a
// `ports` list that is not empty throw as in node with a non-port value). The mark of
// markAsUncloneable is `isMessageEvent` below: the clone asks it.
//
// MessageEvent for ep9_rt (map M4 W6 piece P2 EVT). The completion value is a function
// (Event, n) -> { MessageEvent, createFastMessageEvent, isMessageEvent, setMessagePort };
// node/event_target.rs calls it once and keeps the record in K.mods["ep9:message_event"].
(function (Event, n) {
  'use strict';

  const kConstruct = Symbol('constructable');
  const FunctionPrototypeSymbolHasInstance = Function.call.bind(Function.prototype[Symbol.hasInstance]);
  const kEnumerableProperty = { enumerable: true };

  // The MessagePort class, or undefined.
  let MessagePortClass;

  const webidl = {
    converters: {},
    util: {},
    errors: {},
    is: {},
  };

  webidl.errors.exception = function (message) {
    return new TypeError(`${message.header}: ${message.message}`);
  };

  webidl.brandCheck = function (V, I) {
    if (!FunctionPrototypeSymbolHasInstance(I, V)) {
      const err = new TypeError('Illegal invocation');
      err.code = 'ERR_INVALID_THIS';
      throw err;
    }
  };

  webidl.argumentLengthCheck = function ({ length }, min, ctx) {
    if (length < min) {
      throw webidl.errors.exception({
        message: `${min} argument${min !== 1 ? 's' : ''} required, but${length ? ' only' : ''} ${length} found.`,
        header: ctx,
      });
    }
  };

  webidl.util.isObject = function (V) {
    return (typeof V === 'object' && V !== null) || typeof V === 'function';
  };

  webidl.util.Stringify = function (V) {
    switch (typeof V) {
      case 'symbol':
        return `Symbol(${V.description})`;
      case 'object':
      case 'function':
        if (V === null) return `${V}`;
        return n.inspect(V, 2);
      case 'string':
        return `"${V}"`;
      case 'bigint':
        return `${V}n`;
      default:
        return `${V}`;
    }
  };

  webidl.sequenceConverter = function (converter) {
    return (V, prefix, argument, Iterable) => {
      if (!webidl.util.isObject(V)) {
        throw webidl.errors.exception({
          header: prefix,
          message: `${argument} (${webidl.util.Stringify(V)}) is not iterable.`,
        });
      }
      const method = typeof Iterable === 'function' ? Iterable() : V?.[Symbol.iterator]?.();
      const seq = [];
      let index = 0;
      if (method === undefined || typeof method.next !== 'function') {
        throw webidl.errors.exception({
          header: prefix,
          message: `${argument} is not iterable.`,
        });
      }
      while (true) {
        const { done, value } = method.next();
        if (done) {
          break;
        }
        seq.push(converter(value, prefix, `${argument}[${index++}]`));
      }
      return seq;
    };
  };

  webidl.interfaceConverter = function (TypeCheck, name) {
    return (V, prefix, argument) => {
      if (!TypeCheck(V)) {
        throw webidl.errors.exception({
          header: prefix,
          message: `Expected ${argument} ("${webidl.util.Stringify(V)}") to be an instance of ${name}.`,
        });
      }
      return V;
    };
  };

  webidl.dictionaryConverter = function (converters) {
    converters.sort((a, b) => (a.key > b.key) - (a.key < b.key));
    return (dictionary, prefix, argument) => {
      const dict = {};
      if (dictionary != null && !webidl.util.isObject(dictionary)) {
        throw webidl.errors.exception({
          header: prefix,
          message: `Expected ${dictionary} to be one of: Null, Undefined, Object.`,
        });
      }
      for (const options of converters) {
        const { key, defaultValue, required, converter } = options;
        if (required === true) {
          if (dictionary == null || !Object.hasOwn(dictionary, key)) {
            throw webidl.errors.exception({
              header: prefix,
              message: `Missing required key "${key}".`,
            });
          }
        }
        let value = dictionary?.[key];
        const hasDefault = defaultValue !== undefined;
        if (hasDefault && value === undefined) {
          value = defaultValue();
        }
        if (required || hasDefault || value !== undefined) {
          value = converter(value, prefix, `${argument}.${key}`);
          dict[key] = value;
        }
      }
      return dict;
    };
  };

  webidl.nullableConverter = function (converter) {
    return (V, prefix, argument) => {
      if (V === null) {
        return V;
      }
      return converter(V, prefix, argument);
    };
  };

  webidl.is.MessagePort = function (V) {
    return MessagePortClass !== undefined && FunctionPrototypeSymbolHasInstance(MessagePortClass, V);
  };

  webidl.converters.DOMString = function (V, prefix, argument) {
    if (typeof V === 'symbol') {
      throw webidl.errors.exception({
        header: prefix,
        message: `${argument} is a symbol, which cannot be converted to a DOMString.`,
      });
    }
    return String(V);
  };

  webidl.converters.USVString = function (value) {
    if (typeof value === 'string') {
      return value.toWellFormed();
    }
    return `${value}`.toWellFormed();
  };

  webidl.converters.boolean = function (V) {
    return Boolean(V);
  };

  webidl.converters.any = function (V) {
    return V;
  };

  // node marks each MessageEvent as not cloneable here (see isMessageEvent).
  webidl.util.markAsUncloneable = () => {};

  // The bundle's form (esbuild): the class binding is `_MessageEvent` (the name in the "cannot
  // be invoked without 'new'" message), and a static block sets `name` to "MessageEvent".
  const MessageEvent = class _MessageEvent extends Event {
    static {
      Object.defineProperty(this, 'name', { value: 'MessageEvent', configurable: true });
    }

    #eventInit;

    constructor(type, eventInitDict = {}) {
      if (type === kConstruct) {
        super(arguments[1], arguments[2]);
        webidl.util.markAsUncloneable(this);
        return;
      }
      const prefix = 'MessageEvent constructor';
      webidl.argumentLengthCheck(arguments, 1, prefix);
      type = webidl.converters.DOMString(type, prefix, 'type');
      eventInitDict = webidl.converters.MessageEventInit(eventInitDict, prefix, 'eventInitDict');
      super(type, eventInitDict);
      this.#eventInit = eventInitDict;
      webidl.util.markAsUncloneable(this);
    }

    get data() {
      webidl.brandCheck(this, MessageEvent);
      return this.#eventInit.data;
    }

    get origin() {
      webidl.brandCheck(this, MessageEvent);
      return this.#eventInit.origin;
    }

    get lastEventId() {
      webidl.brandCheck(this, MessageEvent);
      return this.#eventInit.lastEventId;
    }

    get source() {
      webidl.brandCheck(this, MessageEvent);
      return this.#eventInit.source;
    }

    get ports() {
      webidl.brandCheck(this, MessageEvent);
      if (!Object.isFrozen(this.#eventInit.ports)) {
        Object.freeze(this.#eventInit.ports);
      }
      return this.#eventInit.ports;
    }

    initMessageEvent(type, bubbles = false, cancelable = false, data = null, origin = '', lastEventId = '', source = null, ports = []) {
      webidl.brandCheck(this, MessageEvent);
      webidl.argumentLengthCheck(arguments, 1, 'MessageEvent.initMessageEvent');
      return new MessageEvent(type, {
        bubbles,
        cancelable,
        data,
        origin,
        lastEventId,
        source,
        ports,
      });
    }

    static createFastMessageEvent(type, init) {
      const messageEvent = new MessageEvent(kConstruct, type, init);
      messageEvent.#eventInit = init;
      messageEvent.#eventInit.data ??= null;
      messageEvent.#eventInit.origin ??= '';
      messageEvent.#eventInit.lastEventId ??= '';
      messageEvent.#eventInit.source ??= null;
      messageEvent.#eventInit.ports ??= [];
      return messageEvent;
    }

    static isMessageEvent(value) {
      return #eventInit in value;
    }
  };

  const { createFastMessageEvent, isMessageEvent } = MessageEvent;
  delete MessageEvent.createFastMessageEvent;
  delete MessageEvent.isMessageEvent;

  Object.defineProperties(MessageEvent.prototype, {
    [Symbol.toStringTag]: {
      value: 'MessageEvent',
      configurable: true,
    },
    data: kEnumerableProperty,
    origin: kEnumerableProperty,
    lastEventId: kEnumerableProperty,
    source: kEnumerableProperty,
    ports: kEnumerableProperty,
    initMessageEvent: kEnumerableProperty,
  });

  webidl.converters.MessagePort = webidl.interfaceConverter(
    webidl.is.MessagePort,
    'MessagePort',
  );

  webidl.converters['sequence<MessagePort>'] = webidl.sequenceConverter(
    webidl.converters.MessagePort,
  );

  const eventInit = [
    {
      key: 'bubbles',
      converter: webidl.converters.boolean,
      defaultValue: () => false,
    },
    {
      key: 'cancelable',
      converter: webidl.converters.boolean,
      defaultValue: () => false,
    },
    {
      key: 'composed',
      converter: webidl.converters.boolean,
      defaultValue: () => false,
    },
  ];

  webidl.converters.MessageEventInit = webidl.dictionaryConverter([
    ...eventInit,
    {
      key: 'data',
      converter: webidl.converters.any,
      defaultValue: () => null,
    },
    {
      key: 'origin',
      converter: webidl.converters.USVString,
      defaultValue: () => '',
    },
    {
      key: 'lastEventId',
      converter: webidl.converters.DOMString,
      defaultValue: () => '',
    },
    {
      key: 'source',
      // undici: node has no WindowProxy or ServiceWorker, so the only source is a MessagePort.
      converter: webidl.nullableConverter(webidl.converters.MessagePort),
      defaultValue: () => null,
    },
    {
      key: 'ports',
      converter: webidl.converters['sequence<MessagePort>'],
      defaultValue: () => [],
    },
  ]);

  return {
    __proto__: null,
    MessageEvent,
    createFastMessageEvent,
    // The brand check of the clone: an object that is a MessageEvent.
    isMessageEvent,
    // The MessagePort class that the `source` and `ports` checks accept.
    setMessagePort(C) {
      MessagePortClass = C;
    },
  };
})
