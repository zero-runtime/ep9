// Ported for ep9 from Node.js lib/internal/encoding.js (TextEncoder, TextDecoder,
// getEncodingFromLabel, trimAsciiWhitespace, the shared getters, the custom inspect functions)
// with the parts of lib/internal/errors.js (makeNodeErrorWithCode, ERR_ENCODING_NOT_SUPPORTED,
// ERR_INVALID_ARG_TYPE with kTypes, classRegExp and formatList, ERR_INVALID_THIS,
// determineSpecificType), lib/internal/validators.js (validateString, validateObject with
// kValidateObjectAllowObjectsAndNull) and lib/internal/util.js (getConstructorOf,
// kEnumerableProperty, kEmptyObject) that it uses. Read from the sources in the node v24.22.1
// binary (the e2e reference node).
//
// Copyright Node.js contributors. All rights reserved. MIT: the text is in THIRD-PARTY-LICENSE
// (the "Node.js" entry).
//
// ep9 changes:
// - The bindings are the host functions n.lookup, n.encode, n.encodeInto and n.decode
//   (crates/ep9_rt/src/web/encoding.rs); the label table is Rust (the same 228 labels).
// - TextDecoder decodes utf-8, utf-16le and utf-16be (Rust, codec.rs). Another encoding of the
//   table throws ERR_ENCODING_NOT_SUPPORTED with its name, as node's #prepareConverter does
//   when it has no converter (node 24 decodes the single-byte ones in JS and the others with
//   ICU: map M4 W7 piece P1b).
// - The state of a stream (node: kChunk, kBOMSeen, the ICU handle) is one number, kState, that
//   n.decode reads and gives back with the text (or with the fatal status) of the same call.
// - The errors that node's C++ binding throws (a bad input on the utf-8 path with no pending
//   bytes, a bad input of utf-16, the fatal error) are plain errors of the realm's own TypeError
//   (taken when this file runs) with a `code` that is set with no throw (not defined), as node's.
// - The custom inspect functions give node's text for the default options (ep9_rt has no
//   util.inspect yet, and console.log in node/inspect.rs does not call util.inspect.custom).
// - Captured intrinsics in place of primordials; no internal modules.
//
// The completion value is a function (n) -> { TextEncoder, TextDecoder, getEncodingFromLabel };
// web/mod.rs calls it at the bootstrap and keeps the record in K.mods["ep9:encoding"].
(function (n) {
  'use strict';

  const {
    lookup,
    encode: encodeUtf8String,
    encodeInto: encodeIntoBinding,
    decode: decodeBinding,
  } = n;
  const ObjectDefineProperties = Object.defineProperties;
  const ObjectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  const ObjectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
  const ObjectGetPrototypeOf = Object.getPrototypeOf;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const ObjectValues = Object.values;
  const ObjectFreeze = Object.freeze;
  const ArrayIsArray = Array.isArray;
  const ReflectApply = Reflect.apply;
  const ReflectSet = Reflect.set;
  // node's C++ errors use the realm's own TypeError (v8 Exception::TypeError), not
  // globalThis.TypeError.
  const TypeErrorCtor = TypeError;
  const JSONStringify = JSON.stringify;
  const StringCtor = String;
  const BooleanCtor = Boolean;
  const StringPrototypeSlice = String.prototype.slice;
  const StringPrototypeToLowerCase = String.prototype.toLowerCase;
  const StringPrototypeIndexOf = String.prototype.indexOf;
  const StringPrototypeEndsWith = String.prototype.endsWith;
  const StringPrototypeIncludes = String.prototype.includes;
  const ArrayPrototypeIncludes = Array.prototype.includes;
  const ArrayPrototypeIndexOf = Array.prototype.indexOf;
  const ArrayPrototypeSplice = Array.prototype.splice;
  const ArrayPrototypeJoin = Array.prototype.join;
  const ArrayPrototypeSlice = Array.prototype.slice;
  const RegExpPrototypeExec = RegExp.prototype.exec;
  const SymbolToStringTag = Symbol.toStringTag;
  const inspect = Symbol.for('nodejs.util.inspect.custom');

  // ---- lib/internal/util.js ----

  const kEmptyObject = ObjectFreeze({ __proto__: null });
  const kEnumerableProperty = { __proto__: null };
  kEnumerableProperty.enumerable = true;
  ObjectFreeze(kEnumerableProperty);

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

  // node's NodeError: an error of the base class with an own `code` and node's toString. node's
  // `code = key` is a class field: a define (a `code` setter of the prototype does not run).
  // node gives the arguments to the message with ReflectApply: no array iterator runs.
  function makeNodeErrorWithCode(Base, key, getMessage) {
    return function NodeError(...args) {
      const error = new Base(ReflectApply(getMessage, undefined, args));
      ObjectDefineProperties(error, {
        toString: {
          __proto__: null,
          value() {
            return `${this.name} [${key}]: ${this.message}`;
          },
          enumerable: false,
          writable: true,
          configurable: true,
        },
        code: {
          __proto__: null,
          value: key,
          enumerable: true,
          writable: true,
          configurable: true,
        },
      });
      return error;
    };
  }

  // An error of node's C++ bindings (THROW_ERR_*): a plain error of Base (a captured class);
  // `code` is set with no throw, as node's `Object::Set` does (a `code` setter of the prototype
  // runs; a read-only or getter-only `code` of the prototype stays, and this error is still the
  // one thrown).
  function bindingError(Base, code, message) {
    const error = new Base(message);
    ReflectSet(error, 'code', code);
    return error;
  }

  function formatList(array, type = 'and') {
    switch (array.length) {
      case 0: return '';
      case 1: return `${array[0]}`;
      case 2: return `${array[0]} ${type} ${array[1]}`;
      case 3: return `${array[0]}, ${array[1]}, ${type} ${array[2]}`;
      default:
        return `${ReflectApply(ArrayPrototypeJoin, ReflectApply(ArrayPrototypeSlice, array, [0, -1]), [', '])}, ${type} ${array[array.length - 1]}`;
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
        // `constructor` may be user-controlled: it need not be an object, and
        // its `name` need not be a non-empty string. Reading either can invoke
        // an accessor, so read each one once.
        const name = value.constructor?.name;
        if (typeof name === 'string' && name !== '') {
          return `an instance of ${name}`;
        }
        return `${inspectShallow(value)}`;
      }
      case 'string':
        value.length > 28 && (value = `${ReflectApply(StringPrototypeSlice, value, [0, 25])}...`);
        if (ReflectApply(StringPrototypeIndexOf, value, ["'"]) === -1) {
          return `type string ('${value}')`;
        }
        return `type string (${JSONStringify(value)})`;
      default:
        return `type ${type}`;
    }
  }

  const ERR_ENCODING_NOT_SUPPORTED = makeNodeErrorWithCode(RangeError, 'ERR_ENCODING_NOT_SUPPORTED',
    (encoding) => `The "${encoding}" encoding is not supported`);
  const ERR_INVALID_THIS = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_THIS',
    (type) => `Value of "this" must be of type ${type}`);
  const ERR_INVALID_ARG_TYPE = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_ARG_TYPE', (name, expected, actual) => {
    if (!ArrayIsArray(expected)) {
      expected = [expected];
    }
    let msg = 'The ';
    if (ReflectApply(StringPrototypeEndsWith, name, [' argument'])) {
      msg += `${name} `;
    } else {
      const type = ReflectApply(StringPrototypeIncludes, name, ['.']) ? 'property' : 'argument';
      msg += `"${name}" ${type} `;
    }
    msg += 'must be ';
    const types = [];
    const instances = [];
    const other = [];
    for (let i = 0; i < expected.length; i++) {
      const value = expected[i];
      if (ReflectApply(ArrayPrototypeIncludes, kTypes, [value])) {
        types[types.length] = ReflectApply(StringPrototypeToLowerCase, value, []);
      } else if (ReflectApply(RegExpPrototypeExec, classRegExp, [value]) !== null) {
        instances[instances.length] = value;
      } else {
        other[other.length] = value;
      }
    }
    if (instances.length > 0) {
      const pos = ReflectApply(ArrayPrototypeIndexOf, types, ['object']);
      if (pos !== -1) {
        ReflectApply(ArrayPrototypeSplice, types, [pos, 1]);
        instances[instances.length] = 'Object';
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
        if (ReflectApply(StringPrototypeToLowerCase, other[0], []) !== other[0]) msg += 'an ';
        msg += `${other[0]}`;
      }
    }
    msg += `. Received ${determineSpecificType(actual)}`;
    return msg;
  });

  // ---- lib/internal/validators.js ----

  function validateString(value, name) {
    if (typeof value !== 'string') throw new ERR_INVALID_ARG_TYPE(name, 'string', value);
  }

  // validateObject(value, name, kValidateObjectAllowObjectsAndNull): null, arrays and
  // functions pass.
  function validateObjectAllowObjectsAndNull(value, name) {
    if (typeof value !== 'object' && typeof value !== 'function') {
      throw new ERR_INVALID_ARG_TYPE(name, 'Object', value);
    }
  }

  // ---- lib/internal/encoding.js ----

  const kFlags = Symbol('flags');
  const kEncoding = Symbol('encoding');
  const kDecoder = Symbol('decoder');
  const kEncoder = Symbol('encoder');
  const kFatal = Symbol('kFatal');
  const kIgnoreBOM = Symbol('kIgnoreBOM');
  // ep9: the encoding id of n.decode and the stream state (codec::State::pack).
  const kId = Symbol('encoding id');
  const kState = Symbol('state');

  function validateEncoder(obj) {
    if (obj == null || obj[kEncoder] !== true)
      throw new ERR_INVALID_THIS('TextEncoder');
  }

  function validateDecoder(obj) {
    if (obj == null || obj[kDecoder] !== true)
      throw new ERR_INVALID_THIS('TextDecoder');
  }

  // node's CONVERTER_FLAGS_FATAL and CONVERTER_FLAGS_IGNORE_BOM; ep9's stream bit of n.decode.
  const CONVERTER_FLAGS_FATAL = 0x2;
  const CONVERTER_FLAGS_IGNORE_BOM = 0x4;
  const DECODE_FLAGS_STREAM = 0x1;

  // The ids of n.decode, and the name of each id (node's text of the fatal error).
  const ENCODING_IDS = { __proto__: null, 'utf-8': 0, 'utf-16le': 1, 'utf-16be': 2 };
  const ENCODING_NAMES = ['utf-8', 'utf-16le', 'utf-16be'];

  // Unfortunately, String.prototype.trim also removes non-ascii whitespace,
  // so we have to do this manually
  function trimAsciiWhitespace(label) {
    let s = 0;
    let e = label.length;
    while (s < e && (
      label[s] === '\u0009' ||
      label[s] === '\u000a' ||
      label[s] === '\u000c' ||
      label[s] === '\u000d' ||
      label[s] === ' ')) {
      s++;
    }
    while (e > s && (
      label[e - 1] === '\u0009' ||
      label[e - 1] === '\u000a' ||
      label[e - 1] === '\u000c' ||
      label[e - 1] === '\u000d' ||
      label[e - 1] === ' ')) {
      e--;
    }
    return ReflectApply(StringPrototypeSlice, label, [s, e]);
  }

  function getEncodingFromLabel(label) {
    const enc = lookup(label);
    if (enc !== undefined) return enc;
    return lookup(trimAsciiWhitespace(ReflectApply(StringPrototypeToLowerCase, label, [])));
  }

  class TextEncoder {
    constructor() {
      this[kEncoder] = true;
    }

    get encoding() {
      validateEncoder(this);
      return 'utf-8';
    }

    encode(input = '') {
      validateEncoder(this);
      return encodeUtf8String(`${input}`);
    }

    encodeInto(src, dest) {
      validateEncoder(this);
      validateString(src, 'src');
      // n.encodeInto gives null if dest is not a Uint8Array (node: !dest || !isUint8Array).
      const result = encodeIntoBinding(src, dest);
      if (result === null)
        throw new ERR_INVALID_ARG_TYPE('dest', 'Uint8Array', dest);
      return result;
    }

    [inspect](depth, opts) {
      validateEncoder(this);
      if (typeof depth === 'number' && depth < 0)
        return this;
      // node: util.inspect({ __proto__: { constructor }, encoding }, opts).
      return `{ encoding: '${this.encoding}' }`;
    }
  }

  ObjectDefineProperties(
    TextEncoder.prototype, {
      'encode': kEnumerableProperty,
      'encodeInto': kEnumerableProperty,
      'encoding': kEnumerableProperty,
      [SymbolToStringTag]: { __proto__: null, configurable: true, value: 'TextEncoder' },
    });

  // The default input of decode: an empty BufferSource (node: an empty FastBuffer). n.decode
  // reads undefined as no bytes.
  const empty = undefined;

  class TextDecoder {
    constructor(encoding = 'utf-8', options = kEmptyObject) {
      encoding = `${encoding}`;
      validateObjectAllowObjectsAndNull(options, 'options');

      const enc = getEncodingFromLabel(encoding);
      if (enc === undefined)
        throw new ERR_ENCODING_NOT_SUPPORTED(encoding);

      let flags = 0;
      if (options !== null) {
        flags |= options.fatal ? CONVERTER_FLAGS_FATAL : 0;
        flags |= options.ignoreBOM ? CONVERTER_FLAGS_IGNORE_BOM : 0;
      }

      this[kDecoder] = true;
      this[kFlags] = flags;
      this[kEncoding] = enc;
      this[kIgnoreBOM] = BooleanCtor(options?.ignoreBOM);
      this[kFatal] = BooleanCtor(options?.fatal);
      this[kState] = 0;

      // node: utf-8 is its own path, the single-byte encodings are JS and the rest need a
      // converter (#prepareConverter throws when there is none).
      const id = ENCODING_IDS[enc];
      if (id === undefined)
        throw new ERR_ENCODING_NOT_SUPPORTED(enc);
      this[kId] = id;
    }

    decode(input = empty, options = kEmptyObject) {
      validateDecoder(this);
      validateObjectAllowObjectsAndNull(options, 'options');

      const stream = options?.stream;
      const state = this[kState];
      const id = this[kId];
      // node: the utf-8 path reads kFatal and kIgnoreBOM (the second reads of the options);
      // the utf-16 converter has kFlags (the first reads), as the getters.
      let flags = id === 0 ?
        (this[kFatal] ? CONVERTER_FLAGS_FATAL : 0) | (this[kIgnoreBOM] ? CONVERTER_FLAGS_IGNORE_BOM : 0) :
        this[kFlags];
      if (stream) flags |= DECODE_FLAGS_STREAM;
      const result = decodeBinding(input, id, flags, state);
      if (result !== null) {
        // The next state comes with the text of the same call and is kept before an error
        // object is made: a `code` setter may run JS that decodes again.
        this[kState] = result.state;
        if (result.text !== null) return result.text;
        throw bindingError(TypeErrorCtor, 'ERR_ENCODING_INVALID_ENCODED_DATA',
          `The encoded data was not valid for encoding ${ENCODING_NAMES[id]}`);
      }

      // input is not a BufferSource: node's error of its path.
      if (id !== 0) {
        throw bindingError(TypeErrorCtor, 'ERR_INVALID_ARG_TYPE',
          'The "input" argument must be an instance of SharedArrayBuffer, ArrayBuffer or ArrayBufferView.');
      }
      // utf-8 with no pending bytes and no stream: node's binding sees the input (and the
      // call ends the stream first).
      const pending = (state >>> 24) & 3;
      if (!stream && pending === 0) {
        this[kState] = 0;
        throw bindingError(TypeErrorCtor, 'ERR_INVALID_ARG_TYPE',
          'The "list" argument must be an instance of SharedArrayBuffer, ArrayBuffer or ArrayBufferView.');
      }
      // node: a call with no stream clears "BOM seen" (bit 26 of codec::State::pack) before
      // parseInput throws; the pending bytes stay.
      if (!stream) this[kState] = state & ~(1 << 26);
      throw new ERR_INVALID_ARG_TYPE('input', ['ArrayBuffer', 'ArrayBufferView'], input);
    }
  }

  // Mix in some shared properties.
  const sharedProperties = ObjectGetOwnPropertyDescriptors({
    get encoding() {
      validateDecoder(this);
      return this[kEncoding];
    },

    get fatal() {
      validateDecoder(this);
      return (this[kFlags] & CONVERTER_FLAGS_FATAL) === CONVERTER_FLAGS_FATAL;
    },

    get ignoreBOM() {
      validateDecoder(this);
      return (this[kFlags] & CONVERTER_FLAGS_IGNORE_BOM) ===
                CONVERTER_FLAGS_IGNORE_BOM;
    },

    [inspect](depth, opts) {
      validateDecoder(this);
      if (typeof depth === 'number' && depth < 0)
        return this;
      const constructor = getConstructorOf(this) || TextDecoder;
      // node: `${constructor.name} ${util.inspect({ __proto__: { constructor }, encoding,
      // fatal, ignoreBOM })}`.
      return `${constructor.name} { encoding: '${this.encoding}', fatal: ${this.fatal}, ignoreBOM: ${this.ignoreBOM} }`;
    },
  });
  const propertiesValues = ObjectValues(sharedProperties);
  for (let i = 0; i < propertiesValues.length; i++) {
    // We want to use null-prototype objects to not rely on globally mutable
    // %Object.prototype%.
    ObjectSetPrototypeOf(propertiesValues[i], null);
  }
  sharedProperties[inspect].enumerable = false;

  ObjectDefineProperties(TextDecoder.prototype, {
    decode: kEnumerableProperty,
    ...sharedProperties,
    [SymbolToStringTag]: {
      __proto__: null,
      configurable: true,
      value: 'TextDecoder',
    },
  });

  return {
    getEncodingFromLabel,
    TextDecoder,
    TextEncoder,
  };
})
