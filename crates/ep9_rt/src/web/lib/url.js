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
//
// (The header above is the one of lib/querystring.js; unescapeBuffer below comes from it.)
//
// Ported for ep9 from Node.js lib/internal/url.js: the URL class (URLContext, URL: constructor,
// parse, canParse, toString, toJSON, the getters and setters, searchParams, origin,
// [util.inspect.custom], @@toStringTag) and the URLSearchParams part (URLSearchParamsIterator,
// URLSearchParams: constructor, size, append, delete, get, getAll, has, set, sort, entries,
// forEach, keys, values, toString, [util.inspect.custom], @@iterator, @@toStringTag),
// toUSVString, unescapeFormComponent, hasPercentHex, decodeFormComponent, parseParams,
// noEscape, paramHexTable, serializeParams and merge, and the functions of node:url (research
// 38 phase U4b: isURL, domainToASCII, domainToUnicode, urlToHttpOptions, getPathFromURLWin32,
// getPathFromURLPosix, fileURLToPath, pathToFileURL with the pathToFileURL wrapper of
// lib/url.js, getURLOrigin); with encodeStr, hexTable and isHexTable of
// lib/internal/querystring.js, unescapeBuffer and unhexTable of lib/querystring.js, and the
// parts of lib/internal/errors.js (makeNodeErrorWithCode, ERR_ARG_NOT_ITERABLE,
// ERR_INVALID_ARG_TYPE with kTypes, classRegExp and formatList, ERR_INVALID_ARG_VALUE,
// ERR_INVALID_FILE_URL_HOST, ERR_INVALID_FILE_URL_PATH, ERR_INVALID_THIS, ERR_INVALID_TUPLE,
// ERR_INVALID_URI, ERR_INVALID_URL, ERR_INVALID_URL_SCHEME, ERR_MISSING_ARGS,
// determineSpecificType), lib/internal/validators.js (validateFunction, validateString,
// validateObject with kValidateObjectAllowObjects) and lib/internal/util.js
// (kEnumerableProperty, kEmptyObject, getConstructorOf, removeColors) that it uses; the errors
// that src/node_url.cc throws for a bad URL (ThrowInvalidURL; THROW_ERR_INVALID_URL of
// GetOrigin) are made here. Read from the sources in the node v24.22.1 binary (the e2e
// reference node); the URL class and the node:url functions are the same in node v26.14.0's
// lib/internal/url.js and lib/url.js. Node.js is MIT: the text is in THIRD-PARTY-LICENSE (the
// "Node.js" entry).
//
// ep9 changes:
// - node's binding (internalBinding('url')) is the object `n` of 7 host functions over the
//   ep9_url crate (web/url.rs; research 38 section 8.1): n.parse(input, base, out),
//   n.canParse(input, base), n.update(href, action, value, out), n.pathToFileURL(path,
//   windows, hostname, out), n.domainToASCII(domain), n.domainToUnicode(domain),
//   n.getOrigin(input). parse, update and pathToFileURL write the 9 numbers of a URL to the
//   array `out` that this function keeps (node's binding keeps a Uint32Array, urlComponents).
//   None throws for a bad URL: node's binding throws ERR_INVALID_URL from C++ (a plain
//   TypeError with the own properties code, input and base; the input and the base are
//   well-formed, as node makes them from UTF-8), so invalidURLFromBinding() below makes that
//   error here, after the call (n.pathToFileURL gives undefined for a path that does not parse
//   and false for a UNC host that does not: node's error has the host as base only then; and
//   invalidURLOfGetOrigin() for n.getOrigin). `n` also holds n.inspect, the builtin of
//   util.inspect (node/util.rs; node: require('internal/util/inspect').inspect), n.resolvePosix
//   and n.resolveWin32, the builtins of path.posix.resolve and path.win32.resolve
//   (node/path.rs; node: require('path')), and n.platform, node's process.platform (node:
//   internal/process/per_thread platform, and isWindows of internal/util).
// - The hooks of node's static blocks (setURLSearchParamsContext, getURLSearchParamsList,
//   setURLSearchParams, setURLSearchParamsModified) and the private symbols kParseURLSymbol,
//   kCreateURLFromPosixPathSymbol and kCreateURLFromWindowsPathSymbol stay inside this
//   function: user code can reach K.mods (debt KEEP-SYM), so the record has no function that
//   reads or changes the state of an instance (the node:url functions in it use the public
//   getters and the public constructor forms only).
// - No markTransferMode: the record's isURL(v) (node's isURLInstance, a brand check) and
//   isURLSearchParams(v) are the brand checks of the structuredClone refusal (clone/write.rs;
//   node: DataCloneError "Cannot clone object of unsupported type.").
// - Not here (research 38 section 8.4): URL.createObjectURL and URL.revokeObjectURL (they need
//   Blob); of node:url, fileURLToPathBuffer (it gives a Buffer) and the legacy part of
//   lib/url.js (Url, parse, resolve, resolveObject, format: route NODE-URL).
// - unescapeBuffer writes its bytes to a Uint8Array and decodes them here as UTF-8 (node:
//   Buffer#toString, one U+FFFD per maximal subpart, as the WHATWG decoder). As in node, a code
//   unit above 0xFF that is not part of a %XX sequence keeps only its low 8 bits in this path
//   (the path runs only when decodeURIComponent throws: a bad %XX sequence in the text).
// - Captured built-ins (owner policy RT-PRIMORDIALS): every built-in method that the classes
//   call is read when this file runs and called through `call` or ReflectApply, so a later
//   patch of a prototype does not change this code. node calls some of them on the value itself
//   (parseParams and decodeFormComponent: indexOf, slice, push, replaceAll; the constructor's
//   copy of another URLSearchParams: slice; forEach: callback.call), so a patch of
//   String.prototype.indexOf, Array.prototype.slice, Array.prototype.push or
//   Function.prototype.call changes node's results and not ep9's. node's ERR_INVALID_ARG_TYPE
//   runs the array iterator over `expected` (a for...of in its message builder; ep9: an index
//   loop), so a patch of %ArrayIteratorPrototype%.next or Array.prototype[Symbol.iterator]
//   changes node's error and not ep9's: forEach(1) throws the patch's Error in node v24.22.1
//   and ERR_INVALID_ARG_TYPE in ep9.
//   Where node pushes to an array, ep9 does the steps of push (push1, push2): ToLength of the
//   length, the 2 ** 53 - 1 check, the index writes, then the length, so an index setter on a
//   prototype sees the same writes as in node, and a copy's list from a user species
//   constructor gets its length converted as in node. getAll pushes as node v24.22.1 does (node
//   v26 writes by index there). The error builders pass their arguments with
//   ReflectConstruct and ReflectApply (no array iterator), as node's do. utf8Decode (node: C++)
//   collects its code units in an array with no prototype.
//   What user code reaches on purpose stays as in node: ToString of the arguments, the iterator
//   protocol of a sequence argument, the own keys and getters of a record argument,
//   this[Symbol.iterator] in the constructor's copy test, the `size` getter and the toString of
//   a URL's URLSearchParams (node reads both when it writes the search back), the property
//   writes of a new URLContext and of an error, and the options object of a custom inspect call.
//   The 5 tables are made at their first use, so user code may run before (node: when its files
//   load). The steps that make them use no array iterator, no Array[Symbol.species] and no write
//   that an index setter on a prototype can see (tables() below).
// - The file is one function expression.
//
// The completion value is a function (n) -> { URL, URLSearchParams, isURL, isURLSearchParams,
// domainToASCII, domainToUnicode, fileURLToPath, pathToFileURL, urlToHttpOptions, getURLOrigin };
// web/url.rs calls it at the bootstrap with its host functions and keeps the record in
// K.mods["ep9:url"]; the first load of node:url copies 7 of its entries (web/url.rs
// make_node_url).
(function (n) {
  'use strict';

  // ---- captured built-ins ----

  const ArrayCtor = Array;
  const ArrayPrototype = Array.prototype;
  const ArrayIsArray = Array.isArray;
  const ArrayPrototypeJoin = Array.prototype.join;
  const ArrayPrototypeSlice = Array.prototype.slice;
  const ArrayPrototypeIncludes = Array.prototype.includes;
  const ArrayPrototypeIndexOf = Array.prototype.indexOf;
  const ArrayPrototypeSplice = Array.prototype.splice;
  const ArrayPrototypeMap = Array.prototype.map;
  const Int8ArrayCtor = Int8Array;
  const Uint8ArrayCtor = Uint8Array;
  const MapCtor = Map;
  const MapPrototypeGet = Map.prototype.get;
  const MapPrototypeSet = Map.prototype.set;
  const NumberCtor = Number;
  const NumberPrototypeToString = Number.prototype.toString;
  const ObjectDefineProperties = Object.defineProperties;
  const ObjectDefineProperty = Object.defineProperty;
  const ObjectFreeze = Object.freeze;
  const ObjectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  const ObjectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
  const ObjectGetPrototypeOf = Object.getPrototypeOf;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const ReflectApply = Reflect.apply;
  const ReflectConstruct = Reflect.construct;
  const ReflectGetOwnPropertyDescriptor = Reflect.getOwnPropertyDescriptor;
  const ReflectOwnKeys = Reflect.ownKeys;
  const StringCtor = String;
  const StringFromCharCode = String.fromCharCode;
  const StringPrototypeCharAt = String.prototype.charAt;
  const StringPrototypeCharCodeAt = String.prototype.charCodeAt;
  const StringPrototypeCodePointAt = String.prototype.codePointAt;
  const StringPrototypeEndsWith = String.prototype.endsWith;
  const StringPrototypeIncludes = String.prototype.includes;
  const StringPrototypeIndexOf = String.prototype.indexOf;
  const StringPrototypeReplace = String.prototype.replace;
  const StringPrototypeReplaceAll = String.prototype.replaceAll;
  const StringPrototypeSlice = String.prototype.slice;
  const StringPrototypeStartsWith = String.prototype.startsWith;
  const StringPrototypeToLowerCase = String.prototype.toLowerCase;
  const StringPrototypeToUpperCase = String.prototype.toUpperCase;
  const StringPrototypeToWellFormed = String.prototype.toWellFormed;
  const RegExpPrototypeExec = RegExp.prototype.exec;
  const JSONStringify = JSON.stringify;
  const SymbolCtor = Symbol;
  const SymbolIterator = Symbol.iterator;
  const SymbolToStringTag = Symbol.toStringTag;
  const TypeErrorCtor = TypeError;
  const URIErrorCtor = URIError;
  const decodeURIComponentFn = decodeURIComponent;
  // %IteratorPrototype%: the prototype of the prototype of an array iterator.
  const IteratorPrototype = ObjectGetPrototypeOf(ObjectGetPrototypeOf([][SymbolIterator]()));
  // util.inspect.custom (node: SymbolFor('nodejs.util.inspect.custom')).
  const customInspectSymbol = Symbol.for('nodejs.util.inspect.custom');
  // util.inspect (node: require('internal/util/inspect').inspect).
  const inspect = n.inspect;
  // node's isWindows (internal/util: process.platform === 'win32') and path.sep of the platform.
  const isWindows = n.platform === 'win32';
  const pathSep = isWindows ? '\\' : '/';
  const call = Function.prototype.call.bind(Function.prototype.call);

  // The steps of Array.prototype.push where node pushes (no method lookup): LengthOfArrayLike,
  // the limit check, the index writes, then the length. An index setter on a prototype sees the
  // writes as in node, and the length grows as in node when such a setter keeps a value. The
  // list of a copy can come from a user species constructor (node's slice), so its length can be
  // any value: toLength converts it as push does.
  const kMaxSafeLength = 9007199254740991; // 2 ** 53 - 1

  // ToLength with no built-in call: unary plus is ToNumber (an object runs its valueOf or
  // toString, as in push); NaN, zero and negative give 0; then trunc and the 2 ** 53 - 1 clamp.
  function toLength(v) {
    const n = +v;
    if (!(n > 0)) return 0;
    if (n >= kMaxSafeLength) return kMaxSafeLength;
    return n - (n % 1);
  }

  function pushTooLong(count, n) {
    return new TypeErrorCtor(`Pushing ${count} elements on an array-like of length ${n} is ` +
      'disallowed, as the total surpasses 2**53-1');
  }

  function push1(array, v) {
    const n = toLength(array.length);
    if (n + 1 > kMaxSafeLength) throw pushTooLong(1, n);
    array[n] = v;
    array.length = n + 1;
    return n + 1;
  }

  function push2(array, a, b) {
    const n = toLength(array.length);
    if (n + 2 > kMaxSafeLength) throw pushTooLong(2, n);
    array[n] = a;
    array[n + 1] = b;
    array.length = n + 2;
    return n + 2;
  }

  // ---- lib/internal/util.js ----

  const kEnumerableProperty = { __proto__: null };
  kEnumerableProperty.enumerable = true;
  ObjectFreeze(kEnumerableProperty);

  const kEmptyObject = ObjectFreeze({ __proto__: null });

  const colorRegExp = /\u001b\[\d\d?m/g; // eslint-disable-line no-control-regex

  function removeColors(str) {
    return call(StringPrototypeReplace, str, colorRegExp, '');
  }

  function getConstructorOf(obj) {
    while (obj) {
      const descriptor = ObjectGetOwnPropertyDescriptor(obj, 'constructor');
      if (descriptor !== undefined &&
          typeof descriptor.value === 'function' &&
          descriptor.value.name !== '') {
        return descriptor.value;
      }

      obj = ObjectGetPrototypeOf(obj);
    }

    return null;
  }

  // ---- lib/internal/errors.js ----

  const kTypes = ['string', 'function', 'number', 'object', 'Function', 'Object', 'boolean', 'bigint', 'symbol'];
  const classRegExp = /^[A-Z][a-zA-Z0-9]*$/;

  // node's NodeError form: an own enumerable `code`, a `constructor` getter that gives the base
  // class, and node's toString. ep9: the class is made at the first throw (no allocation at the
  // bootstrap), and `new ERR_X(...)` gives an instance of it. The arguments go on with
  // ReflectConstruct, not a spread (a spread runs the array iterator, which user code can patch;
  // node's builders do not run it).
  // `fnMessage` is node's form for a message that is a function in lib/internal/errors.js (its
  // case -1: ERR_MISSING_ARGS, ERR_INVALID_URL): super() with no message, then the own `code`,
  // then `message` defined with the value of the function, called with the error as `this`. The
  // other errors here have a text message in node (super(message), then `code`).
  function makeNodeErrorWithCode(Base, key, getMessage, fnMessage = false) {
    let NodeErrorClass;
    return function NodeErrorOf(...args) {
      if (NodeErrorClass === undefined) NodeErrorClass = makeNodeErrorClass(Base, key, getMessage, fnMessage);
      return ReflectConstruct(NodeErrorClass, args);
    };
  }

  function makeNodeErrorClass(Base, key, getMessage, fnMessage) {
    class NodeError extends Base {
      code = key;

      constructor(...args) {
        if (!fnMessage) {
          super(ReflectApply(getMessage, undefined, args));
          return;
        }
        super();
        ObjectDefineProperty(this, 'message', {
          __proto__: null,
          value: ReflectApply(getMessage, this, args),
          enumerable: false,
          writable: true,
          configurable: true,
        });
      }

      // node: "a workaround for wpt tests that expect that the error constructor has a `name`
      // property of the base class".
      get ['constructor']() {
        return Base;
      }

      toString() {
        return `${this.name} [${key}]: ${this.message}`;
      }
    }
    return NodeError;
  }

  function formatList(array, type = 'and') {
    switch (array.length) {
      case 0: return '';
      case 1: return `${array[0]}`;
      case 2: return `${array[0]} ${type} ${array[1]}`;
      case 3: return `${array[0]}, ${array[1]}, ${type} ${array[2]}`;
      default:
        return `${call(ArrayPrototypeJoin, call(ArrayPrototypeSlice, array, 0, -1), ', ')}, ${type} ${array[array.length - 1]}`;
    }
  }

  // util.inspect(value, { depth: -1 }) of an object with no constructor name (node's
  // determineSpecificType falls back to it).
  function inspectShallow(value) {
    const proto = ObjectGetPrototypeOf(value);
    let keys = 0;
    for (const k in value) {
      if (k !== undefined) keys++;
    }
    if (proto === null) return keys === 0 ? '[Object: null prototype] {}' : '[Object: null prototype]';
    return keys === 0 ? '{}' : '[Object]';
  }

  function determineSpecificType(value) {
    if (value === null) {
      return 'null';
    } else if (value === undefined) {
      return 'undefined';
    }
    const type = typeof value;
    switch (type) {
      case 'bigint':
        return `type bigint (${value}n)`;
      case 'number':
        if (value === 0) {
          return 1 / value === -Infinity ? 'type number (-0)' : 'type number (0)';
        } else if (value !== value) {
          return 'type number (NaN)';
        } else if (value === Infinity) {
          return 'type number (Infinity)';
        } else if (value === -Infinity) {
          return 'type number (-Infinity)';
        }
        return `type number (${value})`;
      case 'boolean':
        return value ? 'type boolean (true)' : 'type boolean (false)';
      case 'symbol':
        return `type symbol (${StringCtor(value)})`;
      case 'function':
        return `function ${value.name}`;
      case 'object': {
        const name = value.constructor?.name;
        if (typeof name === 'string' && name !== '') {
          return `an instance of ${name}`;
        }
        return `${inspectShallow(value)}`;
      }
      case 'string':
        value.length > 28 && (value = `${call(StringPrototypeSlice, value, 0, 25)}...`);
        if (call(StringPrototypeIndexOf, value, "'") === -1) {
          return `type string ('${value}')`;
        }
        return `type string (${JSONStringify(value)})`;
      default:
        return `type ${type}`;
    }
  }

  const ERR_ARG_NOT_ITERABLE = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_ARG_NOT_ITERABLE',
    (name) => `${name} must be iterable`);
  const ERR_INVALID_THIS = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_THIS',
    (type) => `Value of "this" must be of type ${type}`);
  const ERR_INVALID_TUPLE = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_TUPLE',
    (name, type) => `${name} must be an iterable ${type} tuple`);
  const ERR_INVALID_URI = makeNodeErrorWithCode(URIErrorCtor, 'ERR_INVALID_URI', () => 'URI malformed');
  const ERR_MISSING_ARGS = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_MISSING_ARGS', (...args) => {
    const len = args.length;
    const wrap = (a) => `"${a}"`;
    args = call(ArrayPrototypeMap, args,
      (a) => (ArrayIsArray(a) ? call(ArrayPrototypeJoin, call(ArrayPrototypeMap, a, wrap), ' or ') : wrap(a)));
    return `The ${formatList(args)} argument${len > 1 ? 's' : ''} must be specified`;
  }, true);
  const ERR_INVALID_ARG_TYPE = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_ARG_TYPE', (name, expected, actual) => {
    if (!ArrayIsArray(expected)) {
      expected = [expected];
    }
    let msg = 'The ';
    if (call(StringPrototypeEndsWith, name, ' argument')) {
      msg += `${name} `;
    } else {
      const type = call(StringPrototypeIncludes, name, '.') ? 'property' : 'argument';
      msg += `"${name}" ${type} `;
    }
    msg += 'must be ';
    const types = [];
    const instances = [];
    const other = [];
    for (let i = 0; i < expected.length; i++) {
      const value = expected[i];
      if (call(ArrayPrototypeIncludes, kTypes, value)) {
        push1(types, call(StringPrototypeToLowerCase, value));
      } else if (call(RegExpPrototypeExec, classRegExp, value) !== null) {
        push1(instances, value);
      } else {
        push1(other, value);
      }
    }
    if (instances.length > 0) {
      const pos = call(ArrayPrototypeIndexOf, types, 'object');
      if (pos !== -1) {
        call(ArrayPrototypeSplice, types, pos, 1);
        push1(instances, 'Object');
      }
    }
    if (types.length > 0) {
      msg += `${types.length > 1 ? 'one of type' : 'of type'} ${formatList(types, 'or')}`;
      if (instances.length > 0 || other.length > 0) msg += ' or ';
    }
    if (instances.length > 0) {
      msg += `an instance of ${formatList(instances, 'or')}`;
      if (other.length > 0) msg += ' or ';
    }
    if (other.length > 0) {
      if (other.length > 1) {
        msg += `one of ${formatList(other, 'or')}`;
      } else {
        if (call(StringPrototypeToLowerCase, other[0]) !== other[0]) msg += 'an ';
        msg += `${other[0]}`;
      }
    }
    msg += `. Received ${determineSpecificType(actual)}`;
    return msg;
  });

  // node's ERR_INVALID_URL of lib/internal/errors.js (the `set href` path): a function message
  // that writes `input`, and `base` when one is given, to the error.
  const ERR_INVALID_URL = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_URL', function (input, base = null) {
    this.input = input;

    if (base != null) {
      this.base = base;
    }

    // node: "Don't include URL in message. (See https://github.com/nodejs/node/pull/38614)"
    return 'Invalid URL';
  }, true);

  // node's ERR_INVALID_ARG_VALUE (TypeError; a function message): util.inspect of the value, cut
  // at 128 characters.
  const ERR_INVALID_ARG_VALUE = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_ARG_VALUE', (name, value, reason = 'is invalid') => {
    let inspected = inspect(value);
    if (inspected.length > 128) {
      inspected = `${call(StringPrototypeSlice, inspected, 0, 128)}...`;
    }
    const type = call(StringPrototypeIncludes, name, '.') ? 'property' : 'argument';
    return `The ${type} '${name}' ${reason}. Received ${inspected}`;
  }, true);
  // node's 'File URL host must be "localhost" or empty on %s' (a text message: util.format of
  // the platform name, a string).
  const ERR_INVALID_FILE_URL_HOST = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_FILE_URL_HOST',
    (platform) => `File URL host must be "localhost" or empty on ${platform}`);
  const ERR_INVALID_FILE_URL_PATH = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_FILE_URL_PATH', function (reason, input) {
    this.input = input;
    return `File URL path ${reason}`;
  }, true);
  // node asserts that `expected` has 1 or 2 names; this file passes one.
  const ERR_INVALID_URL_SCHEME = makeNodeErrorWithCode(TypeErrorCtor, 'ERR_INVALID_URL_SCHEME', (expected) => {
    if (typeof expected === 'string') {
      expected = [expected];
    }
    const res = expected.length === 2 ?
      `one of scheme ${expected[0]} or ${expected[1]}` :
      `of scheme ${expected[0]}`;
    return `The URL must be ${res}`;
  }, true);

  // The error of node's binding for a URL or a base that does not parse (ThrowInvalidURL of
  // src/node_url.cc): a plain TypeError "Invalid URL" (V8's Exception::TypeError), then the own
  // properties code, input and, when the base is a string, base, each written by a [[Set]] (V8's
  // Object::Set). node makes the input and the base strings from their UTF-8 form, so a lone
  // surrogate is U+FFFD in them.
  function invalidURLFromBinding(input, base) {
    const err = new TypeErrorCtor('Invalid URL');
    err.code = 'ERR_INVALID_URL';
    err.input = call(StringPrototypeToWellFormed, input);
    if (typeof base === 'string') {
      err.base = call(StringPrototypeToWellFormed, base);
    }
    return err;
  }

  // The error of node's binding GetOrigin for an input that does not parse (THROW_ERR_INVALID_URL
  // of src/node_errors.h): a plain TypeError "Invalid URL" with an own `code` (a [[Set]]).
  function invalidURLOfGetOrigin() {
    const err = new TypeErrorCtor('Invalid URL');
    err.code = 'ERR_INVALID_URL';
    return err;
  }

  // ---- lib/internal/validators.js ----

  function validateFunction(value, name) {
    if (typeof value !== 'function') throw new ERR_INVALID_ARG_TYPE(name, 'Function', value);
  }

  function validateString(value, name) {
    if (typeof value !== 'string') throw new ERR_INVALID_ARG_TYPE(name, 'string', value);
  }

  // node's validateObject(value, name, kValidateObjectAllowObjects): an object, an array or a
  // function; not null.
  function validateObjectAllowObjects(value, name) {
    if (value === null || (typeof value !== 'object' && typeof value !== 'function')) {
      throw new ERR_INVALID_ARG_TYPE(name, 'Object', value);
    }
  }

  // ---- lib/internal/querystring.js ----

  // ep9: the 5 tables of this file (hexTable, isHexTable, unhexTable, noEscape, paramHexTable)
  // are made at their first use, by tables() below (no allocation at the bootstrap). node makes
  // them when its files load, before user code runs. Here user code can run first, so the steps
  // that make them are ones that user code cannot patch: an Int8Array is filled by index from
  // the literal (node: new Int8Array(literal), which runs the array iterator), and a hex table is
  // filled while it has no prototype (an index setter on Array.prototype or Object.prototype
  // does not see the writes).
  let hexTable;
  let isHexTable;
  let unhexTable;
  let noEscape;
  let paramHexTable;

  function makeHexTable() {
    const table = new ArrayCtor(256);
    ObjectSetPrototypeOf(table, null);
    for (let i = 0; i < 256; ++i) {
      table[i] = '%' + call(StringPrototypeToUpperCase, (i < 16 ? '0' : '') + call(NumberPrototypeToString, i, 16));
    }
    ObjectSetPrototypeOf(table, ArrayPrototype);
    return table;
  }

  // ep9: a new Int8Array with the values of an array literal, copied by index (the literal's
  // elements are its own; a write to an Int8Array index does not walk the prototype chain).
  function int8Table(list) {
    const n = list.length;
    const table = new Int8ArrayCtor(n);
    for (let i = 0; i < n; i++) table[i] = list[i];
    return table;
  }

  const makeIsHexTable = () => int8Table([
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0 - 15
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 16 - 31
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 32 - 47
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, // 48 - 63
    0, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 64 - 79
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 80 - 95
    0, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 96 - 111
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 112 - 127
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 128 ...
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // ... 256
  ]);

  function encodeStr(str, noEscapeTable, hexTable) {
    const len = str.length;
    if (len === 0) return '';

    let out = '';
    let lastPos = 0;
    let i = 0;

    outer:
    for (; i < len; i++) {
      let c = call(StringPrototypeCharCodeAt, str, i);

      // ASCII
      while (c < 0x80) {
        if (noEscapeTable[c] !== 1) {
          if (lastPos < i) out += call(StringPrototypeSlice, str, lastPos, i);
          lastPos = i + 1;
          out += hexTable[c];
        }

        if (++i === len) break outer;

        c = call(StringPrototypeCharCodeAt, str, i);
      }

      if (lastPos < i) out += call(StringPrototypeSlice, str, lastPos, i);

      // Multi-byte characters ...
      if (c < 0x800) {
        lastPos = i + 1;
        out += hexTable[0xC0 | (c >> 6)] +
               hexTable[0x80 | (c & 0x3F)];
        continue;
      }
      if (c < 0xD800 || c >= 0xE000) {
        lastPos = i + 1;
        out += hexTable[0xE0 | (c >> 12)] +
               hexTable[0x80 | ((c >> 6) & 0x3F)] +
               hexTable[0x80 | (c & 0x3F)];
        continue;
      }
      // Surrogate pair
      ++i;

      // node: "This branch should never happen because all URLSearchParams entries should
      // already be converted to USVString."
      if (i >= len) throw new ERR_INVALID_URI();

      const c2 = call(StringPrototypeCharCodeAt, str, i) & 0x3FF;

      lastPos = i + 1;
      c = 0x10000 + (((c & 0x3FF) << 10) | c2);
      out += hexTable[0xF0 | (c >> 18)] +
             hexTable[0x80 | ((c >> 12) & 0x3F)] +
             hexTable[0x80 | ((c >> 6) & 0x3F)] +
             hexTable[0x80 | (c & 0x3F)];
    }
    if (lastPos === 0) return str;
    if (lastPos < len) return out + call(StringPrototypeSlice, str, lastPos);
    return out;
  }

  // ---- lib/querystring.js ----

  const makeUnhexTable = () => int8Table([
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 0 - 15
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 16 - 31
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 32 - 47
    +0, +1, +2, +3, +4, +5, +6, +7, +8, +9, -1, -1, -1, -1, -1, -1, // 48 - 63
    -1, 10, 11, 12, 13, 14, 15, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 64 - 79
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 80 - 95
    -1, 10, 11, 12, 13, 14, 15, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 96 - 111
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 112 - 127
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, // 128 ...
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,
    -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1,  // ... 255
  ]);

  // node's unescapeBuffer (decodeSpaces is never set on this path): the bytes of `s` with each
  // %XX sequence decoded. ep9: a Uint8Array and its length (node: a Buffer, cut to the length).
  // As a Buffer does, the array keeps the low 8 bits of a code unit above 0xFF.
  function unescapeBytes(s) {
    if (unhexTable === undefined) tables();
    const out = new Uint8ArrayCtor(s.length);
    let index = 0;
    let outIndex = 0;
    let currentChar;
    let nextChar;
    let hexHigh;
    let hexLow;
    const maxLength = s.length - 2;
    while (index < s.length) {
      currentChar = call(StringPrototypeCharCodeAt, s, index);
      if (currentChar === 37 /* '%' */ && index < maxLength) {
        currentChar = call(StringPrototypeCharCodeAt, s, ++index);
        hexHigh = unhexTable[currentChar];
        if (!(hexHigh >= 0)) {
          out[outIndex++] = 37; // '%'
          continue;
        } else {
          nextChar = call(StringPrototypeCharCodeAt, s, ++index);
          hexLow = unhexTable[nextChar];
          if (!(hexLow >= 0)) {
            out[outIndex++] = 37; // '%'
            index--;
          } else {
            currentChar = hexHigh * 16 + hexLow;
          }
        }
      }
      out[outIndex++] = currentChar;
      index++;
    }
    return { bytes: out, length: outIndex };
  }

  // Buffer#toString() of node (utf8): the WHATWG UTF-8 decoder, one U+FFFD per maximal subpart.
  // node does this step in C++, so `units` has no prototype: an index setter on Array.prototype
  // or Object.prototype does not see its writes.
  function utf8Decode(bytes, length) {
    let out = '';
    const units = [];
    ObjectSetPrototypeOf(units, null);
    let n = 0;
    let needed = 0;
    let seen = 0;
    let cp = 0;
    let lower = 0x80;
    let upper = 0xBF;
    for (let i = 0; i < length; i++) {
      const b = bytes[i];
      if (needed === 0) {
        if (b <= 0x7F) {
          units[n++] = b;
        } else if (b >= 0xC2 && b <= 0xDF) {
          needed = 1;
          cp = b & 0x1F;
        } else if (b >= 0xE0 && b <= 0xEF) {
          if (b === 0xE0) lower = 0xA0;
          if (b === 0xED) upper = 0x9F;
          needed = 2;
          cp = b & 0xF;
        } else if (b >= 0xF0 && b <= 0xF4) {
          if (b === 0xF0) lower = 0x90;
          if (b === 0xF4) upper = 0x8F;
          needed = 3;
          cp = b & 0x7;
        } else {
          units[n++] = 0xFFFD;
        }
      } else if (b < lower || b > upper) {
        cp = 0;
        needed = 0;
        seen = 0;
        lower = 0x80;
        upper = 0xBF;
        units[n++] = 0xFFFD;
        i--; // The byte starts again.
      } else {
        lower = 0x80;
        upper = 0xBF;
        cp = (cp << 6) | (b & 0x3F);
        if (++seen === needed) {
          if (cp > 0xFFFF) {
            cp -= 0x10000;
            units[n++] = 0xD800 | (cp >> 10);
            units[n++] = 0xDC00 | (cp & 0x3FF);
          } else {
            units[n++] = cp;
          }
          cp = 0;
          needed = 0;
          seen = 0;
        }
      }
      if (n >= 8192) {
        out += ReflectApply(StringFromCharCode, undefined, units);
        units.length = 0;
        n = 0;
      }
    }
    if (needed !== 0) units[n++] = 0xFFFD;
    if (n > 0) out += ReflectApply(StringFromCharCode, undefined, units);
    return out;
  }

  // ---- lib/internal/url.js ----

  const contextForInspect = SymbolCtor('context');

  // node's url_update_action (the `action` argument of n.update).
  const updateActions = {
    __proto__: null,
    kProtocol: 0,
    kHost: 1,
    kHostname: 2,
    kPort: 3,
    kUsername: 4,
    kPassword: 5,
    kPathname: 6,
    kSearch: 7,
    kHash: 8,
    kHref: 9,
  };

  // node's binding_data->urlComponents: n.parse and n.update write the 9 numbers of the URL they
  // give back here (protocol_end, username_end, host_start, host_end, port, pathname_start,
  // search_start, hash_start, scheme_type). Only this function sees it. ep9: a plain array of 9
  // own elements (node: a Uint32Array). Research 38 section 8.1 measured the 3 forms once (U4,
  // 100,000 new URL, release, Mac, M): this array 57-59 ms, a Uint32Array 64-67 ms, an array
  // returned by n.parse 68-69 ms.
  const urlComponents = [0, 0, 0, 0, 0, 0, 0, 0, 0];

  /**
   * node: "Copy href and the latest `urlComponents` snapshot into a URLContext. Property
   * assignment order matches the historical URLContext fields so
   * `util.inspect(..., { showHidden: true })` stays stable."
   * @param {object} ctx
   * @param {string} href
   */
  function setURLContextFromBinding(ctx, href) {
    const c = urlComponents;
    ctx.href = href;
    ctx.protocol_end = c[0];
    ctx.username_end = c[1];
    ctx.host_start = c[2];
    ctx.host_end = c[3];
    ctx.pathname_start = c[5];
    ctx.search_start = c[6];
    ctx.hash_start = c[7];
    ctx.port = c[4];
    ctx.scheme_type = c[8];
  }

  // node: "This class provides the internal state of a URL object. An instance of this class is
  // stored in every URL object and is accessed internally by setters and getters. It roughly
  // corresponds to the concept of a URL record in the URL Standard, with a few differences. It is
  // also the object transported to the C++ binding."
  // Refs: https://url.spec.whatwg.org/#concept-url
  //
  // scheme_type refers to ada::scheme::type:
  //   HTTP = 0, NOT_SPECIAL = 1, HTTPS = 2, WS = 3, FTP = 4, WSS = 5, FILE = 6
  class URLContext {
    // node: "This is the maximum value uint32_t can get. Ada uses uint32_t(-1) for declaring
    // omitted values."
    static #omitted = 4294967295;

    /**
     * @param {string} [href] Parsed href. node: "When omitted, create an empty context (used by
     *   `URL.parse` on invalid input). When provided, `bindingUrl.parse` / `update` has just
     *   written `urlComponents`."
     */
    constructor(href) {
      if (href === undefined) {
        this.href = '';
        this.protocol_end = 0;
        this.username_end = 0;
        this.host_start = 0;
        this.host_end = 0;
        this.pathname_start = 0;
        this.search_start = 0;
        this.hash_start = 0;
        this.port = 0;
        this.scheme_type = 1;
        this.searchParams = undefined;          // the URLSearchParams of the URL, made on first use
        this.searchParamsModified = false;
        return;
      }
      // C1 (R39 ticket A-2): the stores of setURLContextFromBinding, in its order, with no second call.
      const c = urlComponents;
      this.href = href;
      this.protocol_end = c[0];
      this.username_end = c[1];
      this.host_start = c[2];
      this.host_end = c[3];
      this.pathname_start = c[5];
      this.search_start = c[6];
      this.hash_start = c[7];
      this.port = c[4];
      this.scheme_type = c[8];
      this.searchParams = undefined;          // the URLSearchParams of the URL, made on first use
      this.searchParamsModified = false;
    }

    get hasPort() {
      return this.port !== URLContext.#omitted;
    }

    get hasSearch() {
      return this.search_start !== URLContext.#omitted;
    }

    get hasHash() {
      return this.hash_start !== URLContext.#omitted;
    }
  }

  // The 2 link fields of the state (R39 ticket A-2, S-MIN): node keeps the link in private
  // fields of URL, so user code never sees these 2 writes. Writable data properties of the same
  // names here take each write first: it makes an own property of the new URLContext and never
  // reaches Object.prototype, where user code may have put a setter, a getter or a read-only
  // property of either name. The 10 node writes still reach it, as in node.
  ObjectDefineProperties(URLContext.prototype, {
    searchParams: { __proto__: null, configurable: true, writable: true, value: undefined },
    searchParamsModified: { __proto__: null, configurable: true, writable: true, value: false },
  });

  // node's hooks between the two classes, set by their static blocks. Only this function sees
  // them (user code can reach K.mods).
  let setURLSearchParamsModified;
  let setURLSearchParamsContext;
  let getURLSearchParamsList;
  let setURLSearchParams;
  let isURLSearchParams;
  // node: "Brand check for URL instances created by this realm's URL constructor."
  let isURLInstance;

  class URLSearchParamsIterator {
    #target;
    #kind;
    #index;

    // https://heycam.github.io/webidl/#dfn-default-iterator-object
    constructor(target, kind) {
      this.#target = target;
      this.#kind = kind;
      this.#index = 0;
    }

    next() {
      if (typeof this !== 'object' || this === null || !(#target in this))
        throw new ERR_INVALID_THIS('URLSearchParamsIterator');

      const index = this.#index;
      const values = getURLSearchParamsList(this.#target);
      const len = values.length;
      if (index >= len) {
        return {
          value: undefined,
          done: true,
        };
      }

      const name = values[index];
      const value = values[index + 1];
      this.#index = index + 2;

      let result;
      if (this.#kind === 'key') {
        result = name;
      } else if (this.#kind === 'value') {
        result = value;
      } else {
        result = [name, value];
      }

      return {
        value: result,
        done: false,
      };
    }

    [customInspectSymbol](recurseTimes, ctx) {
      if (!this || typeof this !== 'object' || !(#target in this))
        throw new ERR_INVALID_THIS('URLSearchParamsIterator');

      if (typeof recurseTimes === 'number' && recurseTimes < 0)
        return ctx.stylize('[Object]', 'special');

      const innerOpts = { ...ctx };
      if (recurseTimes !== null) {
        innerOpts.depth = recurseTimes - 1;
      }
      const index = this.#index;
      const values = getURLSearchParamsList(this.#target);
      const output = [];
      for (let i = index; i < values.length; i++) {
        const isKey = ((i - index) % 2) === 0;
        if (this.#kind === 'key') {
          if (isKey) push1(output, values[i]);
        } else if (!isKey) {
          push1(output, this.#kind === 'value' ? values[i] : [values[i - 1], values[i]]);
        }
      }
      const hasBreak = call(StringPrototypeIncludes, inspect(output, innerOpts), '\n');
      const outputStrs = call(ArrayPrototypeMap, output, (p) => inspect(p, innerOpts));
      let outputStr;
      if (hasBreak) {
        outputStr = `\n  ${call(ArrayPrototypeJoin, outputStrs, ',\n  ')}`;
      } else {
        outputStr = ` ${call(ArrayPrototypeJoin, outputStrs, ', ')}`;
      }
      return `${this[SymbolToStringTag]} {${outputStr} }`;
    }
  }

  // https://heycam.github.io/webidl/#dfn-iterator-prototype-object
  delete URLSearchParamsIterator.prototype.constructor;
  ObjectSetPrototypeOf(URLSearchParamsIterator.prototype, IteratorPrototype);

  ObjectDefineProperties(URLSearchParamsIterator.prototype, {
    [SymbolToStringTag]: { __proto__: null, configurable: true, value: 'URLSearchParams Iterator' },
    next: kEnumerableProperty,
  });

  class URLSearchParams {
    #searchParams = [];

    // "associated url object"
    #context;

    // node: "Cached application/x-www-form-urlencoded serialization. Cleared on mutation so
    // repeated toString()/URL.href reads stay cheap."
    #serialized;

    static {
      setURLSearchParamsContext = (obj, ctx) => {
        obj.#context = ctx;
      };
      getURLSearchParamsList = (obj) => obj.#searchParams;
      setURLSearchParams = (obj, query) => {
        obj.#serialized = undefined;
        if (query === undefined) {
          obj.#searchParams = [];
        } else {
          obj.#searchParams = parseParams(query);
        }
      };
      isURLSearchParams = (obj) => typeof obj === 'object' && obj !== null && #searchParams in obj;
    }

    #markUpdated() {
      this.#serialized = undefined;
      if (this.#context) {
        setURLSearchParamsModified(this.#context);
      }
    }

    // node: "URL Standard says the default value is '', but as undefined and '' have the same
    // result, undefined is used to prevent unnecessary parsing. Default parameter is necessary
    // to keep URLSearchParams.length === 0 in accordance with Web IDL spec."
    constructor(init = undefined) {
      if (init === undefined) {
        // Do nothing
      } else if (init !== null && (typeof init === 'object' || typeof init === 'function')) {
        const method = init[SymbolIterator];
        if (method === this[SymbolIterator] && #searchParams in init) {
          // node: "While the spec does not have this branch, we can use it as a shortcut to
          // avoid having to go through the costly generic iterator."
          const childParams = init.#searchParams;
          this.#searchParams = call(ArrayPrototypeSlice, childParams);
          this.#serialized = init.#serialized;
        } else if (method != null) {
          // Sequence<sequence<USVString>>
          if (typeof method !== 'function') {
            throw new ERR_ARG_NOT_ITERABLE('Query pairs');
          }

          // node: "The following implementation differs from the URL specification: ... Node.js
          // merges the iteration and converting iterations into a single iteration."
          const list = this.#searchParams;
          for (const pair of init) {
            if (pair == null) {
              throw new ERR_INVALID_TUPLE('Each query pair', '[name, value]');
            } else if (ArrayIsArray(pair)) {
              // If innerSequence's size is not 2, then throw a TypeError.
              if (pair.length !== 2) {
                throw new ERR_INVALID_TUPLE('Each query pair', '[name, value]');
              }
              // Append (innerSequence[0], innerSequence[1]) to query's list.
              const name = toUSVString(pair[0]);
              const value = toUSVString(pair[1]);
              push2(list, name, value);
            } else {
              if (((typeof pair !== 'object' && typeof pair !== 'function') ||
                  typeof pair[SymbolIterator] !== 'function')) {
                throw new ERR_INVALID_TUPLE('Each query pair', '[name, value]');
              }

              let length = 0;

              for (const element of pair) {
                length++;
                push1(list, toUSVString(element));
              }

              // If innerSequence's size is not 2, then throw a TypeError.
              if (length !== 2) {
                throw new ERR_INVALID_TUPLE('Each query pair', '[name, value]');
              }
            }
          }
        } else {
          // Record<USVString, USVString>
          // Need to use reflection APIs for full spec compliance.
          const visited = new MapCtor();
          const keys = ReflectOwnKeys(init);
          const list = this.#searchParams;
          for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            const desc = ReflectGetOwnPropertyDescriptor(init, key);
            if (desc !== undefined && desc.enumerable) {
              const typedKey = toUSVString(key);
              const typedValue = toUSVString(init[key]);

              // Two different keys may become the same USVString after normalization.
              // In that case, we retain the later one. Refer to WPT.
              const keyIdx = call(MapPrototypeGet, visited, typedKey);
              if (keyIdx !== undefined) {
                list[keyIdx] = typedValue;
              } else {
                call(MapPrototypeSet, visited, typedKey, push2(list, typedKey, typedValue) - 1);
              }
            }
          }
        }
      } else {
        // https://url.spec.whatwg.org/#dom-urlsearchparams-urlsearchparams
        init = toUSVString(init);
        this.#searchParams = init ? parseParams(init) : [];
      }
    }

    [customInspectSymbol](recurseTimes, ctx) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (typeof recurseTimes === 'number' && recurseTimes < 0)
        return ctx.stylize('[Object]', 'special');

      const separator = ', ';
      const innerOpts = { ...ctx };
      if (recurseTimes !== null) {
        innerOpts.depth = recurseTimes - 1;
      }
      const innerInspect = (v) => inspect(v, innerOpts);

      const list = this.#searchParams;
      const output = [];
      for (let i = 0; i < list.length; i += 2)
        push1(
          output,
          `${innerInspect(list[i])} => ${innerInspect(list[i + 1])}`);

      let length = -separator.length;
      for (let i = 0; i < output.length; i++) {
        length += removeColors(output[i]).length + separator.length;
      }
      if (length > ctx.breakLength) {
        return `${this.constructor.name} {\n` +
        `  ${call(ArrayPrototypeJoin, output, ',\n  ')} }`;
      } else if (output.length) {
        return `${this.constructor.name} { ` +
        `${call(ArrayPrototypeJoin, output, separator)} }`;
      }
      return `${this.constructor.name} {}`;
    }

    get size() {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');
      return this.#searchParams.length / 2;
    }

    append(name, value) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (arguments.length < 2) {
        throw new ERR_MISSING_ARGS('name', 'value');
      }

      name = toUSVString(name);
      value = toUSVString(value);
      push2(this.#searchParams, name, value);
      this.#markUpdated();
    }

    delete(name, value = undefined) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (arguments.length < 1) {
        throw new ERR_MISSING_ARGS('name');
      }

      const list = this.#searchParams;
      name = toUSVString(name);
      const { length } = list;
      let write = 0;

      if (value !== undefined) {
        value = toUSVString(value);
        for (let i = 0; i < length; i += 2) {
          if (list[i] === name && list[i + 1] === value) {
            continue;
          }
          if (write !== i) {
            list[write] = list[i];
            list[write + 1] = list[i + 1];
          }
          write += 2;
        }
      } else {
        for (let i = 0; i < length; i += 2) {
          if (list[i] === name) {
            continue;
          }
          if (write !== i) {
            list[write] = list[i];
            list[write + 1] = list[i + 1];
          }
          write += 2;
        }
      }

      if (write !== length) {
        list.length = write;
        this.#serialized = undefined;
      }

      if (this.#context) {
        setURLSearchParamsModified(this.#context);
      }
    }

    get(name) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (arguments.length < 1) {
        throw new ERR_MISSING_ARGS('name');
      }

      const list = this.#searchParams;
      name = toUSVString(name);
      const { length } = list;
      for (let i = 0; i < length; i += 2) {
        if (list[i] === name) {
          return list[i + 1];
        }
      }
      return null;
    }

    getAll(name) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (arguments.length < 1) {
        throw new ERR_MISSING_ARGS('name');
      }

      const list = this.#searchParams;
      const values = [];
      name = toUSVString(name);
      const { length } = list;
      for (let i = 0; i < length; i += 2) {
        if (list[i] === name) {
          push1(values, list[i + 1]);
        }
      }
      return values;
    }

    has(name, value = undefined) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (arguments.length < 1) {
        throw new ERR_MISSING_ARGS('name');
      }

      const list = this.#searchParams;
      name = toUSVString(name);

      if (value !== undefined) {
        value = toUSVString(value);
      }

      const { length } = list;
      for (let i = 0; i < length; i += 2) {
        if (list[i] === name) {
          if (value === undefined || list[i + 1] === value) {
            return true;
          }
        }
      }

      return false;
    }

    set(name, value) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (arguments.length < 2) {
        throw new ERR_MISSING_ARGS('name', 'value');
      }

      const list = this.#searchParams;
      name = toUSVString(name);
      value = toUSVString(value);
      const { length } = list;

      // If there are any name-value pairs whose name is `name`, in `list`, set
      // the value of the first such name-value pair to `value` and remove the
      // others.
      let found = false;
      let write = 0;
      for (let i = 0; i < length; i += 2) {
        const cur = list[i];
        let keep = true;
        if (cur === name) {
          if (!found) {
            list[write] = cur;
            list[write + 1] = value;
            found = true;
          } else {
            keep = false;
          }
        } else if (write !== i) {
          list[write] = cur;
          list[write + 1] = list[i + 1];
        }
        if (keep) write += 2;
      }

      if (found && write !== length) {
        list.length = write;
      }

      // Otherwise, append a new name-value pair whose name is `name` and value
      // is `value`, to `list`.
      if (!found) {
        push2(list, name, value);
      }

      this.#markUpdated();
    }

    sort() {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      const a = this.#searchParams;
      const len = a.length;

      if (len <= 2) {
        // Nothing needs to be done.
      } else if (len < 100) {
        // 100 is found through testing.
        // Simple stable in-place insertion sort
        // Derived from v8/src/js/array.js
        for (let i = 2; i < len; i += 2) {
          const curKey = a[i];
          const curVal = a[i + 1];
          let j;
          for (j = i - 2; j >= 0; j -= 2) {
            if (a[j] > curKey) {
              a[j + 2] = a[j];
              a[j + 3] = a[j + 1];
            } else {
              break;
            }
          }
          a[j + 2] = curKey;
          a[j + 3] = curVal;
        }
      } else {
        // Bottom-up iterative stable merge sort
        const lBuffer = new ArrayCtor(len);
        const rBuffer = new ArrayCtor(len);
        for (let step = 2; step < len; step *= 2) {
          for (let start = 0; start < len - 2; start += 2 * step) {
            const mid = start + step;
            let end = mid + step;
            end = end < len ? end : len;
            if (mid > end) continue;
            merge(a, start, mid, end, lBuffer, rBuffer);
          }
        }
      }

      this.#markUpdated();
    }

    // https://heycam.github.io/webidl/#es-iterators
    // Define entries here rather than [Symbol.iterator] as the function name
    // must be set to `entries`.
    entries() {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      return new URLSearchParamsIterator(this, 'key+value');
    }

    forEach(callback, thisArg = undefined) {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      validateFunction(callback, 'callback');

      let list = this.#searchParams;

      let i = 0;
      while (i < list.length) {
        const key = list[i];
        const value = list[i + 1];
        ReflectApply(callback, thisArg, [value, key, this]);
        // In case the URL object's `search` is updated
        list = this.#searchParams;
        i += 2;
      }
    }

    // https://heycam.github.io/webidl/#es-iterable
    keys() {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      return new URLSearchParamsIterator(this, 'key');
    }

    values() {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      return new URLSearchParamsIterator(this, 'value');
    }

    // https://heycam.github.io/webidl/#es-stringifier
    // https://url.spec.whatwg.org/#urlsearchparams-stringification-behavior
    toString() {
      if (typeof this !== 'object' || this === null || !(#searchParams in this))
        throw new ERR_INVALID_THIS('URLSearchParams');

      if (this.#serialized !== undefined) {
        return this.#serialized;
      }
      const serialized = serializeParams(this.#searchParams);
      this.#serialized = serialized;
      return serialized;
    }
  }

  ObjectDefineProperties(URLSearchParams.prototype, {
    append: kEnumerableProperty,
    delete: kEnumerableProperty,
    get: kEnumerableProperty,
    getAll: kEnumerableProperty,
    has: kEnumerableProperty,
    set: kEnumerableProperty,
    size: kEnumerableProperty,
    sort: kEnumerableProperty,
    entries: kEnumerableProperty,
    forEach: kEnumerableProperty,
    keys: kEnumerableProperty,
    values: kEnumerableProperty,
    toString: kEnumerableProperty,
    [SymbolToStringTag]: { __proto__: null, configurable: true, value: 'URLSearchParams' },

    // https://heycam.github.io/webidl/#es-iterable-entries
    [SymbolIterator]: {
      __proto__: null,
      configurable: true,
      writable: true,
      value: URLSearchParams.prototype.entries,
    },
  });

  /**
   * node: "Checks if a value has the shape of a WHATWG URL object.
   *
   * Using a symbol or instanceof would not be able to recognize URL objects coming from other
   * implementations (e.g. in Electron), so instead we are checking some well known properties
   * for a lack of a better test.
   *
   * We use `href` and `protocol` as they are the only properties that are easy to retrieve and
   * calculate due to the lazy nature of the getters.
   *
   * We check for `auth` and `path` attribute to distinguish legacy url instance with WHATWG URL
   * instance."
   * ep9: !! for node's Boolean() (the same conversion; no call).
   * @param {*} self
   * @returns {self is URL}
   */
  function isURL(self) {
    return !!(self?.href && self.protocol && self.auth === undefined && self.path === undefined);
  }

  // node: "A unique symbol used as a private identifier to safely invoke the URL constructor with
  // a special parsing behavior. When passed as the third argument to the URL constructor, it
  // signals that the constructor should not throw an exception for invalid URL inputs."
  // The 2 others are the pathToFileURL forms of the constructor (the input is a resolved path).
  const kParseURLSymbol = SymbolCtor('kParseURL');
  const kCreateURLFromPosixPathSymbol = SymbolCtor('kCreateURLFromPosixPath');
  const kCreateURLFromWindowsPathSymbol = SymbolCtor('kCreateURLFromWindowsPath');

  // The URL state (R39 ticket A-2, S-MIN): URL keeps one private field, #context, the URLContext;
  // the URLSearchParams link lives in the state (searchParams, searchParamsModified), so the
  // URL class has no private method (no brand) and these helpers take the state.
  function getSearchFromContext(st) {
    if (!st.hasSearch) return '';
    let endsAt = st.href.length;
    if (st.hasHash) endsAt = st.hash_start;
    if (endsAt - st.search_start <= 1) return '';
    return call(StringPrototypeSlice, st.href, st.search_start, endsAt);
  }

  function getSearchFromParams(st) {
    if (!st.searchParams?.size) return '';
    return `?${st.searchParams}`;
  }

  function ensureSearchParamsUpdated(st) {
    // node: "URL is updated lazily to greatly improve performance when URLSearchParams is
    // updated repeatedly. If URLSearchParams has been modified, reflect that back into URL,
    // without cascading back."
    if (st.searchParamsModified) {
      st.searchParamsModified = false;
      updateContext(st, n.update(st.href, updateActions.kSearch, getSearchFromParams(st), urlComponents));
    }
  }

  /**
   * Update the internal context state for URL.
   * @param {URLContext} st The state of the URL.
   * @param {string} href New href string from `n.update`.
   * @param {boolean} [shouldUpdateSearchParams] If the update has potential to update search
   *   params (href/search).
   */
  function updateContext(st, href, shouldUpdateSearchParams = false) {
    const previousSearch = shouldUpdateSearchParams && st.searchParams &&
      (st.searchParamsModified ? getSearchFromParams(st) : getSearchFromContext(st));

    setURLContextFromBinding(st, href);

    if (st.searchParams) {
      // node: "If the search string has updated, URL becomes the source of truth, and we
      // update URLSearchParams. Only do this when we're expecting it to have changed, otherwise
      // a change to hash etc. would incorrectly compare the URLSearchParams state to the empty
      // URL search state."
      if (shouldUpdateSearchParams) {
        const currentSearch = getSearchFromContext(st);
        if (previousSearch !== currentSearch) {
          setURLSearchParams(st.searchParams, currentSearch);
          st.searchParamsModified = false;
        }
      }

      // node: "If we have a URLSearchParams, ensure that URL is up-to-date with any
      // modification to it."
      ensureSearchParamsUpdated(st);
    }
  }

  // The TypeError of a URL member on a receiver that is not a URL: the text that ep9_vm's private
  // get gave before (interp/slow/private.rs throw_missing; pinned by url_errors and by the Rust
  // test wrong_receiver_texts_of_null_and_undefined). name: '#<brand>' for the members that began
  // with a private method call, '#searchParams' for get searchParams.
  function receiverError(self, name) {
    if (self === undefined || self === null) {
      return new TypeErrorCtor(`Cannot read properties of ${self === null ? 'null' : 'undefined'} (reading '${name}')`);
    }
    return new TypeErrorCtor(name === '#<brand>' ?
      'Receiver must be an instance of class URL' :
      `Cannot read private member ${name} from an object whose class did not declare it`);
  }

  // showHidden prints the URL's URLContext with its 10 fields, then the members of its prototype
  // that are not functions (node's text, url_inspect.out: the 3 getters). The state also holds
  // the link, and its prototype also has the 2 link fields, so inspect gets a view: the 10
  // fields, with a prototype of node's form (a class of the same name and members, used only
  // here).
  const URLContextView = (() => {
    class URLContext {
      static #omitted = 4294967295;

      constructor(href) {} // node's length 1; a view is made by contextView, not here

      get hasPort() {
        return this.port !== URLContext.#omitted;
      }

      get hasSearch() {
        return this.search_start !== URLContext.#omitted;
      }

      get hasHash() {
        return this.hash_start !== URLContext.#omitted;
      }
    }
    return URLContext;
  })();

  function contextView(st) {
    return {
      __proto__: URLContextView.prototype,
      href: st.href, protocol_end: st.protocol_end, username_end: st.username_end,
      host_start: st.host_start, host_end: st.host_end, pathname_start: st.pathname_start,
      search_start: st.search_start, hash_start: st.hash_start, port: st.port, scheme_type: st.scheme_type,
    };
  }

  class URL {
    #context;

    static {
      isURLInstance = (value) => typeof value === 'object' && value !== null && #context in value;

      // A URLSearchParams keeps its URL as its #context, as in node (the URL stays reachable
      // while its searchParams is), and the hook finds the state here.
      setURLSearchParamsModified = (obj) => {
        const st = obj.#context;
        // node: "When URLSearchParams changes, we lazily update URL on the next read/write for
        // performance."
        st.searchParamsModified = true;

        // node: "If URL has an existing search, remove it without cascading back to
        // URLSearchParams. Do this to avoid any internal confusion about whether URLSearchParams
        // or URL is up-to-date."
        if (st.hasSearch) {
          updateContext(st, n.update(st.href, updateActions.kSearch, '', urlComponents));
        }
      };

      // The WebIDL members, added once with their final attributes: object-literal members are
      // enumerable and configurable (methods also writable), named `toString`, `get href`, ...,
      // with no prototype and not constructors, as node's after its defineProperties. A class
      // member is not enumerable, and a re-define of its attributes moves URL.prototype (and URL)
      // to dictionary mode in ep9_vm (props.rs OM-10): no construct IC for new URL, a SLOW get
      // for url.href (R39 ticket A-2, F-1: U1 and U2 of tools/url-ref/README.md "The A-2 residual
      // and class reads"). The members use the private names of this class body.
      ObjectDefineProperties(this.prototype, ObjectGetOwnPropertyDescriptors({
        toString() {
          let st;
          try {
            st = this.#context;
          } catch {
            throw receiverError(this, '#<brand>');
          }
          // node: "Updates to URLSearchParams are lazily propagated to URL, so we need to check
          // we're in sync."
          if (st.searchParamsModified) ensureSearchParamsUpdated(st);
          return st.href;
        },

        get href() {
          let st;
          try {
            st = this.#context;
          } catch {
            throw receiverError(this, '#<brand>');
          }
          // node: "Updates to URLSearchParams are lazily propagated to URL, so we need to check
          // we're in sync."
          if (st.searchParamsModified) ensureSearchParamsUpdated(st);
          return st.href;
        },

        set href(value) {
          value = `${value}`;
          const st = this.#context;
          const href = n.update(st.href, updateActions.kHref, value, urlComponents);
          if (!href) { throw new ERR_INVALID_URL(value); }
          updateContext(st, href, true);
        },

        // readonly
        get origin() {
          const protocol = call(StringPrototypeSlice, this.#context.href, 0, this.#context.protocol_end);

          // node: "Check if scheme_type is not `NOT_SPECIAL`"
          if (this.#context.scheme_type !== 1) {
            // node: "Check if scheme_type is `FILE`"
            if (this.#context.scheme_type === 6) {
              return 'null';
            }
            return `${protocol}//${this.host}`;
          }

          if (protocol === 'blob:') {
            const path = this.pathname;
            if (path.length > 0) {
              try {
                const out = new URL(path);
                // node: "Only return origin of scheme is `http` or `https`. Otherwise return a new
                // opaque origin (null)."
                if (out.#context.scheme_type === 0 || out.#context.scheme_type === 2) {
                  return `${out.protocol}//${out.host}`;
                }
              } catch {
                // Do nothing.
              }
            }
          }

          return 'null';
        },

        get protocol() {
          return call(StringPrototypeSlice, this.#context.href, 0, this.#context.protocol_end);
        },

        set protocol(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kProtocol, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        get username() {
          if (this.#context.protocol_end + 2 < this.#context.username_end) {
            return call(StringPrototypeSlice, this.#context.href, this.#context.protocol_end + 2, this.#context.username_end);
          }
          return '';
        },

        set username(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kUsername, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        get password() {
          if (this.#context.host_start - this.#context.username_end > 0) {
            return call(StringPrototypeSlice, this.#context.href, this.#context.username_end + 1, this.#context.host_start);
          }
          return '';
        },

        set password(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kPassword, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        get host() {
          let startsAt = this.#context.host_start;
          if (this.#context.href[startsAt] === '@') {
            startsAt++;
          }
          // node: "If we have an empty host, then the space between components.host_end and
          // components.pathname_start may be occupied by /."
          if (startsAt === this.#context.host_end) {
            return '';
          }
          return call(StringPrototypeSlice, this.#context.href, startsAt, this.#context.pathname_start);
        },

        set host(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kHost, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        get hostname() {
          let startsAt = this.#context.host_start;
          // node: "host_start might be "@" if the URL has credentials"
          if (this.#context.href[startsAt] === '@') {
            startsAt++;
          }
          return call(StringPrototypeSlice, this.#context.href, startsAt, this.#context.host_end);
        },

        set hostname(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kHostname, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        get port() {
          if (this.#context.hasPort) {
            return `${this.#context.port}`;
          }
          return '';
        },

        set port(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kPort, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        get pathname() {
          let endsAt;
          if (this.#context.hasSearch) {
            endsAt = this.#context.search_start;
          } else if (this.#context.hasHash) {
            endsAt = this.#context.hash_start;
          }
          return call(StringPrototypeSlice, this.#context.href, this.#context.pathname_start, endsAt);
        },

        set pathname(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kPathname, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        get search() {
          let st;
          try {
            st = this.#context;
          } catch {
            throw receiverError(this, '#<brand>');
          }
          // node: "Updates to URLSearchParams are lazily propagated to URL, so we need to check
          // we're in sync."
          if (st.searchParamsModified) ensureSearchParamsUpdated(st);
          return getSearchFromContext(st);
        },

        set search(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kSearch, call(StringPrototypeToWellFormed, `${value}`), urlComponents);
          if (href) {
            updateContext(st, href, true);
          }
        },

        // readonly
        get searchParams() {
          let st;
          try {
            st = this.#context;
          } catch {
            throw receiverError(this, '#searchParams');
          }
          // node: "Create URLSearchParams on demand to greatly improve the URL performance."
          if (st.searchParams == null) {
            st.searchParams = new URLSearchParams(getSearchFromContext(st));
            setURLSearchParamsContext(st.searchParams, this);
            st.searchParamsModified = false;
          }
          return st.searchParams;
        },

        get hash() {
          if (!this.#context.hasHash || (this.#context.href.length - this.#context.hash_start <= 1)) {
            return '';
          }
          return call(StringPrototypeSlice, this.#context.href, this.#context.hash_start);
        },

        set hash(value) {
          const st = this.#context;
          const href = n.update(st.href, updateActions.kHash, `${value}`, urlComponents);
          if (href) {
            updateContext(st, href);
          }
        },

        toJSON() {
          let st;
          try {
            st = this.#context;
          } catch {
            throw receiverError(this, '#<brand>');
          }
          // node: "Updates to URLSearchParams are lazily propagated to URL, so we need to check
          // we're in sync."
          if (st.searchParamsModified) ensureSearchParamsUpdated(st);
          return st.href;
        },
      }));

      ObjectDefineProperties(this, ObjectGetOwnPropertyDescriptors({
        parse(input, base = undefined) {
          if (arguments.length === 0) {
            throw new ERR_MISSING_ARGS('url');
          }
          const parsedURLObject = new URL(input, base, kParseURLSymbol);
          return parsedURLObject.href ? parsedURLObject : null;
        },

        canParse(url, base = undefined) {
          if (arguments.length === 0) {
            throw new ERR_MISSING_ARGS('url');
          }

          if (typeof url !== 'string') {
            url = `${url}`;
          }

          if (base !== undefined) {
            return n.canParse(url, typeof base === 'string' ? base : `${base}`);
          }

          // node: "It is important to differentiate the canParse call statements since they resolve
          // into different v8 fast api overloads." (ep9: one host function.)
          return n.canParse(url);
        },
      }));
    }

    constructor(input, base = undefined, parseSymbol = undefined) {
      if (arguments.length === 0) {
        throw new ERR_MISSING_ARGS('url');
      }

      // node: "StringPrototypeToWellFormed is not needed."
      if (typeof input !== 'string') {
        input = `${input}`;
      }

      if (base !== undefined && typeof base !== 'string') {
        base = `${base}`;
      }

      let href;
      if (arguments.length < 3) {
        href = n.parse(input, base, urlComponents);
        if (href === undefined) {
          throw invalidURLFromBinding(input, base);
        }
      } else {
        const raiseException = parseSymbol !== kParseURLSymbol;
        const interpretAsWindowsPath = parseSymbol === kCreateURLFromWindowsPathSymbol;
        const pathToFileURL = interpretAsWindowsPath || (parseSymbol === kCreateURLFromPosixPathSymbol);
        if (pathToFileURL) {
          // node's binding PathToFileURL throws ERR_INVALID_URL from C++: with the UNC host as
          // `base` when the host does not parse (n gives false), with no base when the encoded
          // path does not parse (n gives undefined).
          href = n.pathToFileURL(input, interpretAsWindowsPath, base, urlComponents);
          if (typeof href !== 'string') {
            throw invalidURLFromBinding(input, href === false ? base : undefined);
          }
        } else {
          href = n.parse(input, base, urlComponents);
          if (href === undefined && raiseException) {
            throw invalidURLFromBinding(input, base);
          }
        }
      }

      // node: "Delay context allocation until parse finishes so invalid URLs that throw do not
      // pay for an unused URLContext. Initialize in one shot from the binding snapshot instead of
      // writing an empty context first."
      this.#context = href ? new URLContext(href) : new URLContext();
    }

    [customInspectSymbol](depth, opts) {
      if (typeof depth === 'number' && depth < 0)
        return this;

      const constructor = getConstructorOf(this) || URL;
      const obj = { __proto__: { constructor } };

      obj.href = this.href;
      obj.origin = this.origin;
      obj.protocol = this.protocol;
      obj.username = this.username;
      obj.password = this.password;
      obj.host = this.host;
      obj.hostname = this.hostname;
      obj.port = this.port;
      obj.pathname = this.pathname;
      obj.search = this.search;
      obj.searchParams = this.searchParams;
      obj.hash = this.hash;

      if (opts.showHidden) {
        obj[contextForInspect] = contextView(this.#context);
      }

      return `${constructor.name} ${inspect(obj, opts)}`;
    }
  }

  ObjectDefineProperties(URL.prototype, {
    [SymbolToStringTag]: { __proto__: null, configurable: true, value: 'URL' },
  });

  function toUSVString(value) {
    return typeof value === 'string' ?
      call(StringPrototypeToWellFormed, value) :
      call(StringPrototypeToWellFormed, `${value}`);
  }

  function unescapeFormComponent(s) {
    try {
      return decodeURIComponentFn(s);
    } catch {
      const r = unescapeBytes(s);
      return utf8Decode(r.bytes, r.length);
    }
  }

  function hasPercentHex(s) {
    if (isHexTable === undefined) tables();
    const end = s.length - 2;
    for (let i = 0; i < end; i++) {
      if (call(StringPrototypeCharCodeAt, s, i) === 37 && // '%'
          isHexTable[call(StringPrototypeCharCodeAt, s, i + 1)] === 1 &&
          isHexTable[call(StringPrototypeCharCodeAt, s, i + 2)] === 1) {
        return true;
      }
    }
    return false;
  }

  function decodeFormComponent(qs, start, end) {
    if (start >= end) {
      return '';
    }
    const s = call(StringPrototypeSlice, qs, start, end);
    const plus = call(StringPrototypeIndexOf, s, '+');
    const pct = call(StringPrototypeIndexOf, s, '%');
    if (plus === -1 && pct === -1) {
      return s;
    }
    const replaced = plus === -1 ? s : call(StringPrototypeReplaceAll, s, '+', ' ');
    // node: "Only percent-decode when a complete %HH sequence exists. A lone '%' or a '%'
    // followed by a non-hex character must be left intact so later serialization can encode
    // the raw bytes."
    if (pct === -1 || !hasPercentHex(replaced)) {
      return replaced;
    }
    return unescapeFormComponent(replaced);
  }

  // application/x-www-form-urlencoded parser
  // Ref: https://url.spec.whatwg.org/#concept-urlencoded-parser
  function parseParams(qs) {
    const len = qs.length;
    let i = qs[0] === '?' ? 1 : 0;
    if (i >= len) {
      return [];
    }

    const out = [];
    const encoded = call(StringPrototypeIndexOf, qs, '+', i) !== -1 ||
      call(StringPrototypeIndexOf, qs, '%', i) !== -1;
    while (i < len) {
      let amp = call(StringPrototypeIndexOf, qs, '&', i);
      if (amp === -1) {
        amp = len;
      }
      if (amp !== i) {
        const eq = call(StringPrototypeIndexOf, qs, '=', i);
        // node: out.push(name, value); here the steps of push, inline (a hot loop). `out` is an
        // array made here, so its length is a number below 2 ** 32: no ToLength or limit check.
        let name;
        let value;
        if (eq === -1 || eq > amp) {
          name = encoded ? decodeFormComponent(qs, i, amp) : call(StringPrototypeSlice, qs, i, amp);
          value = '';
        } else {
          name = encoded ? decodeFormComponent(qs, i, eq) : call(StringPrototypeSlice, qs, i, eq);
          value = encoded ? decodeFormComponent(qs, eq + 1, amp) : call(StringPrototypeSlice, qs, eq + 1, amp);
        }
        const n = out.length;
        out[n] = name;
        out[n + 1] = value;
        out.length = n + 2;
      }
      i = amp + 1;
    }
    return out;
  }

  // Adapted from querystring's implementation.
  // Ref: https://url.spec.whatwg.org/#concept-urlencoded-byte-serializer
  const makeNoEscape = () => int8Table([
  /*
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, A, B, C, D, E, F
  */
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x00 - 0x0F
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x10 - 0x1F
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 0, // 0x20 - 0x2F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, // 0x30 - 0x3F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x40 - 0x4F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 1, // 0x50 - 0x5F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x60 - 0x6F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0,  // 0x70 - 0x7F
  ]);

  // Makes the 5 tables at the first use of one (ep9; node makes them when its files load).
  function tables() {
    hexTable = makeHexTable();
    isHexTable = makeIsHexTable();
    unhexTable = makeUnhexTable();
    noEscape = makeNoEscape();
    // Special version of hexTable that uses `+` for U+0020 SPACE. ep9: made as hexTable is
    // (node: a slice of hexTable, which reads Array[Symbol.species]). Index 0x20 is an own
    // element, so this write does not walk the prototype chain.
    paramHexTable = makeHexTable();
    paramHexTable[0x20] = '+';
  }

  // application/x-www-form-urlencoded serializer
  // Ref: https://url.spec.whatwg.org/#concept-urlencoded-serializer
  function serializeParams(array) {
    const len = array.length;
    if (len === 0) return '';
    if (paramHexTable === undefined) tables();

    if (len === 2) {
      return encodeStr(array[0], noEscape, paramHexTable) + '=' +
             encodeStr(array[1], noEscape, paramHexTable);
    }

    const pairs = new ArrayCtor(len / 2);
    for (let i = 0, j = 0; i < len; i += 2, ++j) {
      pairs[j] = encodeStr(array[i], noEscape, paramHexTable) + '=' +
                 encodeStr(array[i + 1], noEscape, paramHexTable);
    }
    return call(ArrayPrototypeJoin, pairs, '&');
  }

  // for merge sort
  function merge(out, start, mid, end, lBuffer, rBuffer) {
    const sizeLeft = mid - start;
    const sizeRight = end - mid;
    let l, r, o;

    for (l = 0; l < sizeLeft; l++) lBuffer[l] = out[start + l];
    for (r = 0; r < sizeRight; r++) rBuffer[r] = out[mid + r];

    l = 0;
    r = 0;
    o = start;
    while (l < sizeLeft && r < sizeRight) {
      if (lBuffer[l] <= rBuffer[r]) {
        out[o++] = lBuffer[l++];
        out[o++] = lBuffer[l++];
      } else {
        out[o++] = rBuffer[r++];
        out[o++] = rBuffer[r++];
      }
    }
    while (l < sizeLeft) out[o++] = lBuffer[l++];
    while (r < sizeRight) out[o++] = rBuffer[r++];
  }

  // ---- the node:url functions (lib/internal/url.js; research 38 phase U4b) ----

  function domainToASCII(domain) {
    if (arguments.length < 1) {
      throw new ERR_MISSING_ARGS('domain');
    }

    // node: "StringPrototypeToWellFormed is not needed."
    return n.domainToASCII(`${domain}`);
  }

  function domainToUnicode(domain) {
    if (arguments.length < 1) {
      throw new ERR_MISSING_ARGS('domain');
    }

    // node: "StringPrototypeToWellFormed is not needed."
    return n.domainToUnicode(`${domain}`);
  }

  /**
   * node: "Utility function that converts a URL object into an ordinary options object as
   * expected by the `http.request` and `https.request` APIs."
   * @param {URL} url
   * @returns {Record<string, unknown>}
   */
  function urlToHttpOptions(url) {
    validateObjectAllowObjects(url, 'url');
    const { hostname, pathname, port, username, password, search } = url;
    const options = {
      __proto__: null,
      ...url, // node: "In case the url object was extended by the user."
      protocol: url.protocol,
      hostname: hostname && hostname[0] === '[' ?
        call(StringPrototypeSlice, hostname, 1, -1) :
        hostname,
      hash: url.hash,
      search: search,
      pathname: pathname,
      path: `${pathname || ''}${search || ''}`,
      href: url.href,
    };
    if (port !== '') {
      options.port = NumberCtor(port);
    }
    if (username || password) {
      options.auth = `${decodeURIComponentFn(username)}:${decodeURIComponentFn(password)}`;
    }
    return options;
  }

  const kCharLowercaseA = 97; // node's CHAR_LOWERCASE_A (internal/constants)
  const kCharLowercaseZ = 122; // CHAR_LOWERCASE_Z
  const kCharForwardSlash = 47; // CHAR_FORWARD_SLASH
  const kCharBackwardSlash = 92; // CHAR_BACKWARD_SLASH

  function getPathFromURLWin32(url) {
    const hostname = url.hostname;
    let pathname = url.pathname;
    // ep9: i for node's n (n is the host object in this file).
    for (let i = 0; i < pathname.length; i++) {
      if (pathname[i] === '%') {
        const third = call(StringPrototypeCodePointAt, pathname, i + 2) | 0x20;
        if ((pathname[i + 1] === '2' && third === 102) || // 2f 2F /
            (pathname[i + 1] === '5' && third === 99)) { // 5c 5C \
          throw new ERR_INVALID_FILE_URL_PATH(
            'must not include encoded \\ or / characters', url,
          );
        }
      }
    }
    // node: SideEffectFreeRegExpPrototypeSymbolReplace(/\//g, pathname, '\\'); ep9: replaceAll
    // with a string pattern (the same result, no RegExp).
    pathname = call(StringPrototypeReplaceAll, pathname, '/', '\\');
    // node: "Fast-path: if there is no percent-encoding, avoid decodeURIComponent."
    if (call(StringPrototypeIncludes, pathname, '%')) {
      pathname = decodeURIComponentFn(pathname);
    }
    if (hostname !== '') {
      // node: "If hostname is set, then we have a UNC path. Pass the hostname through
      // domainToUnicode just in case it is an IDN using punycode encoding. We do not need to
      // worry about percent encoding because the URL parser will have already taken care of
      // that for us. Note that this only causes IDNs with an appropriate `xn--` prefix to be
      // decoded."
      return `\\\\${domainToUnicode(hostname)}${pathname}`;
    }
    // node: "Otherwise, it's a local path that requires a drive letter"
    const letter = call(StringPrototypeCodePointAt, pathname, 1) | 0x20;
    const sep = call(StringPrototypeCharAt, pathname, 2);
    if (letter < kCharLowercaseA || letter > kCharLowercaseZ || // a..z A..Z
        (sep !== ':')) {
      throw new ERR_INVALID_FILE_URL_PATH('must be absolute', url);
    }
    return call(StringPrototypeSlice, pathname, 1);
  }

  function getPathFromURLPosix(url) {
    if (url.hostname !== '') {
      throw new ERR_INVALID_FILE_URL_HOST(n.platform);
    }
    const pathname = url.pathname;
    for (let i = 0; i < pathname.length; i++) {
      if (pathname[i] === '%') {
        const third = call(StringPrototypeCodePointAt, pathname, i + 2) | 0x20;
        if (pathname[i + 1] === '2' && third === 102) {
          throw new ERR_INVALID_FILE_URL_PATH(
            'must not include encoded / characters',
            url,
          );
        }
      }
    }
    // node: "Fast-path: if there is no percent-encoding, avoid decodeURIComponent."
    return call(StringPrototypeIncludes, pathname, '%') ? decodeURIComponentFn(pathname) : pathname;
  }

  function fileURLToPath(path, options = kEmptyObject) {
    const windows = options?.windows;
    if (typeof path === 'string') {
      path = new URL(path);
    } else if (!isURL(path)) {
      throw new ERR_INVALID_ARG_TYPE('path', ['string', 'URL'], path);
    }
    if (path.protocol !== 'file:') {
      throw new ERR_INVALID_URL_SCHEME('file');
    }
    return (windows ?? isWindows) ? getPathFromURLWin32(path) : getPathFromURLPosix(path);
  }

  // The pathToFileURL of node's lib/internal/url.js. ep9: path.win32.resolve and
  // path.posix.resolve are the builtins n.resolveWin32 and n.resolvePosix (node reads them from
  // its path module at each call, so a patch of that module changes node's result and not
  // ep9's); path.sep is the one of the platform, as node's.
  function pathToFileURLOfPath(filepath, options = kEmptyObject) {
    const windows = options?.windows ?? isWindows;
    const isUNC = windows && call(StringPrototypeStartsWith, filepath, '\\\\');
    let resolved = isUNC ?
      filepath :
      (windows ? n.resolveWin32(filepath) : n.resolvePosix(filepath));
    if (isUNC || (windows && call(StringPrototypeStartsWith, resolved, '\\\\'))) {
      // node: "UNC path format: \\server\share\resource. Handle extended UNC path and standard
      // UNC path. "\\?\UNC\" path prefix should be ignored."
      const isExtendedUNC = call(StringPrototypeStartsWith, resolved, '\\\\?\\UNC\\');
      const prefixLength = isExtendedUNC ? 8 : 2;
      const hostnameEndIndex = call(StringPrototypeIndexOf, resolved, '\\', prefixLength);
      if (hostnameEndIndex === -1) {
        throw new ERR_INVALID_ARG_VALUE(
          'path',
          resolved,
          'Missing UNC resource path',
        );
      }
      if (hostnameEndIndex === 2) {
        throw new ERR_INVALID_ARG_VALUE(
          'path',
          resolved,
          'Empty UNC servername',
        );
      }
      const hostname = call(StringPrototypeSlice, resolved, prefixLength, hostnameEndIndex);
      return new URL(call(StringPrototypeSlice, resolved, hostnameEndIndex), hostname, kCreateURLFromWindowsPathSymbol);
    }
    // node: "path.resolve strips trailing slashes so we must add them back"
    const filePathLast = call(StringPrototypeCharCodeAt, filepath, filepath.length - 1);
    if ((filePathLast === kCharForwardSlash ||
         ((windows ?? isWindows) && filePathLast === kCharBackwardSlash)) &&
        resolved[resolved.length - 1] !== pathSep) {
      resolved += '/';
    }

    return new URL(resolved, undefined, windows ? kCreateURLFromWindowsPathSymbol : kCreateURLFromPosixPathSymbol);
  }

  // node's pathToFileURL of lib/url.js (the export): "When used internally, we are not obligated
  // to associate TypeError with this function, so non-strings can be rejected by underlying
  // implementation. Public API has to validate input and throw appropriate error."
  function pathToFileURL(path, options) {
    validateString(path, 'path');

    return pathToFileURLOfPath(path, options);
  }

  /**
   * node: "This util takes a string containing a URL and return the URL origin, its meant to
   * avoid calls to `new URL` constructor." (node's one caller: lib/internal/http2/core.js.)
   * @param {string} url
   * @returns {URL['origin']}
   */
  function getURLOrigin(url) {
    const origin = n.getOrigin(url);
    if (origin === undefined) {
      throw invalidURLOfGetOrigin();
    }
    return origin;
  }

  // The 2 classes, their brand checks and the node:url functions (web/url.rs make_node_url
  // copies them into the node:url object). The hooks of the static blocks and the private
  // symbols of the constructor stay in this function (user code can reach K.mods).
  return {
    __proto__: null,
    URL,
    URLSearchParams,
    isURL: isURLInstance,
    isURLSearchParams,
    domainToASCII,
    domainToUnicode,
    fileURLToPath,
    pathToFileURL,
    urlToHttpOptions,
    getURLOrigin,
  };
});
