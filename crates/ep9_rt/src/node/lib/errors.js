// Ported for ep9 from Node.js lib/internal/errors.js (makeNodeErrorWithCode, the message
// builders of ERR_INVALID_ARG_TYPE, ERR_INVALID_THIS, ERR_EVENT_RECURSION, ERR_MISSING_ARGS
// and ERR_OUT_OF_RANGE, kTypes, classRegExp, formatList, addNumericalSeparator,
// determineSpecificType, AbortError) and lib/internal/validators.js (validateObject with its
// option bits, validateString, validateNumber, validateInteger, validateFunction,
// validateAbortSignal, validateThisInternalField). MIT (THIRD-PARTY-LICENSE, "Node.js").
// Read from the sources in the node v24.22.1 binary (the e2e reference node).
// ep9 changes: no primordials and no internal modules; `util.inspect` is the host function
// n.inspect (the small inspect of node/inspect.rs); the stack of an error has the plain
// `Name: message` head (node's head is `Name [CODE]: message`); the file is one function
// expression.
//
// The error codes of the embedded node files of ep9_rt that load it (lib/events.js,
// lib/event_target.js; map M4 W6 piece P2 EVT). The completion value is a function (n) -> the
// record below; node/event_target.rs calls it once and keeps the record in
// K.mods["ep9:errors"]. n holds the host function inspect(value, depth).
(function (n) {
  'use strict';

  const kTypes = ['string', 'function', 'number', 'object', 'Function', 'Object', 'boolean', 'bigint', 'symbol'];
  const classRegExp = /^[A-Z][a-zA-Z0-9]*$/;
  const customInspectSymbol = Symbol.for('nodejs.util.inspect.custom');

  // The entry count of a Map or a Set, else 0.
  function entryCount(value) {
    for (const C of [Map, Set]) {
      try {
        return Reflect.apply(Object.getOwnPropertyDescriptor(C.prototype, 'size').get, value, []);
      } catch {
        // Not a C.
      }
    }
    return 0;
  }

  // `util.inspect(value, { depth: -1 })`: a custom inspect function's string; a function, or an
  // object with no own enumerable key and no entry, in full; else the name of the object in
  // brackets.
  function inspectShallow(value) {
    if (value === null || (typeof value !== 'object' && typeof value !== 'function')) return n.inspect(value, 0);
    const custom = value[customInspectSymbol];
    if (typeof custom === 'function') {
      const r = Reflect.apply(custom, value, [-1, { depth: -1 }, n.inspect]);
      if (typeof r === 'string') return r;
    }
    if (typeof value === 'function' || (Object.keys(value).length === 0 && entryCount(value) === 0)) {
      return n.inspect(value, 0);
    }
    if (Array.isArray(value)) return '[Array]';
    const proto = Object.getPrototypeOf(value);
    if (proto === null) return '[Object: null prototype]';
    const name = proto.constructor && proto.constructor.name;
    return `[${typeof name === 'string' && name !== '' ? name : 'Object'}]`;
  }

  function inspect(value) {
    return n.inspect(value, 2);
  }

  function formatList(array, type = 'and') {
    switch (array.length) {
      case 0: return '';
      case 1: return `${array[0]}`;
      case 2: return `${array[0]} ${type} ${array[1]}`;
      case 3: return `${array[0]}, ${array[1]}, ${type} ${array[2]}`;
      default:
        return `${array.slice(0, -1).join(', ')}, ${type} ${array[array.length - 1]}`;
    }
  }

  function addNumericalSeparator(val) {
    let res = '';
    let i = val.length;
    const start = val[0] === '-' ? 1 : 0;
    for (; i >= start + 4; i -= 3) {
      res = `_${val.slice(i - 3, i)}${res}`;
    }
    return `${val.slice(0, i)}${res}`;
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
        return `type symbol (${String(value)})`;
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
        value.length > 28 && (value = `${value.slice(0, 25)}...`);
        if (value.indexOf("'") === -1) {
          return `type string ('${value}')`;
        }
        return `type string (${JSON.stringify(value)})`;
      default:
        value = inspect(value);
        if (value.length > 28) {
          value = `${value.slice(0, 25)}...`;
        }
        return `type ${type} (${value})`;
    }
  }

  // A class of node's NodeError form: an own enumerable `code`, a `constructor` getter that
  // gives the base class, and node's toString.
  function makeNodeErrorWithCode(Base, key, getMessage) {
    class NodeError extends Base {
      code = key;

      constructor(...args) {
        super(getMessage(...args));
      }

      get ['constructor']() {
        return Base;
      }

      toString() {
        return `${this.name} [${key}]: ${this.message}`;
      }
    }
    return NodeError;
  }

  const codes = {
    ERR_EVENT_RECURSION: makeNodeErrorWithCode(Error, 'ERR_EVENT_RECURSION',
      (type) => `The event "${type}" is already being dispatched`),
    ERR_INVALID_ARG_TYPE: makeNodeErrorWithCode(TypeError, 'ERR_INVALID_ARG_TYPE', (name, expected, actual) => {
      if (!Array.isArray(expected)) {
        expected = [expected];
      }
      let msg = 'The ';
      if (name.endsWith(' argument')) {
        msg += `${name} `;
      } else {
        const type = name.includes('.') ? 'property' : 'argument';
        msg += `"${name}" ${type} `;
      }
      msg += 'must be ';
      const types = [];
      const instances = [];
      const other = [];
      for (const value of expected) {
        if (kTypes.includes(value)) {
          types.push(value.toLowerCase());
        } else if (classRegExp.exec(value) !== null) {
          instances.push(value);
        } else {
          other.push(value);
        }
      }
      if (instances.length > 0) {
        const pos = types.indexOf('object');
        if (pos !== -1) {
          types.splice(pos, 1);
          instances.push('Object');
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
          if (other[0].toLowerCase() !== other[0]) msg += 'an ';
          msg += `${other[0]}`;
        }
      }
      msg += `. Received ${determineSpecificType(actual)}`;
      return msg;
    }),
    ERR_INVALID_THIS: makeNodeErrorWithCode(TypeError, 'ERR_INVALID_THIS',
      (type) => `Value of "this" must be of type ${type}`),
    ERR_MISSING_ARGS: makeNodeErrorWithCode(TypeError, 'ERR_MISSING_ARGS', (...args) => {
      let msg = 'The ';
      const len = args.length;
      const wrap = (a) => `"${a}"`;
      args = args.map((a) => (Array.isArray(a) ? a.map(wrap).join(' or ') : wrap(a)));
      msg += `${formatList(args)} argument${len > 1 ? 's' : ''}`;
      return `${msg} must be specified`;
    }),
    ERR_OUT_OF_RANGE: makeNodeErrorWithCode(RangeError, 'ERR_OUT_OF_RANGE', (str, range, input, replaceDefaultBoolean = false) => {
      let msg = replaceDefaultBoolean ? str : `The value of "${str}" is out of range.`;
      let received;
      if (Number.isInteger(input) && Math.abs(input) > 2 ** 32) {
        received = addNumericalSeparator(String(input));
      } else if (typeof input === 'bigint') {
        received = String(input);
        if (input > 2n ** 32n || input < -(2n ** 32n)) {
          received = addNumericalSeparator(received);
        }
        received += 'n';
      } else {
        received = inspect(input);
      }
      msg += ` It must be ${range}. Received ${received}`;
      return msg;
    }),
  };

  class AbortError extends Error {
    constructor(message = 'The operation was aborted', options = undefined) {
      if (options !== undefined && typeof options !== 'object') {
        throw new codes.ERR_INVALID_ARG_TYPE('options', 'Object', options);
      }
      super(message, options);
      this.code = 'ABORT_ERR';
      this.name = 'AbortError';
    }
  }

  const kValidateObjectNone = 0;
  const kValidateObjectAllowNullable = 1 << 0;
  const kValidateObjectAllowArray = 1 << 1;
  const kValidateObjectAllowFunction = 1 << 2;
  const kValidateObjectAllowObjects = kValidateObjectAllowArray | kValidateObjectAllowFunction;

  function validateObject(value, name, options = kValidateObjectNone) {
    if (options === kValidateObjectNone) {
      if (value === null || Array.isArray(value)) {
        throw new codes.ERR_INVALID_ARG_TYPE(name, 'Object', value);
      }
      if (typeof value !== 'object') {
        throw new codes.ERR_INVALID_ARG_TYPE(name, 'Object', value);
      }
    } else {
      const throwOnNullable = (kValidateObjectAllowNullable & options) === 0;
      if (throwOnNullable && value === null) {
        throw new codes.ERR_INVALID_ARG_TYPE(name, 'Object', value);
      }
      const throwOnArray = (kValidateObjectAllowArray & options) === 0;
      if (throwOnArray && Array.isArray(value)) {
        throw new codes.ERR_INVALID_ARG_TYPE(name, 'Object', value);
      }
      const throwOnFunction = (kValidateObjectAllowFunction & options) === 0;
      const typeofValue = typeof value;
      if (typeofValue !== 'object' && (throwOnFunction || typeofValue !== 'function')) {
        throw new codes.ERR_INVALID_ARG_TYPE(name, 'Object', value);
      }
    }
  }

  function validateString(value, name) {
    if (typeof value !== 'string') throw new codes.ERR_INVALID_ARG_TYPE(name, 'string', value);
  }

  function validateNumber(value, name, min = undefined, max) {
    if (typeof value !== 'number') throw new codes.ERR_INVALID_ARG_TYPE(name, 'number', value);
    if ((min != null && value < min) || (max != null && value > max) ||
      ((min != null || max != null) && Number.isNaN(value))) {
      throw new codes.ERR_OUT_OF_RANGE(
        name,
        `${min != null ? `>= ${min}` : ''}${min != null && max != null ? ' && ' : ''}${max != null ? `<= ${max}` : ''}`,
        value);
    }
  }

  function validateInteger(value, name, min = Number.MIN_SAFE_INTEGER, max = Number.MAX_SAFE_INTEGER) {
    if (typeof value !== 'number') throw new codes.ERR_INVALID_ARG_TYPE(name, 'number', value);
    if (!Number.isInteger(value)) throw new codes.ERR_OUT_OF_RANGE(name, 'an integer', value);
    if (value < min || value > max) throw new codes.ERR_OUT_OF_RANGE(name, `>= ${min} && <= ${max}`, value);
  }

  function validateFunction(value, name) {
    if (typeof value !== 'function') throw new codes.ERR_INVALID_ARG_TYPE(name, 'Function', value);
  }

  function validateAbortSignal(signal, name) {
    if (signal !== undefined &&
        (signal === null ||
         typeof signal !== 'object' ||
         !('aborted' in signal))) {
      throw new codes.ERR_INVALID_ARG_TYPE(name, 'AbortSignal', signal);
    }
  }

  function validateThisInternalField(object, fieldKey, className) {
    if (typeof object !== 'object' || object === null || !Object.prototype.hasOwnProperty.call(object, fieldKey)) {
      throw new codes.ERR_INVALID_THIS(className);
    }
  }

  // lib/internal/webidl.js codedTypeError (a plain TypeError with an own `code`).
  function codedTypeError(message, code) {
    const err = new TypeError(message);
    Object.defineProperty(err, 'code', { value: code, writable: true, enumerable: true, configurable: true });
    return err;
  }

  return {
    codes,
    AbortError,
    codedTypeError,
    determineSpecificType,
    inspectShallow,
    kEmptyObject: Object.freeze({ __proto__: null }),
    kEnumerableProperty: Object.freeze({ __proto__: null, enumerable: true }),
    kValidateObjectAllowObjects,
    validateAbortSignal,
    validateFunction,
    validateInteger,
    validateNumber,
    validateObject,
    validateString,
    validateThisInternalField,
  };
})
