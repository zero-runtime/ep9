// The CallSite objects of V8's stack trace API, and node's default Error.prepareStackTrace for a
// program that calls it. node/stack.rs makes the text of an error itself; it runs this file when a
// program has a prepareStackTrace of its own.
//
// defaultPrepareStackTrace is ported from Node.js lib/internal/errors.js (read from the sources in the
// node v24.22.1 binary, no recorded source commit). MIT (THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no primordials (the built-ins are taken when the file runs); `isMarked(e)` stands for
// `kIsNodeError in e`.
//
// The completion value is a function (part, isMarked) -> { sites, prepare }:
//
//   part(frames, i, what)    what method number `what` (the place in `names`) gives for frame i of
//                            `frames`, an object of the VM that no program sees
//   isMarked(e)              e is one of node's own errors
//   sites(frames, count)     the CallSite objects of all frames
//   prepare(error, trace)    node's default text
(function (part, isMarked) {
  'use strict';

  const { apply, defineProperty } = Reflect;
  const uncurry = (f) => apply(Function.prototype.bind, Function.prototype.call, [f]);
  const ArrayPrototypeJoin = uncurry(Array.prototype.join);
  const TypeErrorCtor = TypeError;

  const names = [
    'getColumnNumber', 'getEnclosingColumnNumber', 'getEnclosingLineNumber', 'getEvalOrigin',
    'getFileName', 'getFunction', 'getFunctionName', 'getLineNumber', 'getMethodName', 'getPosition',
    'getPromiseIndex', 'getScriptNameOrSourceURL', 'getScriptHash', 'getThis', 'getTypeName', 'isAsync',
    'isConstructor', 'isEval', 'isNative', 'isPromiseAll', 'isToplevel', 'toString',
  ];

  let partOf;
  class CallSite {
    #frames;
    #i;

    constructor(frames, i) {
      this.#frames = frames;
      this.#i = i;
    }

    static {
      partOf = (site, what) => {
        if (typeof site !== 'object' && typeof site !== 'function' || site === null) {
          throw new TypeErrorCtor(`Method ${names[what]} called on incompatible receiver ${String(site)}`);
        }
        if (!(#frames in site)) {
          throw new TypeErrorCtor(`CallSite method ${names[what]} expects CallSite as receiver`);
        }
        return part(site.#frames, site.#i, what);
      };
    }
  }
  // (V8: a program cannot write or delete them)
  const fixed = (o, key, value) => {
    defineProperty(o, key, {
      __proto__: null, value, writable: false, enumerable: false, configurable: false,
    });
  };
  for (let what = 0; what < names.length; what++) {
    const name = names[what];
    fixed(CallSite.prototype, name, { [name]() { return partOf(this, what); } }[name]);
  }

  // Adds v at the end of the new array a with a define: a store would run an index setter that a
  // program put on Array.prototype.
  function append(a, v) {
    defineProperty(a, a.length, {
      __proto__: null, value: v, writable: true, enumerable: true, configurable: true,
    });
  }

  function sites(frames, count) {
    const list = [];
    for (let i = 0; i < count; i++) append(list, new CallSite(frames, i));
    return list;
  }

  // node's ErrorPrototypeToString.
  function errorString(o) {
    if (typeof o !== 'object' && typeof o !== 'function' || o === null) {
      throw new TypeErrorCtor(
        `Method Error.prototype.toString called on incompatible receiver ${String(o)}`);
    }
    const n = o.name;
    const name = n === undefined ? 'Error' : `${n}`;
    const m = o.message;
    const msg = m === undefined ? '' : `${m}`;
    if (name === '') return msg;
    if (msg === '') return name;
    return `${name}: ${msg}`;
  }

  // Only its own error text tells a program that this symbol exists.
  const kIsNodeError = Symbol('kIsNodeError');

  function prepare(error, trace) {
    let head;
    if (kIsNodeError in error || isMarked(error)) {
      head = `${error.name} [${error.code}]: ${error.message}`;
    } else {
      head = errorString(error);
    }
    if (trace.length === 0) {
      return head;
    }
    return `${head}\n    at ${ArrayPrototypeJoin(trace, '\n    at ')}`;
  }

  return { __proto__: null, sites, prepare };
})
