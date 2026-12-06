// The V8 stack API shim of ep9rt (map M4 W16, piece S1 SHIM; owner call OC-W10). Piece R1
// (NODE-STACK, on the frame walk of HH-12) replaces it and node/stack.rs.
//
// format and defaultPrepare are ported from Node.js lib/internal/errors.js
// (prepareStackTraceCallback and defaultPrepareStackTrace; read from the sources in the node
// v24.22.1 binary, no recorded source commit). MIT (THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no primordials (the built-ins are taken when the file runs, at the first call of
// a function of node/stack.rs in the realm); the second policy step reads the realm's own
// %Error%, also in a node:vm context (node reads the main realm's Error there).
//
// The completion value is a function (E, G) -> { capture, prepare, get, set }: E is the
// realm's %Error%, G its global object. node/stack.rs calls it once per realm.
//
//   capture(obj, fn, text)   text: the stack of an error made by the host function (form H:
//                            "Error\n    at X\n    at Y"). Reads E.stackTraceLimit (a data
//                            property on E or its prototypes, as V8: not a number = no frames
//                            are kept and obj.stack is undefined), cuts the frames above and
//                            including the first frame named fn.name, keeps up to the limit.
//   get / set                the getter and setter of obj.stack (this = the receiver): the
//                            first read formats and keeps the value; a write replaces it.
//   prepare(error, trace)    node's default Error.prepareStackTrace.
//
// A CallSite is parsed from one frame line X of the text ("name (file:line:column)" or
// "file:line:column"). The text has no receiver, no `new` and no eval origin, so: getThis and
// getFunction give undefined (V8's strict rule), getTypeName and getMethodName null,
// isToplevel true, isConstructor, isNative, isAsync and isPromiseAll false, getEvalOrigin
// undefined; the eval frames of ep9 (file <eval>, and <anonymous> with a position: Function
// code) give isEval true and getFileName undefined, as V8. toString gives X (V8's form of a
// top-level frame). Not here (no data in the text): getPosition, getEnclosingLineNumber,
// getEnclosingColumnNumber, getScriptHash.
(function (E, G) {
  'use strict';

  const { apply, getOwnPropertyDescriptor, getPrototypeOf } = Reflect;
  const { hasOwn } = Object;
  const call = Function.prototype.call;
  const uncurry = (f) => apply(Function.prototype.bind, call, [f]);
  const StringPrototypeIndexOf = uncurry(String.prototype.indexOf);
  const StringPrototypeLastIndexOf = uncurry(String.prototype.lastIndexOf);
  const StringPrototypeSlice = uncurry(String.prototype.slice);
  const StringPrototypeStartsWith = uncurry(String.prototype.startsWith);
  const StringPrototypeEndsWith = uncurry(String.prototype.endsWith);
  const ArrayPrototypeJoin = uncurry(Array.prototype.join);
  const WeakMapPrototypeGet = uncurry(WeakMap.prototype.get);
  const WeakMapPrototypeSet = uncurry(WeakMap.prototype.set);
  const MathTrunc = Math.trunc;

  const SEP = '\n    at ';
  const kIsNodeError = Symbol('kIsNodeError');
  // obj -> { frames: [X] | null, done, value }
  const states = new WeakMap();

  // V8's GetStackTraceLimit: a data property of %Error% or its prototypes; -1: not a number.
  function limit() {
    let o = E;
    while (o !== null) {
      const d = getOwnPropertyDescriptor(o, 'stackTraceLimit');
      if (d !== undefined) {
        if (!hasOwn(d, 'value') || typeof d.value !== 'number') return -1;
        const v = d.value;
        if (!(v > 0)) return 0;
        return v >= 2147483647 ? 2147483647 : MathTrunc(v);
      }
      o = getPrototypeOf(o);
    }
    return -1;
  }

  // The frame lines X of a form H stack text (the head line dropped).
  function framesOf(text) {
    const out = [];
    if (typeof text !== 'string') return out;
    let i = StringPrototypeIndexOf(text, SEP);
    while (i !== -1) {
      const from = i + SEP.length;
      const j = StringPrototypeIndexOf(text, SEP, from);
      out[out.length] = StringPrototypeSlice(text, from, j === -1 ? text.length : j);
      i = j;
    }
    return out;
  }

  // fn's own data property `name` (no getter runs), or ''.
  function nameOf(fn) {
    const d = getOwnPropertyDescriptor(fn, 'name');
    return d !== undefined && hasOwn(d, 'value') && typeof d.value === 'string' ? d.value : '';
  }

  function capture(obj, fn, text) {
    const n = limit();
    let frames = null;
    if (n >= 0) {
      const all = framesOf(text);
      let from = 0;
      // V8 skips until it sees fn; a frame line names a function only. A bound function
      // (V8: SKIP_FIRST) and a function with no name keep every frame.
      if (fn !== undefined) {
        const name = nameOf(fn);
        if (name !== '' && !StringPrototypeStartsWith(name, 'bound ')) {
          const head = name + ' (';
          from = all.length;
          for (let i = 0; i < all.length; i++) {
            const x = all[i];
            if (StringPrototypeStartsWith(x, head) && StringPrototypeEndsWith(x, ')')) {
              from = i + 1;
              break;
            }
          }
        }
      }
      frames = [];
      for (let i = from; i < all.length && frames.length < n; i++) {
        frames[frames.length] = all[i];
      }
    }
    WeakMapPrototypeSet(states, obj, { frames, done: false, value: undefined });
  }

  function isDigits(s, from, to) {
    if (from >= to) return false;
    for (let i = from; i < to; i++) {
      const c = s[i];
      if (c < '0' || c > '9') return false;
    }
    return true;
  }

  class CallSite {
    #text;
    #name = null;
    #file;
    #line = null;
    #column = null;
    #eval = false;

    constructor(text) {
      this.#text = text;
      let loc = text;
      if (StringPrototypeEndsWith(text, ')')) {
        const i = StringPrototypeIndexOf(text, ' (');
        if (i > 0) {
          this.#name = StringPrototypeSlice(text, 0, i);
          loc = StringPrototypeSlice(text, i + 2, text.length - 1);
        }
      }
      let file = loc;
      const c = StringPrototypeLastIndexOf(loc, ':');
      const l = c > 0 ? StringPrototypeLastIndexOf(loc, ':', c - 1) : -1;
      if (l > 0 && isDigits(loc, l + 1, c) && isDigits(loc, c + 1, loc.length)) {
        file = StringPrototypeSlice(loc, 0, l);
        this.#line = +StringPrototypeSlice(loc, l + 1, c);
        this.#column = +StringPrototypeSlice(loc, c + 1, loc.length);
      }
      this.#eval = file === '<eval>' || (file === '<anonymous>' && this.#line !== null);
      this.#file = this.#eval || file === '<anonymous>' ? undefined : file;
    }

    // V8's order (builtins-callsite.cc), without the 4 named above.
    getColumnNumber() { return this.#column; }
    getEvalOrigin() { return undefined; }
    getFileName() { return this.#file; }
    getFunction() { return undefined; }
    getFunctionName() { return this.#name; }
    getLineNumber() { return this.#line; }
    getMethodName() { return null; }
    getPromiseIndex() { return null; }
    getScriptNameOrSourceURL() { return this.#file; }
    getThis() { return undefined; }
    getTypeName() { return null; }
    isAsync() { return false; }
    isConstructor() { return false; }
    isEval() { return this.#eval; }
    isNative() { return false; }
    isPromiseAll() { return false; }
    isToplevel() { return true; }
    toString() { return this.#text; }
  }

  // node's ErrorPrototypeToString (the steps of Error.prototype.toString).
  function errorString(o) {
    const n = o.name;
    const name = n === undefined ? 'Error' : `${n}`;
    const m = o.message;
    const msg = m === undefined ? '' : `${m}`;
    if (name === '') return msg;
    if (msg === '') return name;
    return `${name}: ${msg}`;
  }

  // node's defaultPrepareStackTrace (ep9 has no error with node's kIsNodeError brand).
  function defaultPrepare(error, trace) {
    let head;
    if (kIsNodeError in error) {
      head = `${error.name} [${error.code}]: ${error.message}`;
    } else {
      head = errorString(error);
    }
    if (trace.length === 0) {
      return head;
    }
    return `${head}${SEP}${ArrayPrototypeJoin(trace, SEP)}`;
  }

  // node's prepareStackTraceCallback: the realm's Error.prepareStackTrace, then %Error%'s.
  function format(error, frames) {
    const trace = [];
    for (let i = 0; i < frames.length; i++) {
      trace[i] = new CallSite(frames[i]);
    }
    if (typeof G.Error?.prepareStackTrace === 'function') {
      return G.Error.prepareStackTrace(error, trace);
    }
    if (typeof E.prepareStackTrace === 'function') {
      return E.prepareStackTrace(error, trace);
    }
    return defaultPrepare(error, trace);
  }

  // The getter and setter of obj.stack: node/stack.rs calls them from the realm's host pair
  // (V8's form: one pair per realm, no name, lengths 0 and 1).
  const pair = [
    function () {
      const st = WeakMapPrototypeGet(states, this);
      if (st === undefined) return undefined;
      if (!st.done) {
        // A throw of the prepare function keeps nothing: the next read calls it again.
        const value = st.frames === null ? undefined : format(this, st.frames);
        st.done = true;
        st.value = value;
      }
      return st.value;
    },
    function (value) {
      if ((typeof this !== 'object' || this === null) && typeof this !== 'function') return;
      const st = WeakMapPrototypeGet(states, this);
      if (st === undefined) {
        WeakMapPrototypeSet(states, this, { frames: null, done: true, value });
      } else {
        st.done = true;
        st.value = value;
      }
    },
  ];

  return { capture, prepare: defaultPrepare, get: pair[0], set: pair[1] };
});
