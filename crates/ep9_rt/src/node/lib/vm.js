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

// Ported for ep9 from Node.js lib/vm.js (the option checks of Script, createContext,
// compileFunction and the runIn* functions, in node's order; getContextOptions as
// contextArgs), lib/internal/errors.js (the ERR_INVALID_ARG_TYPE builder with kTypes and
// formatList as list, the ERR_OUT_OF_RANGE and ERR_INVALID_ARG_VALUE builders,
// addNumericalSeparator as grouped, determineSpecificType as describe) and
// lib/internal/validators.js (validateObject, validateInt32, validateUint32, validateOneOf
// and the other checks). MIT (THIRD-PARTY-LICENSE, "Node.js"). Checked against the sources in
// the node v24.22.2 binary; `describe` has the form of v24.11.1 and older (`'name' in
// value.constructor`). The e2e reference node is v24.22.1. The port has no recorded source
// commit.
// ep9 changes: no primordials and no internal modules (plain built-ins, local error objects
// with node's codes and texts); a context is a realm, joined to its sandbox by the sync below
// in place of V8's interceptors; the file is one function expression. The sandbox sync, the
// arrow lines and the compileFunction wrapper are ep9's own code.
//
// The node:vm module of ep9_rt (map M4 W8; lane L5 design section 8, "later: vm").
//
// The completion value is a function (n) -> the exports; node/vm.rs calls it once, at the first
// use of node:vm. n holds the host functions of node/vm.rs: makeContext, compile, run,
// evaluate, release, isProxy.
//
// A context is a realm. Its global object G is not the sandbox S that the program gives to
// createContext (as in node: `vm.runInContext('this', ctx) !== ctx`). They are joined so:
//
//   own key k of S       G.k is an accessor that reads and writes S.k (a forwarder), made or
//                        removed on each entry into the context; `var k` keeps it
//   any other name       G's prototype is a Proxy P: its traps look in S (with S's prototype
//                        chain) first, then in the realm's Object.prototype; a write of a name
//                        that neither has goes to S, as node writes it to the sandbox
//   var, function,       an own property of G (non-configurable for var and function): copied
//   defineProperty       to S on each exit from the context, and from S back to G on entry
//
// A forwarder is a function of the context's realm that reads S.k with a plain [[Get]] (no call
// into the main realm). The entry and the exit skip their walks over the keys of S and of G
// when nothing that the walk reads changed since the last walk (see `enter` and `exit`).
//
// Gaps against node, which uses V8 interceptors (G: no local node source): a built-in global
// that the context writes (`Array = 1`) stays on G and does not go to S; a function of the
// context that runs outside vm sees its var and function names as of the last exit;
// Object.getPrototypeOf(globalThis) in a context is P (no own keys); a key of S is an accessor
// on G; a var name goes to S at the exit (see `exit`: the key order of S and `var j` with no
// value differ); after `delete x` of a key of S, the same run still reads S.x through P (S
// loses x at the exit).
// Refused (ERR_INVALID_ARG_VALUE, "is not supported by ep9_rt"; never dropped): `timeout` (no
// script timeout), `breakOnSigint: true` (no SIGINT watch), `microtaskMode: 'afterEvaluate'`
// (one job queue per isolate; a host function runs no checkpoint, H40), `codeGeneration.strings:
// false` (one compile-strings hook per isolate). `codeGeneration.wasm: false` holds as it is
// (no WebAssembly). `importModuleDynamically` of a Script: import() calls that run while the
// script runs are rejected as node rejects them, unless the option is
// USE_MAIN_CONTEXT_DEFAULT_LOADER (then the ep9_rt loader); import() calls that run later (a
// function of the script called after the run, a job, compileFunction's function) use the
// ep9_rt loader (G: the VM has no host data per script). Not built: cached data
// (`createCachedData` gives an empty Uint8Array; given cachedData is rejected),
// `measureMemory`, the vm.Module classes.
(function (n) {
  'use strict';

  const { defineProperty, getOwnPropertyDescriptor, getPrototypeOf, setPrototypeOf, isExtensible, is, create: ObjectCreate } = Object;
  const ReflectApply = Reflect.apply;
  const ReflectGet = Reflect.get;
  const ReflectSet = Reflect.set;
  const ReflectHas = Reflect.has;
  const ReflectOwnKeys = Reflect.ownKeys;
  const ReflectDeleteProperty = Reflect.deleteProperty;
  const ReflectDefineProperty = Reflect.defineProperty;
  const ArrayIsArray = Array.isArray;
  const NumberIsInteger = Number.isInteger;
  const isView = ArrayBuffer.isView;
  const ProxyCtor = Proxy;
  const TypeErrorCtor = TypeError;
  const RangeErrorCtor = RangeError;
  const SyntaxErrorCtor = SyntaxError;

  // ---- node's error forms ------------------------------------------------------------------

  // An error with node's code: `code` (enumerable) and the code in String(e) and in the first
  // line of the stack (node: "TypeError [ERR_INVALID_ARG_TYPE]: ...").
  function codeError(Base, code, message) {
    const e = new Base(message);
    defineProperty(e, 'toString', {
      value() {
        return `${this.name} [${code}]: ${this.message}`;
      },
      writable: true,
      enumerable: false,
      configurable: true,
    });
    e.code = code;
    const head = `${e.name}: `;
    const stack = e.stack;
    if (typeof stack === 'string' && stack.startsWith(head)) {
      e.stack = `${e.name} [${code}]: ${stack.slice(head.length)}`;
    }
    return e;
  }

  // node's text of a value in an ERR_INVALID_ARG_TYPE message.
  function describe(v) {
    if (v === null) return 'null';
    if (v === undefined) return 'undefined';
    switch (typeof v) {
      case 'bigint':
        return `type bigint (${v}n)`;
      case 'number':
        if (v === 0) return 1 / v === -Infinity ? 'type number (-0)' : 'type number (0)';
        return `type number (${v})`;
      case 'boolean':
        return `type boolean (${v})`;
      case 'symbol':
        return `type symbol (${String(v)})`;
      case 'function':
        return `function ${v.name}`;
      case 'object':
        if (v.constructor && 'name' in v.constructor) return `an instance of ${v.constructor.name}`;
        return ReflectOwnKeys(v).length === 0 ? '[Object: null prototype] {}' : '[Object: null prototype]';
      case 'string': {
        const s = v.length > 28 ? `${v.slice(0, 25)}...` : v;
        return s.includes("'") ? `type string (${JSON.stringify(s)})` : `type string ('${s}')`;
      }
      default:
        return `type ${typeof v}`;
    }
  }

  // node's util.inspect text of a primitive (ERR_OUT_OF_RANGE, ERR_INVALID_ARG_VALUE).
  function inspect(v) {
    if (typeof v === 'string') {
      if (!v.includes("'")) return `'${v}'`;
      if (!v.includes('"')) return `"${v}"`;
      return `\`${v}\``;
    }
    if (typeof v === 'number') return is(v, -0) ? '-0' : String(v);
    if (typeof v === 'bigint') return `${v}n`;
    if (v !== null && (typeof v === 'object' || typeof v === 'function')) return describe(v);
    return String(v);
  }

  const kTypes = ['string', 'function', 'number', 'object', 'Function', 'Object', 'boolean', 'bigint', 'symbol'];
  const classRe = /^([A-Z][a-z0-9]*)+$/;

  function list(items, joiner) {
    if (items.length > 2) return `${items.slice(0, -1).join(', ')}, or ${items[items.length - 1]}`;
    return items.join(joiner);
  }

  function invalidArgType(name, expected, actual) {
    const kind = name.includes('.') ? 'property' : 'argument';
    let msg = `The "${name}" ${kind} must be `;
    const types = [];
    const instances = [];
    const other = [];
    for (const e of ArrayIsArray(expected) ? expected : [expected]) {
      if (kTypes.includes(e)) types.push(e.toLowerCase());
      else if (classRe.test(e)) instances.push(e);
      else other.push(e);
    }
    if (instances.length > 0 && types.includes('object')) {
      types.splice(types.indexOf('object'), 1);
      instances.push('Object');
    }
    if (types.length > 0) {
      msg += types.length > 1 ? `one of type ${list(types, ' or ')}` : `of type ${types[0]}`;
      if (instances.length > 0 || other.length > 0) msg += ' or ';
    }
    if (instances.length > 0) {
      msg += `an instance of ${list(instances, ' or ')}`;
      if (other.length > 0) msg += ' or ';
    }
    if (other.length > 0) {
      if (other.length > 1) msg += `one of ${list(other, ' or ')}`;
      else msg += `${other[0].toLowerCase() !== other[0] ? 'an ' : ''}${other[0]}`;
    }
    return codeError(TypeErrorCtor, 'ERR_INVALID_ARG_TYPE', `${msg}. Received ${describe(actual)}`);
  }

  // node's 1_000_000 form of a large integer.
  function grouped(text) {
    let res = '';
    let i = text.length;
    const start = text[0] === '-' ? 1 : 0;
    for (; i >= start + 4; i -= 3) res = `_${text.slice(i - 3, i)}${res}`;
    return `${text.slice(0, i)}${res}`;
  }

  function outOfRange(name, range, input) {
    const received = NumberIsInteger(input) && Math.abs(input) > 2 ** 32 ? grouped(String(input)) : inspect(input);
    return codeError(RangeErrorCtor, 'ERR_OUT_OF_RANGE', `The value of "${name}" is out of range. It must be ${range}. Received ${received}`);
  }

  function invalidArgValue(name, value, reason) {
    let shown = inspect(value);
    if (shown.length > 128) shown = `${shown.slice(0, 128)}...`;
    const kind = name.includes('.') ? 'property' : 'argument';
    return codeError(TypeErrorCtor, 'ERR_INVALID_ARG_VALUE', `The ${kind} '${name}' ${reason}. Received ${shown}`);
  }

  // An option value that asks for a feature ep9_rt does not have: refused before any code runs,
  // never dropped (Codex rt-vm finding 2).
  function unsupported(name, value) {
    return invalidArgValue(name, value, 'is not supported by ep9_rt');
  }

  // ---- node's argument checks ----------------------------------------------------------------

  const kAllowNull = 1;
  const kAllowArray = 2;

  function validateObject(v, name, flags = 0) {
    if (v === null) {
      if (flags & kAllowNull) return;
      throw invalidArgType(name, 'Object', v);
    }
    if (typeof v !== 'object' || (!(flags & kAllowArray) && ArrayIsArray(v))) {
      throw invalidArgType(name, 'Object', v);
    }
  }

  function validateString(v, name) {
    if (typeof v !== 'string') throw invalidArgType(name, 'string', v);
  }

  function validateBoolean(v, name) {
    if (typeof v !== 'boolean') throw invalidArgType(name, 'boolean', v);
  }

  function validateInt32(v, name) {
    if (typeof v !== 'number') throw invalidArgType(name, 'number', v);
    if (!NumberIsInteger(v)) throw outOfRange(name, 'an integer', v);
    if (v < -2147483648 || v > 2147483647) throw outOfRange(name, '>= -2147483648 && <= 2147483647', v);
  }

  function validateUint32(v, name, positive) {
    if (typeof v !== 'number') throw invalidArgType(name, 'number', v);
    if (!NumberIsInteger(v)) throw outOfRange(name, 'an integer', v);
    const min = positive ? 1 : 0;
    if (v < min || v > 4294967295) throw outOfRange(name, `>= ${min} && <= 4294967295`, v);
  }

  function validateArray(v, name) {
    if (!ArrayIsArray(v)) throw invalidArgType(name, 'Array', v);
  }

  function validateBuffer(v, name) {
    if (!isView(v)) throw invalidArgType(name, ['Buffer', 'TypedArray', 'DataView'], v);
  }

  function validateOneOf(v, name, allowed) {
    if (!allowed.includes(v)) {
      const text = allowed.map((a) => (typeof a === 'string' ? `'${a}'` : String(a))).join(', ');
      throw invalidArgValue(name, v, `must be one of: ${text}`);
    }
  }

  // ---- contexts ------------------------------------------------------------------------------

  // sandbox (or the global of a DONT_CONTEXTIFY context) -> its record:
  //   { global: G, sandbox: S or null, base: the own keys of G when it was made (a Set; contexts
  //     share it while each new global has the same keys; read only),
  //     fwd: key -> { get, orig } for the forwarders on G (orig: the built-in it hides),
  //     ver: the count of the changes of fwd, make: the forwarder maker of the context's realm,
  //     proxy: S is a Proxy, snap: the snapshot of the last sync (see `enter`) or null }
  const contexts = new WeakMap();
  let contextIndex = 0;

  const DONT_CONTEXTIFY = Symbol('vm_context_no_contextify');
  const USE_MAIN_CONTEXT_DEFAULT_LOADER = Symbol('vm_dynamic_import_main_context_default');

  // node's check of options.importModuleDynamically (getHostDefinedOptionId): undefined, a
  // function or constants.USE_MAIN_CONTEXT_DEFAULT_LOADER. ep9 never calls the function.
  function validateImport(v) {
    if (v === undefined || v === USE_MAIN_CONTEXT_DEFAULT_LOADER) return;
    if (typeof v !== 'function') throw invalidArgType('options.importModuleDynamically', 'Function', v);
  }

  // What import() does in a script's code while the script runs (node/vm.rs, Codex rt-vm
  // finding 3; M, node 24.22.1): 'main' for USE_MAIN_CONTEXT_DEFAULT_LOADER (the ep9_rt loader);
  // 'flag' for a function (node 24 rejects the import() with
  // ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG without --experimental-vm-modules); else
  // 'missing' (ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING).
  function importPolicy(v) {
    if (v === USE_MAIN_CONTEXT_DEFAULT_LOADER) return 'main';
    return typeof v === 'function' ? 'flag' : 'missing';
  }

  // The traps of P, the prototype of G: the sandbox's names first (with its prototype chain, as
  // node's interceptors read it), then the realm's Object.prototype OP. The target of P is an
  // empty object whose prototype is OP, so P's prototype is OP with no trap, and no Proxy
  // invariant ties a trap's result to OP's own properties (a frozen OP; Codex rt-vm finding 7).
  function scopeHandler(G, S, OP) {
    return {
      has(_t, k) {
        return ReflectHas(S, k) || ReflectHas(OP, k);
      },
      get(_t, k, r) {
        return ReflectHas(S, k) ? ReflectGet(S, k) : ReflectGet(OP, k, r);
      },
      set(_t, k, v, r) {
        if (r !== G || (!ReflectHas(S, k) && ReflectHas(OP, k))) return ReflectSet(OP, k, v, r);
        ReflectSet(S, k, v);
        return true;
      },
    };
  }

  // The forwarder maker: (S, keys) -> a list [get, set, next] with one entry per key, in the
  // order of keys. It is compiled once per runtime (makerUnit) and run once in each context's
  // realm, so the accessors on G are functions of the context's realm: a sandbox of plain data
  // gives the context no function of the main realm (Codex rt-vm finding 4). `get` is a plain
  // [[Get]] of S, with no call into the main realm (R32 rank 1: a sandbox read cost about 538 ns
  // through the main realm's Reflect.get). `set` calls the realm's own Reflect.set, read once
  // when the maker runs (in createContext, before any code of the program runs in the realm),
  // so a refused write is dropped, as a sloppy write is. The code is strict: a sloppy accessor
  // has a live `caller`, so a context function that runs during the access (a sandbox getter
  // can call one) could get the main-realm function that read G.k. The list is made of array
  // literals (no setter of the realm's Array.prototype runs) and is read by index.
  const kForwarderMaker =
    '(function () { "use strict"; var set = Reflect.set; return function (S, keys) { var list = null; for (var i = keys.length - 1; i >= 0; i--) list = pair(keys[i], list); return list; function pair(k, next) { return [function () { return S[k]; }, function (v) { set(S, k, v); }, next]; } }; })()';
  let makerUnit = -1;

  // The own keys of the last new global, and their Set (the `base` of its context).
  let lastBaseKeys = null;
  let lastBase = null;

  function sameList(a, b) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (a[i] !== b[i]) return false;
    }
    return true;
  }

  function isContext(object) {
    validateObject(object, 'object', kAllowArray);
    return contexts.has(object);
  }

  function validateContext(v) {
    if (!isContext(v)) throw invalidArgType('contextifiedObject', 'vm.Context', v);
  }

  function createContext(contextObject = {}, options = {}) {
    if (contextObject !== DONT_CONTEXTIFY && isContext(contextObject)) return contextObject;
    validateObject(options, 'options');
    const { name = `VM Context ${contextIndex++}`, origin, codeGeneration, microtaskMode, importModuleDynamically } = options;
    validateString(name, 'options.name');
    if (origin !== undefined) validateString(origin, 'options.origin');
    let strings = true;
    if (codeGeneration !== undefined) {
      validateObject(codeGeneration, 'options.codeGeneration');
      const { strings: s = true, wasm = true } = codeGeneration;
      validateBoolean(s, 'options.codeGeneration.strings');
      validateBoolean(wasm, 'options.codeGeneration.wasm');
      strings = s;
    }
    validateOneOf(microtaskMode, 'options.microtaskMode', ['afterEvaluate', undefined]);
    validateImport(importModuleDynamically);
    // After node's checks, before the realm exists. `wasm: false` holds: no WebAssembly.
    if (microtaskMode !== undefined) throw unsupported('options.microtaskMode', microtaskMode);
    if (!strings) throw unsupported('options.codeGeneration.strings', strings);
    const G = n.makeContext();
    const keysG = ReflectOwnKeys(G);
    if (lastBase === null || !sameList(keysG, lastBaseKeys)) {
      lastBaseKeys = keysG;
      lastBase = new Set(keysG);
    }
    const base = lastBase;
    if (contextObject === DONT_CONTEXTIFY) {
      contexts.set(G, { global: G, sandbox: null, base, fwd: null, ver: 0, make: null, proxy: false, snap: null });
      return G;
    }
    const S = contextObject;
    const OP = getPrototypeOf(G);
    if (makerUnit < 0) makerUnit = n.compile(kForwarderMaker, 'node:vm', undefined, []);
    const make = n.run(makerUnit, G, undefined);
    setPrototypeOf(G, new ProxyCtor(ObjectCreate(OP), scopeHandler(G, S, OP)));
    contexts.set(S, { global: G, sandbox: S, base, fwd: new Map(), ver: 0, make, proxy: n.isProxy(S), snap: null });
    return S;
  }

  // Makes G.k a forwarder to S.k for each entry [k, orig, enumerable] of `list`, with one call
  // into the context's realm for all of them. `orig`: the descriptor of the built-in of G that
  // it hides.
  function forward(rec, list) {
    rec.ver++;
    const keys = [];
    for (let i = 0; i < list.length; i++) keys.push(list[i][0]);
    let p = ReflectApply(rec.make, undefined, [rec.sandbox, keys]);
    for (let i = 0; i < list.length; i++) {
      const e = list[i];
      const get = p[0];
      defineProperty(rec.global, e[0], { get, set: p[1], enumerable: e[2], configurable: true });
      rec.fwd.set(e[0], { get, orig: e[1] });
      p = p[2];
    }
  }

  // Removes the forwarder of k (if G still has it) and puts back the built-in it hid.
  function unforward(rec, k, f) {
    rec.ver++;
    const G = rec.global;
    const d = getOwnPropertyDescriptor(G, k);
    if (d !== undefined && d.get === f.get) {
      ReflectDeleteProperty(G, k);
      if (f.orig !== undefined) defineProperty(G, k, f.orig);
    }
    rec.fwd.delete(k);
  }

  // True if each forwarder of rec is still the own property of G that it was made as.
  function inPlace(rec) {
    const G = rec.global;
    let ok = true;
    rec.fwd.forEach((f, k) => {
      if (ok) {
        const d = getOwnPropertyDescriptor(G, k);
        ok = d !== undefined && d.get === f.get;
      }
    });
    return ok;
  }

  // The last case of `enter` for the keys of S whose property on G is a non-configurable
  // writable data property (a var or function of the context): the value of S goes to G. False,
  // before any read, at a key whose property on S is not an own data property (a getter of S
  // could change what the walk reads; the walk runs instead).
  function syncLinked(rec, linked) {
    const S = rec.sandbox;
    const G = rec.global;
    for (let i = 0; i < linked.length; i++) {
      const sd = getOwnPropertyDescriptor(S, linked[i]);
      if (sd === undefined || !('value' in sd)) return false;
    }
    for (let i = 0; i < linked.length; i++) {
      const k = linked[i];
      const d = getOwnPropertyDescriptor(G, k);
      if (d !== undefined && 'value' in d && d.writable) {
        const v = ReflectGet(S, k);
        if (!is(v, d.value)) ReflectSet(G, k, v);
      }
    }
    return true;
  }

  // The entry into a context: a forwarder for each own key of S; the value of S goes to a var
  // or function of G that has the same name. Gives the own keys of S (for `exit`).
  //
  // The walk over the keys of S is skipped when nothing it reads changed (R32 rank 1 (c)). A walk
  // that ran no code of the program (S is not a Proxy and no getter of S ran) leaves its
  // snapshot rec.snap: { ver: rec.ver, sKeys: the own keys of S, linked: the keys of S that the
  // last case below reads, gVer, gKeys, own: the G part, set by `exit` }. After such a walk a
  // second walk would change nothing. It still changes nothing later while rec.ver is the same
  // (no forwarder made or removed), S has the same own keys in the same order, and each
  // forwarder is still in place on G, except for the last case (a var of G gets the value of S):
  // a key of S keeps its kind of property on G, as a forwarder is checked, a non-configurable
  // property stays non-configurable, and a key of S that G does not have (G not extensible)
  // stays so. So then only that last case runs (syncLinked), as the walk would run it.
  function enter(rec) {
    const S = rec.sandbox;
    if (S === null) return null;
    const keys = ReflectOwnKeys(S);
    const snap = rec.snap;
    if (snap !== null && snap.ver === rec.ver && sameList(keys, snap.sKeys) && inPlace(rec) && syncLinked(rec, snap.linked)) {
      return keys;
    }
    const G = rec.global;
    const present = new Set(keys);
    rec.fwd.forEach((f, k) => {
      if (!present.has(k)) unforward(rec, k, f);
    });
    // The new forwarders are made together, before the next read that can run code of the
    // program (one by one for a Proxy S: its traps run at each read).
    let pending = [];
    const linked = [];
    let clean = !rec.proxy;
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const sd = getOwnPropertyDescriptor(S, k);
      if (sd === undefined) continue;
      const f = rec.fwd.get(k);
      const d = getOwnPropertyDescriptor(G, k);
      if (f !== undefined) {
        if (d !== undefined && d.get === f.get) continue;
        rec.fwd.delete(k);
        rec.ver++;
      }
      if (d === undefined) {
        if (isExtensible(G)) pending.push([k, undefined, sd.enumerable]);
      } else if (d.configurable) {
        pending.push([k, rec.base.has(k) ? d : undefined, sd.enumerable]);
      } else if ('value' in d && d.writable) {
        if (pending.length > 0) {
          forward(rec, pending);
          pending = [];
        }
        if (!('value' in sd)) clean = false;
        linked.push(k);
        const v = ReflectGet(S, k);
        if (!is(v, d.value)) ReflectSet(G, k, v);
      }
      if (rec.proxy && pending.length > 0) {
        forward(rec, pending);
        pending = [];
      }
    }
    if (pending.length > 0) forward(rec, pending);
    const old = rec.snap;
    rec.snap = clean ? { ver: rec.ver, sKeys: keys, linked, gVer: old === null ? -1 : old.gVer, gKeys: old === null ? null : old.gKeys, own: old === null ? null : old.own } : null;
    return keys;
  }

  // The data property k of S (own or on its prototype chain), or undefined for an accessor or
  // no property: the sync never runs a getter of S (Codex rt-vm finding 6).
  function dataOf(S, k) {
    for (let o = S; o !== null; o = getPrototypeOf(o)) {
      const d = getOwnPropertyDescriptor(o, k);
      if (d !== undefined) return 'value' in d ? d : undefined;
    }
    return undefined;
  }

  // Copies the own property k of G (descriptor d) to S. A var or function of G (writable,
  // enumerable, not configurable) is set on S, which makes a plain data property, as node's
  // sandbox gets it; any other data property, and an accessor, keeps its descriptor (M, node
  // 24.22.1: a defineProperty of the context reaches the sandbox as it is; Codex rt-vm finding
  // 6, check C2). G: a defineProperty with exactly the var attributes is taken as a var. A
  // configurable data property then becomes a forwarder.
  function copyOut(rec, k, d) {
    const S = rec.sandbox;
    if ('value' in d) {
      const plain = d.writable && d.enumerable && !d.configurable;
      const exact = !plain && ReflectDefineProperty(S, k, { value: d.value, writable: d.writable, enumerable: d.enumerable, configurable: d.configurable });
      if (!exact) {
        const sd = dataOf(S, k);
        if (sd === undefined || !is(sd.value, d.value)) ReflectSet(S, k, d.value);
      }
      if (d.configurable && !rec.base.has(k)) {
        const sd = getOwnPropertyDescriptor(S, k);
        if (sd !== undefined) forward(rec, [[k, undefined, sd.enumerable]]);
      }
    } else {
      ReflectDefineProperty(S, k, { get: d.get, set: d.set, enumerable: d.enumerable, configurable: d.configurable });
    }
  }

  // The exit from a context (`before`: the own keys of S at the entry): a forwarder that the
  // context deleted deletes the key of S; one that a declaration replaced, and each new own key
  // of G, go to S. The new keys of G go to S before the names that the code wrote to S (through
  // P) in this run: those names move behind them. That is node's key order for a function name
  // only (M, node 24: it defines function names on the sandbox when the script starts). node
  // puts a var name on the sandbox when the code assigns it, and never for a `var j` with no
  // value. So `B = 2; var A = 1` gives the keys B,A in node and A,B here, and `var j` gives no
  // key in node and S.j = undefined here (a gap, in the README; the ep9 side: this file run
  // with node's realms in place of vm.rs).
  //
  // The walk over the keys of G is skipped when G has the same own keys, in the same order, as
  // at the end of the last walk, rec.ver is the same, and each forwarder is in place: then the
  // keys of G that are neither built-ins (base) nor forwarders are the ones that walk found
  // (snap.own), and only they are copied. A walk keeps what it found in the snapshot (the G
  // part), if no forwarder was made or removed during it.
  function exit(rec, before) {
    const S = rec.sandbox;
    if (S === null) return;
    const G = rec.global;
    const snap = rec.snap;
    let fresh;
    if (snap !== null && snap.gVer === rec.ver && sameList(ReflectOwnKeys(G), snap.gKeys) && inPlace(rec)) {
      fresh = [];
      const own = snap.own;
      for (let i = 0; i < own.length; i++) {
        const k = own[i];
        if (rec.fwd.has(k)) continue;
        const d = getOwnPropertyDescriptor(G, k);
        if (d === undefined) continue;
        if (getOwnPropertyDescriptor(S, k) === undefined) fresh.push([k, d]);
        else copyOut(rec, k, d);
      }
    } else {
      rec.fwd.forEach((f, k) => {
        const d = getOwnPropertyDescriptor(G, k);
        if (d !== undefined && d.get === f.get) return;
        rec.fwd.delete(k);
        rec.ver++;
        if (d === undefined) ReflectDeleteProperty(S, k);
        else copyOut(rec, k, d);
      });
      fresh = [];
      const gVer = rec.ver;
      const gKeys = ReflectOwnKeys(G);
      const own = [];
      for (let i = 0; i < gKeys.length; i++) {
        const k = gKeys[i];
        if (rec.base.has(k) || rec.fwd.has(k)) continue;
        own.push(k);
        const d = getOwnPropertyDescriptor(G, k);
        if (d === undefined) continue;
        if (getOwnPropertyDescriptor(S, k) === undefined) fresh.push([k, d]);
        else copyOut(rec, k, d);
      }
      if (rec.snap !== null && rec.ver === gVer) {
        rec.snap.gVer = gVer;
        rec.snap.gKeys = gKeys;
        rec.snap.own = own;
      }
    }
    const moved = [];
    if (fresh.length > 0 && before !== null) {
      const had = new Set(before);
      const sKeys = ReflectOwnKeys(S);
      for (let i = 0; i < sKeys.length; i++) {
        const k = sKeys[i];
        if (had.has(k)) continue;
        const d = getOwnPropertyDescriptor(S, k);
        if (d !== undefined && d.configurable && ReflectDeleteProperty(S, k)) moved.push([k, d]);
      }
    }
    for (let i = 0; i < fresh.length; i++) copyOut(rec, fresh[i][0], fresh[i][1]);
    for (let i = 0; i < moved.length; i++) ReflectDefineProperty(S, moved[i][0], moved[i][1]);
  }

  // ---- source text, positions and node's arrow lines ------------------------------------------

  // An offset above this many lines or columns is not applied to the positions (the padding
  // would be that many characters of text). G: node has no such cap.
  const MAX_PAD = 1 << 16;

  // The compiled text of `code`: lineOffset new lines and columnOffset spaces before it, so
  // that the positions in errors and stacks count from the offsets (a leading #! becomes //,
  // the same length, as it is no longer at the start). `prefix` is wrapper text before the
  // code on its first line, `suffix` after it.
  function sourceOf(code, filename, lineOffset, columnOffset, prefix = '', suffix = '') {
    const lines = lineOffset > 0 && lineOffset <= MAX_PAD ? lineOffset : 0;
    const cols = columnOffset > 0 && columnOffset <= MAX_PAD ? columnOffset : 0;
    let body = code;
    if (prefix === '' && (lines > 0 || cols > 0) && body.startsWith('#!')) body = `//${body.slice(2)}`;
    const text = `${'\n'.repeat(lines)}${' '.repeat(cols)}${prefix}${body}${suffix}`;
    return { code, filename, lineOffset, columnOffset, lines, cols: cols + prefix.length, text };
  }

  const decorated = new WeakSet();

  // A name with its property names (`a`, `a.b?.c`, `#p`); any non-ASCII character counts as a
  // name character (it can only make the match longer).
  const kLoad = /^#?[A-Za-z_$\u0080-\uffff][\w$\u0080-\uffff]*(?:\s*\??\.\s*#?[A-Za-z_$\u0080-\uffff][\w$\u0080-\uffff]*)*/;

  // Does the text at a stack frame (`head`: its line before it; `tail`: its line from it) look
  // like the load of a name or a property, and not like `new`, a call, `super(` or a class? ep9
  // marks a call at its callee (`f(`, `a[0](`, `` f`x` ``) or at the property name of a method
  // call (`a.f(`), and `new`, `super(` and a class's default constructor at their keyword. Any
  // other text (a `[`, a `(` or a literal at the frame) counts as no load. Only this line is
  // read: a call looks like a call only when `(`, `` ` ``, `[` or `?.` comes after the name on
  // this line, after spaces only. Else it looks like a load (the shapes: see decorate).
  function isLoad(head, tail) {
    if (/\bnew\s+$/.test(head) || /^(?:new|super|class)\b/.test(tail)) return false;
    const m = kLoad.exec(tail);
    return m !== null && !/^\s*(?:[(`[]|\?\.)/.test(tail.slice(m[0].length));
  }

  // node's arrow lines before the stack of an error that leaves vm: the file and line, the line
  // of source, then `^` under the place. `width`: the number of `^` of a SyntaxError (0 at the
  // end of the input, as V8), or -1 for a thrown error (one `^`).
  function decorate(e, src, line, column, width) {
    if (e === null || (typeof e !== 'object' && typeof e !== 'function') || decorated.has(e)) return;
    const lines = src.code.split(/\r\n|\n|\r|\u2028|\u2029/);
    let index = line - 1 - src.lines;
    if (index < 0) return;
    let col = column - 1 - (index === 0 ? src.cols : 0);
    if (index >= lines.length) {
      // A SyntaxError in the wrapper text after the code (compileFunction): V8 parses the body
      // alone, so it marks the end of the input.
      if (width < 0) return;
      index = lines.length - 1;
      col = lines[index].length;
      width = 0;
    }
    const text = lines[index];
    // A thrown error: node marks the throw, but ep9's first frame names the op that made the
    // error (ep9_vm error.rs capture). The rule reads only the source line of that frame. The
    // arrow is shown for the head of a `throw` statement (`throw new E()`, `throw E()`; the
    // arrow moves to its `throw`) and for text that looks like the load of a name or a property
    // (isLoad; `null.x`, a name that is not defined: the engine throws such an error at once).
    // There is no arrow for `new`, `super(`, a class (its default constructor) and a call whose
    // `(`, template, `[` or `?.` comes after the callee on that line: the code can throw that
    // error later on a line that the stack does not name (M, node 24.22.1; Codex rt-vm finding
    // 8, checks C1 and R4). G, the arrow is on the line where the error was made, not on the
    // line of the throw (route RT-VM-ORIGIN: the throw site from ep9_vm): a call that looks
    // like a load on that line (a parenthesized callee `(a.f)(x)`, a line break or a comment
    // before the call's `(`, a method name with `(` on the next line, a tag with its template
    // on the next line), an error that the code catches and throws again on another line, and
    // an error that a built-in error constructor makes as a getter or a Proxy trap.
    if (width < 0) {
      const at = Math.max(col, 0);
      const head = text.slice(0, at);
      const m = /\bthrow\s+(?:new\s+)?$/.exec(head);
      if (m !== null) col = m.index;
      else if (!isLoad(head, text.slice(at))) return;
    }
    col = Math.max(col, 0);
    let pad = '';
    for (let i = 0; i < col && i < text.length; i++) pad += text[i] === '\t' ? '\t' : ' ';
    const stack = stackOf(e);
    if (stack === undefined) return;
    const arrow = `${src.filename}:${index + 1 + src.lineOffset}\n${text}\n${pad}${'^'.repeat(width < 0 ? 1 : width)}`;
    // A frozen error, or a proxy that refuses the write, keeps its stack (as in node).
    try {
      if (ReflectSet(e, 'stack', `${arrow}\n\n${stack}`)) decorated.add(e);
    } catch {
      // The thrown value's own trap or setter threw: the value leaves vm as it is.
    }
  }

  // The `stack` text of a thrown value, or undefined (no text, or a getter or trap that throws:
  // the arrow never changes what leaves vm).
  function stackOf(e) {
    try {
      const stack = e.stack;
      return typeof stack === 'string' ? stack : undefined;
    } catch {
      return undefined;
    }
  }

  // The arrow of an error that a script threw: at its first stack frame, if that frame is in
  // the script's file.
  function decorateThrow(e, src, file) {
    if (e === null || typeof e !== 'object' || decorated.has(e)) return;
    const stack = stackOf(e);
    if (stack === undefined) return;
    const frame = stack.split('\n').find((l) => l.trimStart().startsWith('at '));
    if (frame === undefined) return;
    let at = frame.trimStart().slice(3);
    const open = at.lastIndexOf(' (');
    if (at.endsWith(')') && open >= 0) at = at.slice(open + 2, -1);
    const c2 = at.lastIndexOf(':');
    const c1 = at.lastIndexOf(':', c2 - 1);
    if (c1 < 0 || at.slice(0, c1) !== file) return;
    const line = Number(at.slice(c1 + 1, c2));
    const column = Number(at.slice(c2 + 1));
    if (!NumberIsInteger(line) || !NumberIsInteger(column)) return;
    decorate(e, src, line, column, -1);
  }

  // The name of the unit in stack traces (V8 shows an empty name as <anonymous>).
  function fileOf(filename) {
    return filename === '' ? '<anonymous>' : filename;
  }

  // ---- scripts -------------------------------------------------------------------------------

  // Script -> { id, src }; the unit of id lives in node/vm.rs until the Script is collected.
  const scripts = new WeakMap();
  const registry = new FinalizationRegistry((id) => n.release(id));
  const kParsingContext = Symbol('kParsingContext');

  // The options of a Script (node's checks and order). `options` is an object or a file name.
  function scriptArgs(code, options) {
    const text = `${code}`;
    let o = options === undefined ? {} : options;
    if (typeof o === 'string') o = { filename: o };
    else validateObject(o, 'options');
    const {
      filename = 'evalmachine.<anonymous>',
      lineOffset = 0,
      columnOffset = 0,
      cachedData,
      produceCachedData = false,
      importModuleDynamically,
      [kParsingContext]: parsingContext,
    } = o;
    validateString(filename, 'options.filename');
    validateInt32(lineOffset, 'options.lineOffset');
    validateInt32(columnOffset, 'options.columnOffset');
    if (cachedData !== undefined) validateBuffer(cachedData, 'options.cachedData');
    validateBoolean(produceCachedData, 'options.produceCachedData');
    validateImport(importModuleDynamically);
    const rec = parsingContext === undefined ? null : contexts.get(parsingContext);
    return {
      src: sourceOf(text, filename, lineOffset, columnOffset),
      rec: rec === undefined ? null : rec,
      cachedData,
      produceCachedData,
      imp: importPolicy(importModuleDynamically),
    };
  }

  // The options of a run: node's checks; gives displayErrors. A timeout and breakOnSigint: true
  // are refused after the checks: ep9_rt has no script timeout and no SIGINT watch for vm.
  function runArgs(options) {
    const o = options === undefined ? {} : options;
    validateObject(o, 'options');
    const timeout = o.timeout;
    if (timeout !== undefined) validateUint32(timeout, 'options.timeout', true);
    const { displayErrors = true, breakOnSigint = false } = o;
    validateBoolean(displayErrors, 'options.displayErrors');
    validateBoolean(breakOnSigint, 'options.breakOnSigint');
    if (timeout !== undefined) throw unsupported('options.timeout', timeout);
    if (breakOnSigint) throw unsupported('options.breakOnSigint', breakOnSigint);
    return displayErrors;
  }

  // The context options of runInNewContext (node's names: contextName, contextOrigin, ...).
  // `contextObject`: the object of the call. node checks these options for each call, but if
  // the object is a context already, its createContext returns it at once and uses no option:
  // then nothing is refused (M, node 24.22.1: the code runs; check R2).
  function contextArgs(options, contextObject) {
    if (!options) return {};
    const out = { name: options.contextName, origin: options.contextOrigin, microtaskMode: options.microtaskMode };
    if (out.name !== undefined) validateString(out.name, 'options.contextName');
    if (out.origin !== undefined) validateString(out.origin, 'options.contextOrigin');
    if (options.contextCodeGeneration !== undefined) {
      validateObject(options.contextCodeGeneration, 'options.contextCodeGeneration');
      const { strings, wasm } = options.contextCodeGeneration;
      if (strings !== undefined) validateBoolean(strings, 'options.contextCodeGeneration.strings');
      if (wasm !== undefined) validateBoolean(wasm, 'options.contextCodeGeneration.wasm');
      out.codeGeneration = { strings, wasm };
    }
    if (out.microtaskMode !== undefined) validateString(out.microtaskMode, 'options.microtaskMode');
    // After node's checks of these options (createContext refuses microtaskMode with node's
    // name for it), but before node's later checks: createContext's object and one-of checks,
    // the script checks and the run checks (G, README).
    if (out.codeGeneration !== undefined && out.codeGeneration.strings === false && !contexts.has(contextObject)) {
      throw unsupported('options.contextCodeGeneration.strings', false);
    }
    return out;
  }

  // Compiles a script for the realm `rec` (null: the main realm); a SyntaxError gets the arrow.
  // node/vm.rs keeps the unit in the runtime's unit cache by (file name, offsets, text), so a
  // repeated source is compiled at most twice (R32 rank 2).
  function compileScript(src, rec) {
    const out = [];
    try {
      return n.compile(src.text, fileOf(src.filename), rec === null ? undefined : rec.global, out, src.lineOffset, src.columnOffset);
    } catch (e) {
      if (out.length === 3) decorate(e, src, out[0], out[1], out[2]);
      throw e;
    }
  }

  // Runs the unit `id` in the context `rec` (null: the main realm), with the sandbox sync and
  // the import() policy `imp` (see importPolicy). If the run throws, that throw leaves vm: a
  // throw of the exit sync (a sandbox setter or Proxy trap) does not replace it (M, node
  // 24.22.1; Codex rt-vm finding 6).
  function runScript(id, src, rec, display, imp) {
    const before = rec === null ? null : enter(rec);
    let result;
    try {
      result = n.run(id, rec === null ? undefined : rec.global, imp);
    } catch (e) {
      if (display) decorateThrow(e, src, fileOf(src.filename));
      if (rec !== null) {
        try {
          exit(rec, before);
        } catch {
          // The run's throw wins.
        }
      }
      throw e;
    }
    if (rec !== null) exit(rec, before);
    return result;
  }

  // A script that runs once (the runIn* functions): its unit is released after the run.
  function runOnce(args, rec, options) {
    const id = compileScript(args.src, args.rec);
    try {
      const display = runArgs(options);
      return runScript(id, args.src, rec, display, args.imp);
    } finally {
      n.release(id);
    }
  }

  function scriptOf(s) {
    const v = scripts.get(s);
    if (v === undefined) throw new TypeErrorCtor('Illegal invocation');
    return v;
  }

  // node's Script extends ContextifyScript, whose prototype has createCachedData.
  class ContextifyScript {
    createCachedData() {
      scriptOf(this);
      return new Uint8Array(0);
    }
  }

  class Script extends ContextifyScript {
    constructor(code, options = {}) {
      super();
      const args = scriptArgs(code, options);
      const id = compileScript(args.src, args.rec);
      scripts.set(this, { id, src: args.src, imp: args.imp });
      registry.register(this, id);
      if (args.cachedData !== undefined) this.cachedDataRejected = true;
      if (args.produceCachedData) this.cachedDataProduced = false;
    }

    runInThisContext(options) {
      const display = runArgs(options);
      const s = scriptOf(this);
      return runScript(s.id, s.src, null, display, s.imp);
    }

    runInContext(contextifiedObject, options) {
      validateContext(contextifiedObject);
      const display = runArgs(options);
      const s = scriptOf(this);
      return runScript(s.id, s.src, contexts.get(contextifiedObject), display, s.imp);
    }

    runInNewContext(contextObject, options) {
      const context = createContext(contextObject, contextArgs(options, contextObject));
      return this.runInContext(context, options);
    }
  }

  function createScript(code, options) {
    return new Script(code, options);
  }

  function runInThisContext(code, options) {
    const o = typeof options === 'string' ? { filename: options } : options;
    return runOnce(scriptArgs(code, o), null, o);
  }

  function runInContext(code, contextifiedObject, options) {
    validateContext(contextifiedObject);
    const o = typeof options === 'string' ? { filename: options } : { ...options };
    o[kParsingContext] = contextifiedObject;
    return runOnce(scriptArgs(code, o), contexts.get(contextifiedObject), o);
  }

  function runInNewContext(code, contextObject, options) {
    const o = typeof options === 'string' ? { filename: options } : options;
    const context = createContext(contextObject, contextArgs(o, contextObject));
    const o2 = { ...o, [kParsingContext]: context };
    return runOnce(scriptArgs(code, o2), contexts.get(context), o2);
  }

  // ---- compileFunction -------------------------------------------------------------------------

  // A parameter name is one identifier: no space and no punctuation, so it cannot leave the
  // parameter list of the wrapper (node 24 aborts on such a name).
  const badParam = /[\s(){}[\],;:=.+\-*\/%!?<>|&^~'"`@#]/;

  // The function is made by a wrapper script on one line, so the lines of `code` keep their
  // numbers; the columns of its first line move by the wrapper text (HH-5, a compile_function
  // hook, gives true columns). Each context extension is a `with` scope around the function,
  // the last one innermost. n.evaluate gets the parameter text and the body too: after the
  // wrapper compiles, and before it runs, node/vm.rs checks that the body alone is a function
  // body, so a body that closes the function early (`}); f(); (function () {`) is a
  // SyntaxError and none of its code runs (as node, which parses the body alone; Codex rt-vm
  // finding 1). import() in the function uses the ep9_rt loader (see the file comment).
  function compileFunction(code, params, options = {}) {
    validateString(code, 'code');
    validateObject(options, 'options');
    if (params !== undefined) {
      validateArray(params, 'params');
      for (let i = 0; i < params.length; i++) validateString(params[i], `params[${i}]`);
    }
    const {
      filename = '',
      columnOffset = 0,
      lineOffset = 0,
      cachedData = undefined,
      produceCachedData = false,
      parsingContext = undefined,
      contextExtensions = [],
      importModuleDynamically,
    } = options;
    validateString(filename, 'options.filename');
    validateInt32(columnOffset, 'options.columnOffset');
    validateInt32(lineOffset, 'options.lineOffset');
    if (cachedData !== undefined) validateBuffer(cachedData, 'options.cachedData');
    validateBoolean(produceCachedData, 'options.produceCachedData');
    if (parsingContext !== undefined) {
      if (typeof parsingContext !== 'object' || parsingContext === null || !isContext(parsingContext)) {
        throw invalidArgType('options.parsingContext', 'Context', parsingContext);
      }
    }
    validateArray(contextExtensions, 'options.contextExtensions');
    for (let i = 0; i < contextExtensions.length; i++) {
      validateObject(contextExtensions[i], `options.contextExtensions[${i}]`, kAllowNull);
    }
    validateImport(importModuleDynamically);
    const names = params === undefined ? [] : params;
    for (const p of names) {
      if (p === '' || badParam.test(p)) throw new SyntaxErrorCtor(`Invalid parameter name: ${JSON.stringify(p)}`);
    }
    const exts = contextExtensions.filter((e) => e !== null);
    const inner = `function (${names.join(', ')}) {`;
    const prefix = exts.length === 0 ? `(${inner}` : `(function () { with (this) return ${'function () { with (this) return '.repeat(exts.length - 1)}${inner}`;
    const suffix = exts.length === 0 ? '\n})' : `\n}${' }'.repeat(exts.length - 1)} })`;
    const src = sourceOf(code, filename, lineOffset, columnOffset, prefix, suffix);
    const rec = parsingContext === undefined ? null : contexts.get(parsingContext);
    if (rec !== null) enter(rec);
    const out = [];
    let f;
    try {
      f = n.evaluate(src.text, fileOf(filename), rec === null ? undefined : rec.global, out, names.join(','), code, lineOffset, columnOffset);
    } catch (e) {
      if (out.length === 3) decorate(e, src, out[0], out[1], out[2]);
      throw e;
    }
    for (const e of exts) f = ReflectApply(f, e, []);
    if (produceCachedData) f.cachedDataProduced = false;
    if (cachedData !== undefined) f.cachedDataRejected = true;
    return f;
  }

  const constants = Object.create(null);
  constants.USE_MAIN_CONTEXT_DEFAULT_LOADER = USE_MAIN_CONTEXT_DEFAULT_LOADER;
  constants.DONT_CONTEXTIFY = DONT_CONTEXTIFY;
  Object.freeze(constants);

  return {
    Script,
    createContext,
    createScript,
    runInContext,
    runInNewContext,
    runInThisContext,
    isContext,
    compileFunction,
    constants,
  };
})
