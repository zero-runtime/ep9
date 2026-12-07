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
// The completion value is a function (E, G, isProxy) -> { capture, prepare, get, set }: E is
// the realm's %Error%, G its global object, isProxy(v) a host function (v is a Proxy; it asks
// v nothing). node/stack.rs calls it once per realm.
//
//   capture(obj, fn, text)   text: the stack of an error made by the host function (form H:
//                            "Error\n    at X\n    at Y"). Reads E.stackTraceLimit (a data
//                            property on E or its prototypes, as V8: not a number = no frames
//                            are kept and obj.stack is undefined), cuts the frames above and
//                            including the first frame named fn.name (or, when no frame has
//                            that name, the name in fn's source text), keeps up to the limit.
//   get / set                the getter and setter of obj.stack (this = the receiver). As V8,
//                            they act on the holder: the receiver or the first object on its
//                            prototype chain that capture got (a Proxy ends the walk). The
//                            first read formats and keeps the value; a write replaces it; with
//                            no holder, a read gives undefined and a write does nothing.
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
(function (E, G, isProxy) {
  'use strict';

  const { apply, defineProperty, getOwnPropertyDescriptor, getPrototypeOf } = Reflect;
  const { hasOwn } = Object;
  const call = Function.prototype.call;
  const uncurry = (f) => apply(Function.prototype.bind, call, [f]);
  const FunctionPrototypeToString = uncurry(Function.prototype.toString);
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

  // Adds v at the end of the new array a with a define (CreateDataProperty), as V8 fills its
  // arrays: a [[Set]] would run an index setter on Array.prototype (user code) and lose v.
  function append(a, v) {
    defineProperty(a, a.length, {
      __proto__: null, value: v, writable: true, enumerable: true, configurable: true,
    });
  }

  // V8's GetStackTraceLimit: a data property of %Error% or its prototypes; -1: not a number.
  // A Proxy ends the lookup with no value (V8's GetDataProperty; no trap runs).
  function limit() {
    let o = E;
    while (o !== null) {
      if (isProxy(o)) return -1;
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

  // The frame lines X of a form H stack text (the head line dropped; node/stack.rs gives a
  // text whose head is `Error`, so the head has no frame separator).
  function framesOf(text) {
    const out = [];
    if (typeof text !== 'string') return out;
    let i = StringPrototypeIndexOf(text, SEP);
    while (i !== -1) {
      const from = i + SEP.length;
      const j = StringPrototypeIndexOf(text, SEP, from);
      append(out, StringPrototypeSlice(text, from, j === -1 ? text.length : j));
      i = j;
    }
    return out;
  }

  // fn's own data property `name` (no getter runs), or ''.
  function nameOf(fn) {
    const d = getOwnPropertyDescriptor(fn, 'name');
    return d !== undefined && hasOwn(d, 'value') && typeof d.value === 'string' ? d.value : '';
  }

  const isSpace = (c) => c === ' ' || c === '\t' || c === '\n' || c === '\r';
  function skipSpace(s, i) {
    while (i < s.length && isSpace(s[i])) i++;
    return i;
  }

  // The name that the source text of a `function` or `class` declares, or '' (no name, any
  // other form such as a method or an arrow, a comment before the name, or a name with an
  // escape). A frame line has the name the function was compiled with, which is this name; it
  // stays when the `name` property is changed (http-errors' nameFunc) or is not a string data
  // property (a static `name` getter).
  function nameIn(src) {
    let i = 0;
    if (StringPrototypeStartsWith(src, 'async') && isSpace(src[5])) i = skipSpace(src, 5);
    const after = src[i + 8];
    if (StringPrototypeStartsWith(src, 'function', i) && (isSpace(after) || after === '*')) {
      i = skipSpace(src, i + 8);
      if (src[i] === '*') i = skipSpace(src, i + 1);
    } else if (i === 0 && StringPrototypeStartsWith(src, 'class') && isSpace(src[5])) {
      i = skipSpace(src, 5);
    } else {
      return '';
    }
    let j = i;
    while (j < src.length && !isSpace(src[j]) && StringPrototypeIndexOf('(){}/\\', src[j]) === -1) {
      j++;
    }
    const name = StringPrototypeSlice(src, i, j);
    return name === 'extends' || src[j] === '\\' ? '' : name;
  }

  // fn -> nameIn of its source text, made once per function.
  const declared = new WeakMap();
  function declaredName(fn) {
    let name = WeakMapPrototypeGet(declared, fn);
    if (name === undefined) {
      name = nameIn(FunctionPrototypeToString(fn));
      WeakMapPrototypeSet(declared, fn, name);
    }
    return name;
  }

  // The index of the first frame line of a function named `name`, or -1.
  function frameNamed(all, name) {
    const head = name + ' (';
    for (let i = 0; i < all.length; i++) {
      const x = all[i];
      if (StringPrototypeStartsWith(x, head) && StringPrototypeEndsWith(x, ')')) return i;
    }
    return -1;
  }

  function capture(obj, fn, text) {
    const n = limit();
    let frames = null;
    if (n >= 0) {
      const all = framesOf(text);
      let from = 0;
      // V8 skips until it sees fn; a frame line names a function only: fn.name, else the name
      // in fn's source text. A bound function (V8: SKIP_FIRST) and a function with neither name
      // keep every frame; a name that no frame has keeps none (V8: fn is not on the stack).
      if (fn !== undefined) {
        const name = nameOf(fn);
        if (!StringPrototypeStartsWith(name, 'bound ')) {
          let at = name === '' ? -1 : frameNamed(all, name);
          let named = name !== '';
          if (at === -1) {
            const other = declaredName(fn);
            if (other !== '' && other !== name) {
              named = true;
              at = frameNamed(all, other);
            }
          }
          if (named) from = at === -1 ? all.length : at + 1;
        }
      }
      frames = [];
      for (let i = from; i < all.length && frames.length < n; i++) {
        append(frames, all[i]);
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

  // V8's rule (FormatStackTrace): while a format runs node's policy (a prepare function, or the
  // default), any other format gives V8's own text (nestedFormat), which is kept.
  let formatting = false;

  // V8's own text (AppendErrorString, then the frames): no policy step runs. A head that throws
  // gives "<error: X>" (X: the head text of the thrown object), or "<error>" when the thrown
  // value is not an object or its head text throws too.
  function nestedFormat(error, frames) {
    let head;
    try {
      head = errorString(error);
    } catch (x) {
      head = '<error>';
      if ((typeof x === 'object' && x !== null) || typeof x === 'function') {
        try {
          head = `<error: ${errorString(x)}>`;
        } catch {
          // "<error>"
        }
      }
    }
    if (frames.length === 0) {
      return head;
    }
    return `${head}${SEP}${ArrayPrototypeJoin(frames, SEP)}`;
  }

  // node's prepareStackTraceCallback: the realm's Error.prepareStackTrace, then %Error%'s.
  function format(error, frames) {
    if (formatting) return nestedFormat(error, frames);
    const trace = [];
    for (let i = 0; i < frames.length; i++) {
      append(trace, new CallSite(frames[i]));
    }
    formatting = true;
    try {
      if (typeof G.Error?.prepareStackTrace === 'function') {
        return G.Error.prepareStackTrace(error, trace);
      }
      if (typeof E.prepareStackTrace === 'function') {
        return E.prepareStackTrace(error, trace);
      }
      return defaultPrepare(error, trace);
    } finally {
      formatting = false;
    }
  }

  // V8's holder of the stack data for the receiver o: o, or the first object on its prototype
  // chain that capture got. A Proxy ends the walk (no trap runs), as a value that is not an
  // object does; then there is no holder (undefined).
  function holderOf(o) {
    while ((typeof o === 'object' && o !== null) || typeof o === 'function') {
      if (WeakMapPrototypeGet(states, o) !== undefined) return o;
      if (isProxy(o)) return undefined;
      o = getPrototypeOf(o);
    }
    return undefined;
  }

  // The getter and setter of obj.stack: node/stack.rs calls them from the realm's host pair
  // (V8's form: one pair per realm, no name, lengths 0 and 1).
  const pair = [
    function () {
      const h = holderOf(this);
      if (h === undefined) return undefined;
      const st = WeakMapPrototypeGet(states, h);
      if (st.done) return st.value;
      // A throw of the prepare function keeps nothing: the next read calls it again.
      const value = st.frames === null ? undefined : format(h, st.frames);
      // As V8, the value goes to the holder after the call, also when the prepare function
      // captured the holder again (that made a new state).
      WeakMapPrototypeSet(states, h, { frames: null, done: true, value });
      return value;
    },
    function (value) {
      const h = holderOf(this);
      if (h === undefined) return;
      const st = WeakMapPrototypeGet(states, h);
      st.done = true;
      st.value = value;
    },
  ];

  return { capture, prepare: defaultPrepare, get: pair[0], set: pair[1] };
});
