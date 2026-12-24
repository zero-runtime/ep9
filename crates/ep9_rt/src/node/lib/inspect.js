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

// Ported for ep9 from Node.js lib/internal/util/inspect.js (inspectDefaultOptions, the
// defaultOptions accessor, inspect.custom, the inspect.colors table with defineColorAlias,
// inspect.styles, stylizeWithColor, stylizeNoColor and the stylize wrapper of getUserOptions
// for a value of another context). MIT (THIRD-PARTY-LICENSE, "Node.js"). Read from the sources
// in the node v24.22.1 binary (the e2e reference node). No recorded source commit.
// ep9 changes: no primordials (the built-ins below are read when the file runs); the
// formatter is Rust (node/inspect.rs: util.inspect is a host function, `n.inspect`); the
// file is one function expression.
//
// The completion value is a function (n) -> the record; node/util.rs calls it once, at the
// first use of node:util (or of a custom inspect function or of colors by console.log), and
// keeps the result in K.mods["ep9:inspect"] (not a module id):
//   inspect            util.inspect (n.inspect, with custom, defaultOptions, colors, styles)
//   defaults           node's inspectDefaultOptions (sealed; console.log and util.inspect
//                      read it at each call)
//   stylizeNoColor     node's ctx.stylize when colors is off
//   stylizeWithColor   node's ctx.stylize when colors is on (reads inspect.styles and
//                      inspect.colors at each call, as node does)
//   crossStylize(f)    node's stylize wrapper for a value that is not an instance of this
//                      realm's Object: calls f, gives its text or the value
//   errors             node's error builders (lib/internal/errors.js): invalidArgType
//                      (ERR_INVALID_ARG_TYPE), invalidArgValue (ERR_INVALID_ARG_VALUE),
//                      outOfRange (ERR_OUT_OF_RANGE), codeError(Base, code, message, before)
// Captured when the file runs (RT-PRIMORDIALS): Object.assign, Object.defineProperty,
// Object.seal, Object.setPrototypeOf, Array.isArray, Array.prototype.includes, .join, .push,
// .slice, .indexOf, .splice, String.prototype.endsWith, .includes, .slice, .startsWith,
// .indexOf, .toLowerCase, RegExp.prototype.exec, JSON.stringify, Number.isInteger,
// Math.abs, String; each is called through `call` (Function.prototype.call, bound). Also
// taken for node/inspect.rs: Array.prototype.sort, Object.prototype.toString.
(function (n) {
  'use strict';

  const ObjectAssign = Object.assign;
  const ObjectDefineProperty = Object.defineProperty;
  const ObjectSeal = Object.seal;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const ArrayIsArray = Array.isArray;
  const ArrayPrototypeIncludes = Array.prototype.includes;
  const ArrayPrototypeIndexOf = Array.prototype.indexOf;
  const ArrayPrototypeJoin = Array.prototype.join;
  const ArrayPrototypePush = Array.prototype.push;
  const ArrayPrototypeSlice = Array.prototype.slice;
  const ArrayPrototypeSplice = Array.prototype.splice;
  const StringPrototypeEndsWith = String.prototype.endsWith;
  const StringPrototypeIncludes = String.prototype.includes;
  const StringPrototypeIndexOf = String.prototype.indexOf;
  const StringPrototypeSlice = String.prototype.slice;
  const StringPrototypeStartsWith = String.prototype.startsWith;
  const StringPrototypeToLowerCase = String.prototype.toLowerCase;
  const RegExpPrototypeExec = RegExp.prototype.exec;
  const JSONStringify = JSON.stringify;
  const NumberParseInt = Number.parseInt;
  const NumberParseFloat = Number.parseFloat;
  const ArrayPrototypeSort = Array.prototype.sort;
  const ObjectPrototypeToString = Object.prototype.toString;
  const NumberIsInteger = Number.isInteger;
  const MathAbs = Math.abs;
  const StringCtor = String;
  const TypeErrorCtor = TypeError;
  const RangeErrorCtor = RangeError;
  const call = Function.prototype.call.bind(Function.prototype.call);

  const inspect = n.inspect;

  // ---- node's error builders (lib/internal/errors.js) ----------------------------------------

  // An error with node's code: `code` (enumerable), the code in String(e) and in the first line
  // of the stack (node: "TypeError [ERR_INVALID_ARG_TYPE]: ..."). ep9: the stack text is the
  // one the error was made with, so its first line is set here.
  // node v24 sets `code` as a class field (before the message), and `before(e)`, if given,
  // runs after it (node's message function sets keys then, as ERR_FALSY_VALUE_REJECTION sets
  // `reason`). ep9: toString is an own property (node: a method of the error class).
  function codeError(Base, code, message, before) {
    const e = new Base(message);
    e.code = code;
    if (before !== undefined) before(e);
    ObjectDefineProperty(e, 'toString', {
      __proto__: null,
      value() {
        return `${this.name} [${code}]: ${this.message}`;
      },
      writable: true,
      enumerable: false,
      configurable: true,
    });
    const name = e.name;
    const head = `${name}: `;
    const stack = e.stack;
    if (typeof stack === 'string' && call(StringPrototypeStartsWith, stack, head)) {
      e.stack = `${name} [${code}]: ${call(StringPrototypeSlice, stack, head.length)}`;
    }
    return e;
  }

  const classRegExp = /^[A-Z][a-zA-Z0-9]*$/;

  // Sorted by a rough estimate on most frequently used entries.
  const kTypes = [
    'string',
    'function',
    'number',
    'object',
    // Accept 'Function' and 'Object' as alternative to the lower cased version.
    'Function',
    'Object',
    'boolean',
    'bigint',
    'symbol',
  ];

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

  function addNumericalSeparator(val) {
    let res = '';
    let i = val.length;
    const start = val[0] === '-' ? 1 : 0;
    for (; i >= start + 4; i -= 3) {
      res = `_${call(StringPrototypeSlice, val, i - 3, i)}${res}`;
    }
    return `${call(StringPrototypeSlice, val, 0, i)}${res}`;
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
        } else if (value !== value) { // eslint-disable-line no-self-compare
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
        return `${inspect(value, { depth: -1 })}`;
      }
      case 'string':
        value.length > 28 && (value = `${call(StringPrototypeSlice, value, 0, 25)}...`);
        if (call(StringPrototypeIndexOf, value, "'") === -1) {
          return `type string ('${value}')`;
        }
        return `type string (${JSONStringify(value)})`;
      default:
        value = inspect(value, { colors: false });
        if (value.length > 28) {
          value = `${call(StringPrototypeSlice, value, 0, 25)}...`;
        }

        return `type ${type} (${value})`;
    }
  }

  // ERR_INVALID_ARG_TYPE (a TypeError).
  function invalidArgType(name, expected, actual) {
    if (!ArrayIsArray(expected)) {
      expected = [expected];
    }

    let msg = 'The ';
    if (call(StringPrototypeEndsWith, name, ' argument')) {
      // For cases like 'first argument'
      msg += `${name} `;
    } else {
      const type = call(StringPrototypeIncludes, name, '.') ? 'property' : 'argument';
      msg += `"${name}" ${type} `;
    }
    msg += 'must be ';

    const types = [];
    const instances = [];
    const other = [];

    for (const value of expected) {
      if (call(ArrayPrototypeIncludes, kTypes, value)) {
        call(ArrayPrototypePush, types, call(StringPrototypeToLowerCase, value));
      } else if (call(RegExpPrototypeExec, classRegExp, value) !== null) {
        call(ArrayPrototypePush, instances, value);
      } else {
        call(ArrayPrototypePush, other, value);
      }
    }

    // Special handle `object` in case other instances are allowed to outline
    // the differences between each other.
    if (instances.length > 0) {
      const pos = call(ArrayPrototypeIndexOf, types, 'object');
      if (pos !== -1) {
        call(ArrayPrototypeSplice, types, pos, 1);
        call(ArrayPrototypePush, instances, 'Object');
      }
    }

    if (types.length > 0) {
      msg += `${types.length > 1 ? 'one of type' : 'of type'} ${formatList(types, 'or')}`;
      if (instances.length > 0 || other.length > 0)
        msg += ' or ';
    }

    if (instances.length > 0) {
      msg += `an instance of ${formatList(instances, 'or')}`;
      if (other.length > 0)
        msg += ' or ';
    }

    if (other.length > 0) {
      if (other.length > 1) {
        msg += `one of ${formatList(other, 'or')}`;
      } else {
        if (call(StringPrototypeToLowerCase, other[0]) !== other[0])
          msg += 'an ';
        msg += `${other[0]}`;
      }
    }

    msg += `. Received ${determineSpecificType(actual)}`;

    return codeError(TypeErrorCtor, 'ERR_INVALID_ARG_TYPE', msg);
  }

  // ERR_INVALID_ARG_VALUE (a TypeError, or a RangeError with Base).
  function invalidArgValue(name, value, reason = 'is invalid', Base = TypeErrorCtor) {
    let inspected = inspect(value);
    if (inspected.length > 128) {
      inspected = `${call(StringPrototypeSlice, inspected, 0, 128)}...`;
    }
    const type = call(StringPrototypeIncludes, name, '.') ? 'property' : 'argument';
    return codeError(Base, 'ERR_INVALID_ARG_VALUE', `The ${type} '${name}' ${reason}. Received ${inspected}`);
  }

  // ERR_OUT_OF_RANGE (a RangeError).
  function outOfRange(str, range, input, replaceDefaultBoolean = false) {
    let msg = replaceDefaultBoolean ? str :
      `The value of "${str}" is out of range.`;
    let received;
    if (NumberIsInteger(input) && MathAbs(input) > 2 ** 32) {
      received = addNumericalSeparator(StringCtor(input));
    } else if (typeof input === 'bigint') {
      received = StringCtor(input);
      if (input > 2n ** 32n || input < -(2n ** 32n)) {
        received = addNumericalSeparator(received);
      }
      received += 'n';
    } else {
      received = inspect(input);
    }
    msg += ` It must be ${range}. Received ${received}`;
    return codeError(RangeErrorCtor, 'ERR_OUT_OF_RANGE', msg);
  }

  const inspectDefaultOptions = ObjectSeal({
    showHidden: false,
    depth: 2,
    colors: false,
    customInspect: true,
    showProxy: false,
    maxArrayLength: 100,
    maxStringLength: 10000,
    breakLength: 80,
    compact: 3,
    sorted: false,
    getters: false,
    numericSeparator: false,
  });

  inspect.custom = Symbol.for('nodejs.util.inspect.custom');

  ObjectDefineProperty(inspect, 'defaultOptions', {
    __proto__: null,
    get() {
      return inspectDefaultOptions;
    },
    set(options) {
      // node's validateObject(options, 'options'): an object, not null and not an array.
      if (options === null || typeof options !== 'object' || Array.isArray(options)) {
        throw invalidArgType('options', 'Object', options);
      }
      return ObjectAssign(inspectDefaultOptions, options);
    },
  });

  // Set Graphics Rendition https://en.wikipedia.org/wiki/ANSI_escape_code#graphics
  // Each color consists of an array with the color code as first entry and the
  // reset code as second entry.
  const defaultFG = 39;
  const defaultBG = 49;
  inspect.colors = {
    __proto__: null,
    reset: [0, 0],
    bold: [1, 22],
    dim: [2, 22], // Alias: faint
    italic: [3, 23],
    underline: [4, 24],
    blink: [5, 25],
    // Swap foreground and background colors
    inverse: [7, 27], // Alias: swapcolors, swapColors
    hidden: [8, 28], // Alias: conceal
    strikethrough: [9, 29], // Alias: strikeThrough, crossedout, crossedOut
    doubleunderline: [21, 24], // Alias: doubleUnderline
    black: [30, defaultFG],
    red: [31, defaultFG],
    green: [32, defaultFG],
    yellow: [33, defaultFG],
    blue: [34, defaultFG],
    magenta: [35, defaultFG],
    cyan: [36, defaultFG],
    white: [37, defaultFG],
    bgBlack: [40, defaultBG],
    bgRed: [41, defaultBG],
    bgGreen: [42, defaultBG],
    bgYellow: [43, defaultBG],
    bgBlue: [44, defaultBG],
    bgMagenta: [45, defaultBG],
    bgCyan: [46, defaultBG],
    bgWhite: [47, defaultBG],
    framed: [51, 54],
    overlined: [53, 55],
    gray: [90, defaultFG], // Alias: grey, blackBright
    redBright: [91, defaultFG],
    greenBright: [92, defaultFG],
    yellowBright: [93, defaultFG],
    blueBright: [94, defaultFG],
    magentaBright: [95, defaultFG],
    cyanBright: [96, defaultFG],
    whiteBright: [97, defaultFG],
    bgGray: [100, defaultBG], // Alias: bgGrey, bgBlackBright
    bgRedBright: [101, defaultBG],
    bgGreenBright: [102, defaultBG],
    bgYellowBright: [103, defaultBG],
    bgBlueBright: [104, defaultBG],
    bgMagentaBright: [105, defaultBG],
    bgCyanBright: [106, defaultBG],
    bgWhiteBright: [107, defaultBG],
  };

  function defineColorAlias(target, alias) {
    ObjectDefineProperty(inspect.colors, alias, {
      __proto__: null,
      get() {
        return this[target];
      },
      set(value) {
        this[target] = value;
      },
      configurable: true,
      enumerable: false,
    });
  }

  defineColorAlias('gray', 'grey');
  defineColorAlias('gray', 'blackBright');
  defineColorAlias('bgGray', 'bgGrey');
  defineColorAlias('bgGray', 'bgBlackBright');
  defineColorAlias('dim', 'faint');
  defineColorAlias('strikethrough', 'crossedout');
  defineColorAlias('strikethrough', 'strikeThrough');
  defineColorAlias('strikethrough', 'crossedOut');
  defineColorAlias('hidden', 'conceal');
  defineColorAlias('inverse', 'swapColors');
  defineColorAlias('inverse', 'swapcolors');
  defineColorAlias('doubleunderline', 'doubleUnderline');

  // TODO(BridgeAR): Add function style support for more complex styles.
  // Don't use 'blue' not visible on cmd.exe
  inspect.styles = ObjectAssign({ __proto__: null }, {
    special: 'cyan',
    number: 'yellow',
    bigint: 'yellow',
    boolean: 'yellow',
    undefined: 'grey',
    null: 'bold',
    string: 'green',
    symbol: 'green',
    date: 'magenta',
    // "name": intentionally not styling
    // TODO(BridgeAR): Highlight regular expressions properly.
    regexp: 'red',
    module: 'underline',
  });

  function stylizeWithColor(str, styleType) {
    const style = inspect.styles[styleType];
    if (style !== undefined) {
      const color = inspect.colors[style];
      if (color !== undefined)
        return `\u001b[${color[0]}m${str}\u001b[${color[1]}m`;
    }
    return str;
  }

  function stylizeNoColor(str) {
    return str;
  }

  // getUserOptions for a value of another context: the stylize function given to the custom
  // inspect function has a null prototype and gives a string or the value.
  function crossStylize(stylize) {
    return ObjectSetPrototypeOf((value, flavour) => {
      let stylized;
      try {
        stylized = `${stylize(value, flavour)}`;
      } catch {
        // Continue regardless of error.
      }

      if (typeof stylized !== 'string') return value;
      // `stylized` is a string as it should be, which is safe to pass along.
      return stylized;
    }, null);
  }

  return {
    __proto__: null,
    inspect,
    defaults: inspectDefaultOptions,
    stylizeNoColor,
    stylizeWithColor,
    crossStylize,
    errors: { __proto__: null, invalidArgType, invalidArgValue, outOfRange, codeError },
    // The built-ins that node's formatWithOptions (%i, %f, %j) and formatValue (the sorted
    // option, formatError) call as primordials, taken when this file runs; node/console.rs
    // and node/inspect.rs call them.
    primordials: {
      __proto__: null,
      NumberParseInt,
      NumberParseFloat,
      JSONStringify,
      ArrayPrototypeSort,
      ObjectPrototypeToString,
      ObjectKeys: Object.keys,
    },
  };
})
