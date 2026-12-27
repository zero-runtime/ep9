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
//   errors             n.errors, the makers of node's errors (node/errors/classes.rs): invalidArgType,
//                      invalidArgValue, outOfRange, codeError
// Captured when the file runs (RT-PRIMORDIALS): Object.assign, Object.defineProperty,
// Object.seal, Object.setPrototypeOf. Also taken for node/inspect.rs and node/console.rs: JSON.stringify,
// Number.parseInt, Number.parseFloat, Array.prototype.sort, Object.prototype.toString.
(function (n) {
  'use strict';

  const ObjectAssign = Object.assign;
  const ObjectDefineProperty = Object.defineProperty;
  const ObjectSeal = Object.seal;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const JSONStringify = JSON.stringify;
  const NumberParseInt = Number.parseInt;
  const NumberParseFloat = Number.parseFloat;
  const ArrayPrototypeSort = Array.prototype.sort;
  const ObjectPrototypeToString = Object.prototype.toString;

  const { inspect, errors } = n;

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
        throw errors.invalidArgType('options', 'Object', options);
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
    errors,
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
