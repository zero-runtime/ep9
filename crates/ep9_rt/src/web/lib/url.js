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
// Ported for ep9 from Node.js lib/internal/url.js, the URLSearchParams part:
// URLSearchParamsIterator, URLSearchParams (constructor, size, append, delete, get, getAll, has,
// set, sort, entries, forEach, keys, values, toString, @@iterator, @@toStringTag), toUSVString,
// unescapeFormComponent, hasPercentHex, decodeFormComponent, parseParams, noEscape,
// paramHexTable, serializeParams and merge; with encodeStr, hexTable and isHexTable of
// lib/internal/querystring.js, unescapeBuffer and unhexTable of lib/querystring.js, and the
// parts of lib/internal/errors.js (makeNodeErrorWithCode, ERR_ARG_NOT_ITERABLE,
// ERR_INVALID_ARG_TYPE with kTypes, classRegExp and formatList, ERR_INVALID_THIS,
// ERR_INVALID_TUPLE, ERR_INVALID_URI, ERR_MISSING_ARGS, determineSpecificType),
// lib/internal/validators.js (validateFunction) and lib/internal/util.js (kEnumerableProperty)
// that it uses. Read from the sources in the node v24.22.1 binary (the e2e reference node).
// Node.js is MIT: the text is in THIRD-PARTY-LICENSE (the "Node.js" entry).
//
// ep9 changes:
// - No URL class here (map M4 W7 piece P4b). The hooks of node's static blocks
//   (setURLSearchParamsContext, getURLSearchParamsList, setURLSearchParams,
//   setURLSearchParamsModified) stay inside this function: user code can reach K.mods (debt
//   KEEP-SYM), so the record has no function that reads or changes the list of an instance. The
//   URL class of P4b gets them here, as node's file has both classes. Until then no
//   URLSearchParams has a context.
// - No [util.inspect.custom] methods (node:util is not in ep9_rt yet; another piece), so
//   console.log of a URLSearchParams does not give node's text.
// - No markTransferMode: the record's isURLSearchParams(v) is the brand check for a later
//   structuredClone refusal (node: DataCloneError).
// - unescapeBuffer writes its bytes to a Uint8Array and decodes them here as UTF-8 (node:
//   Buffer#toString, one U+FFFD per maximal subpart, as the WHATWG decoder). As in node, a code
//   unit above 0xFF that is not part of a %XX sequence keeps only its low 8 bits in this path
//   (the path runs only when decodeURIComponent throws: a bad %XX sequence in the text).
// - Captured built-ins (owner policy RT-PRIMORDIALS): every built-in method that the class calls
//   is read when this file runs and called through `call` or ReflectApply, so a later patch of a
//   prototype does not change this code. node calls some of them on the value itself (parseParams
//   and decodeFormComponent: indexOf, slice, push, replaceAll; the constructor's copy of another
//   URLSearchParams: slice; forEach: callback.call), so a patch of String.prototype.indexOf,
//   Array.prototype.slice, Array.prototype.push or Function.prototype.call changes node's results
//   and not ep9's. node's ERR_INVALID_ARG_TYPE runs the array iterator over `expected` (a
//   for...of in its message builder; ep9: an index loop), so a patch of
//   %ArrayIteratorPrototype%.next or Array.prototype[Symbol.iterator] changes node's error and
//   not ep9's: forEach(1) throws the patch's Error in node v24.22.1 and ERR_INVALID_ARG_TYPE in
//   ep9.
//   Where node pushes to an array, ep9 does the steps of push (push1, push2): ToLength of the
//   length, the 2 ** 53 - 1 check, the index writes, then the length, so an index setter on a
//   prototype sees the same writes as in node, and a copy's list from a user species
//   constructor gets its length converted as in node. getAll pushes as node v24.22.1 does (node
//   v26 writes by index there). The error builders pass their arguments with
//   ReflectConstruct and ReflectApply (no array iterator), as node's do. utf8Decode (node: C++)
//   collects its code units in an array with no prototype.
//   What user code reaches on purpose stays as in node: ToString of the arguments, the iterator
//   protocol of a sequence argument, the own keys and getters of a record argument, and
//   this[Symbol.iterator] in the constructor's copy test.
//   The 5 tables are made at their first use, so user code may run before (node: when its files
//   load). The steps that make them use no array iterator, no Array[Symbol.species] and no write
//   that an index setter on a prototype can see (tables() below).
// - The file is one function expression.
//
// The completion value is a function () -> { URLSearchParams, isURLSearchParams }; web/url.rs
// calls it at the bootstrap and keeps the record in K.mods["ep9:url"].
(function () {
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
  const NumberPrototypeToString = Number.prototype.toString;
  const ObjectDefineProperties = Object.defineProperties;
  const ObjectFreeze = Object.freeze;
  const ObjectGetPrototypeOf = Object.getPrototypeOf;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const ReflectApply = Reflect.apply;
  const ReflectConstruct = Reflect.construct;
  const ReflectGetOwnPropertyDescriptor = Reflect.getOwnPropertyDescriptor;
  const ReflectOwnKeys = Reflect.ownKeys;
  const StringCtor = String;
  const StringFromCharCode = String.fromCharCode;
  const StringPrototypeCharCodeAt = String.prototype.charCodeAt;
  const StringPrototypeEndsWith = String.prototype.endsWith;
  const StringPrototypeIncludes = String.prototype.includes;
  const StringPrototypeIndexOf = String.prototype.indexOf;
  const StringPrototypeReplaceAll = String.prototype.replaceAll;
  const StringPrototypeSlice = String.prototype.slice;
  const StringPrototypeToLowerCase = String.prototype.toLowerCase;
  const StringPrototypeToUpperCase = String.prototype.toUpperCase;
  const StringPrototypeToWellFormed = String.prototype.toWellFormed;
  const RegExpPrototypeExec = RegExp.prototype.exec;
  const JSONStringify = JSON.stringify;
  const SymbolIterator = Symbol.iterator;
  const SymbolToStringTag = Symbol.toStringTag;
  const TypeErrorCtor = TypeError;
  const URIErrorCtor = URIError;
  const decodeURIComponentFn = decodeURIComponent;
  // %IteratorPrototype%: the prototype of the prototype of an array iterator.
  const IteratorPrototype = ObjectGetPrototypeOf(ObjectGetPrototypeOf([][SymbolIterator]()));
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

  // ---- lib/internal/errors.js ----

  const kTypes = ['string', 'function', 'number', 'object', 'Function', 'Object', 'boolean', 'bigint', 'symbol'];
  const classRegExp = /^[A-Z][a-zA-Z0-9]*$/;

  // node's NodeError form: an own enumerable `code`, a `constructor` getter that gives the base
  // class, and node's toString. ep9: the class is made at the first throw (no allocation at the
  // bootstrap), and `new ERR_X(...)` gives an instance of it. The arguments go on with
  // ReflectConstruct, not a spread (a spread runs the array iterator, which user code can patch;
  // node's builders do not run it).
  function makeNodeErrorWithCode(Base, key, getMessage) {
    let NodeErrorClass;
    return function NodeErrorOf(...args) {
      if (NodeErrorClass === undefined) NodeErrorClass = makeNodeErrorClass(Base, key, getMessage);
      return ReflectConstruct(NodeErrorClass, args);
    };
  }

  function makeNodeErrorClass(Base, key, getMessage) {
    class NodeError extends Base {
      code = key;

      constructor(...args) {
        super(ReflectApply(getMessage, undefined, args));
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
  });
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

  // ---- lib/internal/validators.js ----

  function validateFunction(value, name) {
    if (typeof value !== 'function') throw new ERR_INVALID_ARG_TYPE(name, 'Function', value);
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

  // node's hooks between the two classes. Only this function sees them: the URL class of piece
  // P4b (in this file, as in node) sets setURLSearchParamsModified and uses the others.
  let setURLSearchParamsModified;
  let setURLSearchParamsContext;
  let getURLSearchParamsList;
  let setURLSearchParams;
  let isURLSearchParams;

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

  // Only the class and the brand check: the hooks of the static blocks stay in this function
  // (user code can reach K.mods).
  return {
    __proto__: null,
    URLSearchParams,
    isURLSearchParams,
  };
});
