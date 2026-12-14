// The URLPattern global of ep9_rt (research 38 phase U6c, route URL-U6-PATTERN): the class shape
// of node v24.22.1's URLPattern (src/node_url_pattern.cc and src/node_url_pattern.h, MIT: the
// text is in THIRD-PARTY-LICENSE, the "Node.js" entry), on the host functions of
// web/url_pattern.rs over the URLPattern port of crates/ep9_url (ada-url v4.1.1).
//
// node's class is a C++ BaseObject; here it is a function with private fields (research 38
// section 7, decision 4: HH-8, the host data slot, is not built, so the pattern lives in a slab
// of the runtime, web/url_pattern.rs):
//
//   new URLPattern(a, b, c)   ─► n.make(regexps, arguments.length, a, b, c) ─► id (node's New:
//                                the argument forms and its 4 error codes are in Rust)
//                              ─► the instance gets #id and #regexps (the RegExp objects of the
//                                pattern; Rust gives each its index there), and the registry
//                                frees the slab entry once the instance is collected (a throw
//                                before the register frees it at once)
//   p.exec(a, b), p.test(a, b) ─► n.exec / n.test(#id, #regexps, arguments.length, a, b)
//   the 8 component getters, hasRegExpGroups ─► n.get(#id, 0..8)
//
// - The constructor is a function, not a class: node's throws ERR_CONSTRUCT_CALL_REQUIRED for a
//   call with no new (a class constructor throws its own TypeError first). The private fields go
//   on `this` through a base constructor that returns its argument (State below), so a subclass
//   and Reflect.construct work as in node.
// - The brand check of each method and getter is node's signature check: a receiver that is not
//   a URLPattern throws V8's TypeError "Illegal invocation" (no code).
// - The arguments are formal parameters with defaults, and arguments.length gives the count:
//   node's C++ reads args[i], so an argument that is not given is undefined and no index
//   accessor on Object.prototype runs (arguments[i] past the end would read it). A default on
//   the first parameter keeps `length` 0, as node's.
// - The prototype is node's: the 8 getters, hasRegExpGroups (accessors: enumerable, not
//   configurable, no setter, name ''), exec and test (enumerable, writable, configurable; not
//   constructors), then constructor and @@toStringTag 'URLPattern' (not writable, not
//   enumerable). URLPattern.length is 0.
// - Captured built-ins (owner policy RT-PRIMORDIALS): the registry's register is read when this
//   file runs. The RegExp objects have a null prototype and never reach user code (research 38
//   section 7, decision 3): a patch of RegExp.prototype changes no URLPattern result (in node it
//   does, V8's RegExp::Exec calls the exec property).
//
// The completion value is a function (n) -> { URLPattern, isURLPattern }; web/url_pattern.rs
// calls it at the bootstrap, defines the global and puts both in the record K.mods["ep9:url"]
// (node:url exports the class; structuredClone refuses an instance, clone/write.rs).
(function (n) {
  'use strict';

  const TypeErrorCtor = TypeError;
  const ObjectCreate = Object.create;
  const ObjectDefineProperty = Object.defineProperty;
  const ObjectPrototype = Object.prototype;
  const SymbolToStringTag = Symbol.toStringTag;
  const FinalizationRegistryPrototypeRegister = FinalizationRegistry.prototype.register;
  const call = Function.prototype.call.bind(Function.prototype.call);

  // The slab entry of a collected URLPattern goes (n.free(id)).
  const registry = new FinalizationRegistry(n.free);

  // V8's error for a receiver that fails a signature check.
  function illegalInvocation() {
    return new TypeErrorCtor('Illegal invocation');
  }

  // A base constructor that returns its argument: `super(o)` in State makes `o` the `this` of
  // the field initializers, so the private fields are added to the URLPattern instance.
  function Stamp(o) {
    return o;
  }

  // A dead registry runs no callback, and user code can drop every holder of this closure (the
  // global, the entries of K.mods["ep9:url"] and K.mods["node:url"]): the registry would then
  // die with the last instances and their slab entries would stay. A private field on the
  // global object, which lives as long as the runtime, keeps it; user code cannot read or
  // delete the field (and must never get the registry: a register(o, id) of a live id would
  // later free a live pattern).
  class RegistryHolder extends Stamp {
    #registry = registry;
  }
  new RegistryHolder(globalThis);

  class State extends Stamp {
    #id;
    #regexps;

    constructor(o, id, regexps) {
      super(o);
      this.#id = id;
      this.#regexps = regexps;
    }

    static #is(o) {
      return typeof o === 'object' && o !== null && #id in o;
    }

    static exec(o, length, input, baseURL) {
      if (!State.#is(o)) throw illegalInvocation();
      return n.exec(o.#id, o.#regexps, length, input, baseURL);
    }

    static test(o, length, input, baseURL) {
      if (!State.#is(o)) throw illegalInvocation();
      return n.test(o.#id, o.#regexps, length, input, baseURL);
    }

    static get(o, which) {
      if (!State.#is(o)) throw illegalInvocation();
      return n.get(o.#id, which);
    }

    static is(o) {
      return State.#is(o);
    }
  }

  function URLPattern(input = undefined, baseURL = undefined, options = undefined) {
    if (new.target === undefined) {
      // node's THROW_ERR_CONSTRUCT_CALL_REQUIRED: a TypeError, then its own `code` (a [[Set]],
      // as V8's Object::Set).
      const err = new TypeErrorCtor('Cannot call constructor without `new`');
      err.code = 'ERR_CONSTRUCT_CALL_REQUIRED';
      throw err;
    }
    const regexps = [];
    const id = n.make(regexps, arguments.length, input, baseURL, options);
    try {
      new State(this, id, regexps);
      call(FinalizationRegistryPrototypeRegister, registry, this, id);
    } catch (e) {
      // A throw here (a RangeError at the stack edge, in State or in the call of register) comes
      // before register links a cell, so no callback would ever free the entry. `this` never
      // reached user code, so the entry can go now. n.free runs from this frame, where n.make
      // has just run. A termination runs no catch (the entry then stays: memory only).
      n.free(id);
      throw e;
    }
  }

  // The getters (name '', length 0) and the 2 methods (no prototype, not constructors).
  const getters = [
    function () { return State.get(this, 0); },
    function () { return State.get(this, 1); },
    function () { return State.get(this, 2); },
    function () { return State.get(this, 3); },
    function () { return State.get(this, 4); },
    function () { return State.get(this, 5); },
    function () { return State.get(this, 6); },
    function () { return State.get(this, 7); },
    function () { return State.get(this, 8); },
  ];
  const names = ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash',
    'hasRegExpGroups'];
  const methods = {
    exec(input = undefined, baseURL = undefined) {
      return State.exec(this, arguments.length, input, baseURL);
    },
    test(input = undefined, baseURL = undefined) {
      return State.test(this, arguments.length, input, baseURL);
    },
  };

  const proto = ObjectCreate(ObjectPrototype);
  for (let i = 0; i < 9; i++) {
    ObjectDefineProperty(proto, names[i], {
      __proto__: null,
      get: getters[i],
      set: undefined,
      enumerable: true,
      configurable: false,
    });
  }
  for (const name of ['exec', 'test']) {
    ObjectDefineProperty(proto, name, {
      __proto__: null,
      value: methods[name],
      writable: true,
      enumerable: true,
      configurable: true,
    });
  }
  ObjectDefineProperty(proto, 'constructor', {
    __proto__: null,
    value: URLPattern,
    writable: true,
    enumerable: false,
    configurable: true,
  });
  ObjectDefineProperty(proto, SymbolToStringTag, {
    __proto__: null,
    value: 'URLPattern',
    writable: false,
    enumerable: false,
    configurable: true,
  });
  URLPattern.prototype = proto;

  // isURLPattern(v): the brand check of the structuredClone refusal (node's URLPattern is a
  // BaseObject that is not cloneable: DataCloneError).
  return { __proto__: null, URLPattern, isURLPattern: State.is };
});
