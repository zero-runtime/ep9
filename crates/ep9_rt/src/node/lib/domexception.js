// Ported for ep9 from Node.js lib/internal/per_context/domexception.js (the DOMException
// class: the constructor with the cause option, the name, message and code getters, the
// legacy code constants, the ERR_INVALID_THIS form of throwInvalidThisError, and the clone
// and deserialize steps of [messaging_clone_symbol] and [messaging_deserialize_symbol]). MIT
// (THIRD-PARTY-LICENSE, "Node.js"). Read from the node v26.14.0 source; v24.22.1 (the e2e
// reference node) has the same DOMException and no QuotaExceededError, so this port has none.
// ep9 changes: no primordials (plain built-ins, read when the file runs); no
// transfer_mode_private_symbol (the brand is the internals map: `isDOMException` below); the
// stack of a new DOMException gets node's first line (`name: message`) at once, since an ep9
// error keeps the stack text it was made with (node formats it at the first read); the file is
// one function expression.
//
// The DOMException of ep9_rt (map M4 W6, piece P1 CLONE): the global `DOMException` and the
// DataCloneError of structuredClone (src/clone/).
//
// The completion value is a function; node/mod.rs calls it once, at the first read of the
// global DOMException or the first DataCloneError, and keeps the result in
// K.mods["ep9:domexception"]: { DOMException, isDOMException, dataOf, fill }.
//   isDOMException(v)                 true if v is a DOMException (reads no property)
//   dataOf(v)                         { name, message, stack } of a DOMException (node's clone
//                                     step; it reads v.stack: the writer calls it after the
//                                     value is written and the transferred buffers are detached)
//   fill(self, name, message, stack)  node's deserialize step on `self`, a `new DOMException()`
// structuredClone runs this code inside the clone, so it calls no built-in that user code can
// change after this file runs: each one is read here and called through `call`.
(function () {
  'use strict';

  const ObjectDefineProperty = Object.defineProperty;
  const ObjectDefineProperties = Object.defineProperties;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const ErrorCtor = Error;
  const ErrorPrototype = Error.prototype;
  const TypeErrorCtor = TypeError;
  const WeakMapGet = WeakMap.prototype.get;
  const WeakMapHas = WeakMap.prototype.has;
  const WeakMapSet = WeakMap.prototype.set;
  const StringPrototypeIndexOf = String.prototype.indexOf;
  const StringPrototypeSlice = String.prototype.slice;
  const MapGet = Map.prototype.get;
  const MapSet = Map.prototype.set;
  const SetHas = Set.prototype.has;
  const call = Function.prototype.call.bind(Function.prototype.call);

  function throwInvalidThisError(Base, type) {
    const err = new Base();
    const key = 'ERR_INVALID_THIS';
    ObjectDefineProperties(err, {
      message: {
        __proto__: null,
        value: `Value of "this" must be of ${type}`,
        enumerable: false,
        writable: true,
        configurable: true,
      },
      toString: {
        __proto__: null,
        value: function toString() {
          return `${this.name} [${key}]: ${this.message}`;
        },
        enumerable: false,
        writable: true,
        configurable: true,
      },
    });
    err.code = key;
    throw err;
  }

  const internalsMap = new WeakMap();
  const nameToCodeMap = new Map();

  // These were removed from the error names table.
  // See https://github.com/heycam/webidl/pull/946.
  const disusedNamesSet = new Set()
    .add('DOMStringSizeError')
    .add('NoDataAllowedError')
    .add('ValidationError');

  // The first line of node's stack text: the error's toString (ep9: set at once, see above).
  function fixStack(self, name, message) {
    const st = self.stack;
    if (typeof st !== 'string') return;
    const nl = call(StringPrototypeIndexOf, st, '\n');
    const head = message === '' ? name : `${name}: ${message}`;
    self.stack = nl < 0 ? head : head + call(StringPrototypeSlice, st, nl);
  }

  // The DOMException WebIDL interface defines that:
  // - ObjectGetPrototypeOf(DOMException) === Function.
  // - ObjectGetPrototypeOf(DOMException.prototype) === Error.prototype.
  // Thus, we can not simply use the pattern of `class DOMException extends Error` and call
  // `super()` to construct an object. The `super` in `super()` call in the constructor will
  // be resolved to `Function`, instead of `Error`. Use the trick of return overriding to
  // create an object with the `[[ErrorData]]` internal slot.
  class DOMException {
    constructor(message = '', options = 'Error') {
      // Invokes the Error constructor to create an object with the [[ErrorData]]
      // internal slot.
      const self = new ErrorCtor();
      // Use `new.target.prototype` to support DOMException subclasses.
      ObjectSetPrototypeOf(self, new.target.prototype);

      let internals;
      if (options && typeof options === 'object') {
        const { name } = options;
        internals = {
          message: `${message}`,
          name: `${name}`,
        };
        call(WeakMapSet, internalsMap, self, internals);

        if ('cause' in options) {
          ObjectDefineProperty(self, 'cause', {
            __proto__: null,
            value: options.cause,
            configurable: true,
            writable: true,
            enumerable: false,
          });
        }
      } else {
        internals = {
          message: `${message}`,
          name: `${options}`,
        };
        call(WeakMapSet, internalsMap, self, internals);
      }
      fixStack(self, internals.name, internals.message);
      // Return the error object as the return overriding of the constructor.
      return self;
    }

    get name() {
      const internals = call(WeakMapGet, internalsMap, this);
      if (internals === undefined) {
        throwInvalidThisError(TypeErrorCtor, 'DOMException');
      }
      return internals.name;
    }

    get message() {
      const internals = call(WeakMapGet, internalsMap, this);
      if (internals === undefined) {
        throwInvalidThisError(TypeErrorCtor, 'DOMException');
      }
      return internals.message;
    }

    get code() {
      const internals = call(WeakMapGet, internalsMap, this);
      if (internals === undefined) {
        throwInvalidThisError(TypeErrorCtor, 'DOMException');
      }

      if (call(SetHas, disusedNamesSet, internals.name)) {
        return 0;
      }

      const code = call(MapGet, nameToCodeMap, internals.name);
      return code === undefined ? 0 : code;
    }
  }

  const DOMExceptionPrototype = DOMException.prototype;
  ObjectSetPrototypeOf(DOMExceptionPrototype, ErrorPrototype);
  ObjectDefineProperties(DOMExceptionPrototype, {
    [Symbol.toStringTag]: { __proto__: null, configurable: true, value: 'DOMException' },
    name: { __proto__: null, enumerable: true, configurable: true },
    message: { __proto__: null, enumerable: true, configurable: true },
    code: { __proto__: null, enumerable: true, configurable: true },
  });

  for (const { 0: name, 1: codeName, 2: value } of [
    ['IndexSizeError', 'INDEX_SIZE_ERR', 1],
    ['DOMStringSizeError', 'DOMSTRING_SIZE_ERR', 2],
    ['HierarchyRequestError', 'HIERARCHY_REQUEST_ERR', 3],
    ['WrongDocumentError', 'WRONG_DOCUMENT_ERR', 4],
    ['InvalidCharacterError', 'INVALID_CHARACTER_ERR', 5],
    ['NoDataAllowedError', 'NO_DATA_ALLOWED_ERR', 6],
    ['NoModificationAllowedError', 'NO_MODIFICATION_ALLOWED_ERR', 7],
    ['NotFoundError', 'NOT_FOUND_ERR', 8],
    ['NotSupportedError', 'NOT_SUPPORTED_ERR', 9],
    ['InUseAttributeError', 'INUSE_ATTRIBUTE_ERR', 10],
    ['InvalidStateError', 'INVALID_STATE_ERR', 11],
    ['SyntaxError', 'SYNTAX_ERR', 12],
    ['InvalidModificationError', 'INVALID_MODIFICATION_ERR', 13],
    ['NamespaceError', 'NAMESPACE_ERR', 14],
    ['InvalidAccessError', 'INVALID_ACCESS_ERR', 15],
    ['ValidationError', 'VALIDATION_ERR', 16],
    ['TypeMismatchError', 'TYPE_MISMATCH_ERR', 17],
    ['SecurityError', 'SECURITY_ERR', 18],
    ['NetworkError', 'NETWORK_ERR', 19],
    ['AbortError', 'ABORT_ERR', 20],
    ['URLMismatchError', 'URL_MISMATCH_ERR', 21],
    ['QuotaExceededError', 'QUOTA_EXCEEDED_ERR', 22],
    ['TimeoutError', 'TIMEOUT_ERR', 23],
    ['InvalidNodeTypeError', 'INVALID_NODE_TYPE_ERR', 24],
    ['DataCloneError', 'DATA_CLONE_ERR', 25],
    // There are some more error names, but since they don't have codes assigned,
    // we don't need to care about them.
  ]) {
    const desc = { __proto__: null, enumerable: true, value };
    ObjectDefineProperty(DOMException, codeName, desc);
    ObjectDefineProperty(DOMExceptionPrototype, codeName, desc);
    call(MapSet, nameToCodeMap, name, value);
  }

  // The brand test of the clone (node: the transfer mode private symbol).
  function isDOMException(v) {
    return call(WeakMapHas, internalsMap, v);
  }

  // [messaging_clone_symbol]: see the serialization steps in
  // https://webidl.spec.whatwg.org/#dom-domexception-domexception
  function dataOf(v) {
    const internals = call(WeakMapGet, internalsMap, v);
    if (internals === undefined) return undefined;
    return {
      __proto__: null,
      message: internals.message,
      name: internals.name,
      stack: v.stack,
    };
  }

  // [messaging_deserialize_symbol]: see the deserialization steps in
  // https://webidl.spec.whatwg.org/#dom-domexception-domexception
  function fill(self, name, message, stack) {
    call(WeakMapSet, internalsMap, self, {
      message,
      name,
    });
    self.stack = stack;
  }

  return { __proto__: null, DOMException, isDOMException, dataOf, fill };
})
