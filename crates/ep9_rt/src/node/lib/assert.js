// Ported for ep9 from Node.js lib/assert.js, lib/internal/assert/{assertion_error,utils,myers_diff}.js,
// lib/internal/util/colors.js, lib/internal/errors/error_source.js and lib/internal/validators.js
// (validateOneOf). Read from the sources in the node v24.22.1 binary (the e2e reference node). MIT
// (THIRD-PARTY-LICENSE, "Node.js"):
//
// (the header of lib/assert.js)
// Originally from narwhal.js (http://narwhaljs.org)
// Copyright (c) 2009 Thomas Robinson <280north.com>
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the 'Software'), to
// deal in the Software without restriction, including without limitation the
// rights to use, copy, modify, merge, publish, distribute, sublicense, and/or
// sell copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED 'AS IS', WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN
// ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
// WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// (node's licence)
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
// ep9 changes: no primordials and no internal modules; the deep compares are lib/comparisons.js; the
// source line of a failed assert.ok() is read from the file (code of eval has no file: the message
// is then node's `0 == true`), and a small scanner of its tokens is here in place of acorn; the
// class CallTracker (deprecated in node 24) is not here.
//
// The completion value is a function (n) -> the exports of node:assert.
(function (n) {
  'use strict';

  const { isPromise, isRegExp, isNativeError } = n.types;
  const { inspect } = n;
  const {
    captureStackTrace,
    codes,
    makeNodeErrorWithCode,
    determineSpecificType,
    validateFunction,
    validateObject,
  } = n.errors();
  const { ERR_INVALID_ARG_TYPE, ERR_INVALID_ARG_VALUE, ERR_MISSING_ARGS, ERR_OUT_OF_RANGE } = codes;
  const process = n.process();
  const customInspect = Symbol.for('nodejs.util.inspect.custom');

  const ERR_AMBIGUOUS_ARGUMENT = makeNodeErrorWithCode(TypeError, 'ERR_AMBIGUOUS_ARGUMENT',
    (name, reason) => `The "${name}" argument is ambiguous. ${reason}`);
  const ERR_CONSTRUCT_CALL_REQUIRED = makeNodeErrorWithCode(TypeError, 'ERR_CONSTRUCT_CALL_REQUIRED',
    (name) => `Class constructor ${name} cannot be invoked without \`new\``);
  const ERR_INVALID_RETURN_VALUE = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_RETURN_VALUE',
    (input, name, value) => `Expected ${input} to be returned from the "${name}"` +
      ` function but got ${determineSpecificType(value)}.`);

  function validateOneOf(value, name, oneOf) {
    if (!oneOf.includes(value)) {
      const allowed = oneOf.map((v) => (typeof v === 'string' ? `'${v}'` : String(v))).join(', ');
      throw new ERR_INVALID_ARG_VALUE(name, value, 'must be one of: ' + allowed);
    }
  }

  // An instance of Error, also of another realm.
  function isError(e) {
    return isNativeError(e) || e instanceof Error;
  }

  function isErrorStackTraceLimitWritable() {
    const desc = Object.getOwnPropertyDescriptor(Error, 'stackTraceLimit');
    if (desc === undefined) {
      return Object.isExtensible(Error);
    }
    return Object.hasOwn(desc, 'writable') ? desc.writable : desc.set !== undefined;
  }

  // ---- lib/internal/util/colors.js ----

  const colors = { hasColors: false };

  // (node: internal/tty getColorDepth() for FORCE_COLOR; process.stderr of ep9 is no terminal)
  function shouldColorize(stream) {
    const { FORCE_COLOR } = process.env;
    if (FORCE_COLOR !== undefined) {
      return ['', '1', 'true', '2', '3'].includes(FORCE_COLOR);
    }
    return stream?.isTTY && (typeof stream.getColorDepth === 'function' ? stream.getColorDepth() > 2 : true);
  }

  colors.refresh = function refresh() {
    const on = Boolean(shouldColorize(process.stderr));
    colors.blue = on ? '\u001b[34m' : '';
    colors.green = on ? '\u001b[32m' : '';
    colors.white = on ? '\u001b[39m' : '';
    colors.red = on ? '\u001b[31m' : '';
    colors.gray = on ? '\u001b[90m' : '';
    colors.hasColors = on;
  };
  colors.refresh();

  // ---- lib/internal/assert/myers_diff.js ----

  const kNopLinesToCollapse = 5;
  const kOperations = {
    DELETE: -1,
    NOP: 0,
    INSERT: 1,
  };

  function areLinesEqual(actual, expected, checkCommaDisparity) {
    if (actual === expected) {
      return true;
    }
    if (checkCommaDisparity) {
      return (actual + ',') === expected || actual === (expected + ',');
    }
    return false;
  }

  function myersDiff(actual, expected, checkCommaDisparity = false) {
    const actualLength = actual.length;
    const expectedLength = expected.length;
    const max = actualLength + expectedLength;

    if (max > 2 ** 31 - 1) {
      throw new ERR_OUT_OF_RANGE(
        'myersDiff input size',
        '< 2^31',
        max,
      );
    }

    const v = new Int32Array(2 * max + 1);
    const trace = [];

    for (let diffLevel = 0; diffLevel <= max; diffLevel++) {
      trace.push(new Int32Array(v)); // Clone the current state of `v`

      for (let diagonalIndex = -diffLevel; diagonalIndex <= diffLevel; diagonalIndex += 2) {
        const offset = diagonalIndex + max;
        const previousOffset = v[offset - 1];
        const nextOffset = v[offset + 1];
        let x = diagonalIndex === -diffLevel || (diagonalIndex !== diffLevel && previousOffset < nextOffset) ?
          nextOffset :
          previousOffset + 1;
        let y = x - diagonalIndex;

        while (
          x < actualLength &&
          y < expectedLength &&
          areLinesEqual(actual[x], expected[y], checkCommaDisparity)
        ) {
          x++;
          y++;
        }

        v[offset] = x;

        if (x >= actualLength && y >= expectedLength) {
          return backtrack(trace, actual, expected, checkCommaDisparity);
        }
      }
    }
  }

  function backtrack(trace, actual, expected, checkCommaDisparity) {
    const actualLength = actual.length;
    const expectedLength = expected.length;
    const max = actualLength + expectedLength;

    let x = actualLength;
    let y = expectedLength;
    const result = [];

    for (let diffLevel = trace.length - 1; diffLevel >= 0; diffLevel--) {
      const v = trace[diffLevel];
      const diagonalIndex = x - y;
      const offset = diagonalIndex + max;

      let prevDiagonalIndex;
      if (
        diagonalIndex === -diffLevel ||
        (diagonalIndex !== diffLevel && v[offset - 1] < v[offset + 1])
      ) {
        prevDiagonalIndex = diagonalIndex + 1;
      } else {
        prevDiagonalIndex = diagonalIndex - 1;
      }

      const prevX = v[prevDiagonalIndex + max];
      const prevY = prevX - prevDiagonalIndex;

      while (x > prevX && y > prevY) {
        const actualItem = actual[x - 1];
        const value = checkCommaDisparity && !actualItem.endsWith(',') ? expected[y - 1] : actualItem;
        result.push([ kOperations.NOP, value ]);
        x--;
        y--;
      }

      if (diffLevel > 0) {
        if (x > prevX) {
          result.push([ kOperations.INSERT, actual[--x] ]);
        } else {
          result.push([ kOperations.DELETE, expected[--y] ]);
        }
      }
    }

    return result;
  }

  function printSimpleMyersDiff(diff) {
    let message = '';

    for (let diffIdx = diff.length - 1; diffIdx >= 0; diffIdx--) {
      const { 0: operation, 1: value } = diff[diffIdx];
      let color = colors.white;

      if (operation === kOperations.INSERT) {
        color = colors.green;
      } else if (operation === kOperations.DELETE) {
        color = colors.red;
      }

      message += `${color}${value}${colors.white}`;
    }

    return `\n${message}`;
  }

  function printMyersDiff(diff, operator) {
    let message = '';
    let skipped = false;
    let nopCount = 0;

    for (let diffIdx = diff.length - 1; diffIdx >= 0; diffIdx--) {
      const { 0: operation, 1: value } = diff[diffIdx];
      const previousOperation = diffIdx < diff.length - 1 ? diff[diffIdx + 1][0] : null;

      // Avoid grouping if only one line would have been grouped otherwise
      if (previousOperation === kOperations.NOP && operation !== previousOperation) {
        if (nopCount === kNopLinesToCollapse + 1) {
          message += `${colors.white}  ${diff[diffIdx + 1][1]}\n`;
        } else if (nopCount === kNopLinesToCollapse + 2) {
          message += `${colors.white}  ${diff[diffIdx + 2][1]}\n`;
          message += `${colors.white}  ${diff[diffIdx + 1][1]}\n`;
        } else if (nopCount >= kNopLinesToCollapse + 3) {
          message += `${colors.blue}...${colors.white}\n`;
          message += `${colors.white}  ${diff[diffIdx + 1][1]}\n`;
          skipped = true;
        }
        nopCount = 0;
      }

      if (operation === kOperations.INSERT) {
        if (operator === 'partialDeepStrictEqual') {
          message += `${colors.gray}${colors.hasColors ? ' ' : '+'} ${value}${colors.white}\n`;
        } else {
          message += `${colors.green}+${colors.white} ${value}\n`;
        }
      } else if (operation === kOperations.DELETE) {
        message += `${colors.red}-${colors.white} ${value}\n`;
      } else if (operation === kOperations.NOP) {
        if (nopCount < kNopLinesToCollapse) {
          message += `${colors.white}  ${value}\n`;
        }
        nopCount++;
      }
    }

    message = message.trimEnd();

    return { message: `\n${message}`, skipped };
  }

  // ---- lib/internal/assert/assertion_error.js ----

  const kReadableOperator = {
    deepStrictEqual: 'Expected values to be strictly deep-equal:',
    partialDeepStrictEqual: 'Expected values to be partially and strictly deep-equal:',
    strictEqual: 'Expected values to be strictly equal:',
    strictEqualObject: 'Expected "actual" to be reference-equal to "expected":',
    deepEqual: 'Expected values to be loosely deep-equal:',
    notDeepStrictEqual: 'Expected "actual" not to be strictly deep-equal to:',
    notStrictEqual: 'Expected "actual" to be strictly unequal to:',
    notStrictEqualObject:
      'Expected "actual" not to be reference-equal to "expected":',
    notDeepEqual: 'Expected "actual" not to be loosely deep-equal to:',
    notIdentical: 'Values have same structure but are not reference-equal:',
    notDeepEqualUnequal: 'Expected values not to be loosely deep-equal:',
  };

  const kMaxShortStringLength = 12;
  const kMaxLongStringLength = 512;

  const kMethodsWithCustomMessageDiff = new Set()
    .add('deepStrictEqual')
    .add('strictEqual')
    .add('partialDeepStrictEqual');

  function copyError(source) {
    const target = Object.assign(
      { __proto__: Object.getPrototypeOf(source) },
      source,
    );
    Object.defineProperty(target, 'message', {
      __proto__: null,
      value: source.message,
    });
    if (source.hasOwnProperty('cause')) {
      let { cause } = source;

      if (isError(cause)) {
        cause = copyError(cause);
      }

      Object.defineProperty(target, 'cause', { __proto__: null, value: cause });
    }
    return target;
  }

  function inspectValue(val) {
    // The util.inspect default values could be changed. This makes sure the
    // error messages contain the necessary information nevertheless.
    return inspect(val, {
      compact: false,
      customInspect: false,
      depth: 1000,
      maxArrayLength: Infinity,
      // Assert compares only enumerable properties (with a few exceptions).
      showHidden: false,
      // Assert does not detect proxies currently.
      showProxy: false,
      sorted: true,
      // Inspect getters as we also check them when comparing entries.
      getters: true,
    });
  }

  function getErrorMessage(operator, message) {
    return message || kReadableOperator[operator];
  }

  function checkOperator(actual, expected, operator) {
    // In case both values are objects or functions explicitly mark them as not
    // reference equal for the `strictEqual` operator.
    if (
      operator === 'strictEqual' &&
      ((typeof actual === 'object' &&
        actual !== null &&
        typeof expected === 'object' &&
        expected !== null) ||
        (typeof actual === 'function' && typeof expected === 'function'))
    ) {
      operator = 'strictEqualObject';
    }

    return operator;
  }

  function getColoredMyersDiff(actual, expected) {
    const header = `${colors.green}actual${colors.white} ${colors.red}expected${colors.white}`;
    const skipped = false;

    const diff = myersDiff(actual.split(''), expected.split(''));
    let message = printSimpleMyersDiff(diff);

    if (skipped) {
      message += '...';
    }

    return { message, header, skipped };
  }

  function getStackedDiff(actual, expected) {
    const isStringComparison = typeof actual === 'string' && typeof expected === 'string';

    let message = `\n${colors.green}+${colors.white} ${actual}\n${colors.red}- ${colors.white}${expected}`;
    const stringsLen = actual.length + expected.length;
    const maxTerminalLength = process.stderr.isTTY ? process.stderr.columns : 80;
    const showIndicator = isStringComparison && (stringsLen <= maxTerminalLength);

    if (showIndicator) {
      let indicatorIdx = -1;

      for (let i = 0; i < actual.length; i++) {
        if (actual[i] !== expected[i]) {
          // Skip the indicator for the first 2 characters because the diff is immediately apparent
          // It is 3 instead of 2 to account for the quotes
          if (i >= 3) {
            indicatorIdx = i;
          }
          break;
        }
      }

      if (indicatorIdx !== -1) {
        message += `\n${(' ').repeat(indicatorIdx + 2)}^`;
      }
    }

    return { message };
  }

  function getSimpleDiff(originalActual, actual, originalExpected, expected) {
    let stringsLen = actual.length + expected.length;
    // Accounting for the quotes wrapping strings
    if (typeof originalActual === 'string') {
      stringsLen -= 2;
    }
    if (typeof originalExpected === 'string') {
      stringsLen -= 2;
    }
    if (stringsLen <= kMaxShortStringLength && (originalActual !== 0 || originalExpected !== 0)) {
      return { message: `${actual} !== ${expected}`, header: '' };
    }

    const isStringComparison = typeof originalActual === 'string' && typeof originalExpected === 'string';
    // colored myers diff
    if (isStringComparison && colors.hasColors) {
      return getColoredMyersDiff(actual, expected);
    }

    return getStackedDiff(actual, expected);
  }

  function isSimpleDiff(actual, inspectedActual, expected, inspectedExpected) {
    if (inspectedActual.length > 1 || inspectedExpected.length > 1) {
      return false;
    }

    return typeof actual !== 'object' || actual === null || typeof expected !== 'object' || expected === null;
  }

  function createErrDiff(actual, expected, operator, customMessage, diffType = 'simple') {
    operator = checkOperator(actual, expected, operator);

    let skipped = false;
    let message = '';
    const inspectedActual = inspectValue(actual);
    const inspectedExpected = inspectValue(expected);
    const inspectedSplitActual = inspectedActual.split('\n');
    const inspectedSplitExpected = inspectedExpected.split('\n');
    const showSimpleDiff = isSimpleDiff(actual, inspectedSplitActual, expected, inspectedSplitExpected);
    let header = `${colors.green}+ actual${colors.white} ${colors.red}- expected${colors.white}`;

    if (showSimpleDiff) {
      const simpleDiff = getSimpleDiff(actual, inspectedSplitActual[0], expected, inspectedSplitExpected[0]);
      message = simpleDiff.message;
      if (typeof simpleDiff.header !== 'undefined') {
        header = simpleDiff.header;
      }
      if (simpleDiff.skipped) {
        skipped = true;
      }
    } else if (inspectedActual === inspectedExpected) {
      // Handles the case where the objects are structurally the same but different references
      operator = 'notIdentical';
      if (inspectedSplitActual.length > 50 && diffType !== 'full') {
        message = `${inspectedSplitActual.slice(0, 50).join('\n')}\n...}`;
        skipped = true;
      } else {
        message = inspectedSplitActual.join('\n');
      }
      header = '';
    } else {
      const checkCommaDisparity = actual != null && typeof actual === 'object';
      const diff = myersDiff(inspectedSplitActual, inspectedSplitExpected, checkCommaDisparity);

      const myersDiffMessage = printMyersDiff(diff, operator);
      message = myersDiffMessage.message;

      if (operator === 'partialDeepStrictEqual') {
        header = `${colors.gray}${colors.hasColors ? '' : '+ '}actual${colors.white} ${colors.red}- expected${colors.white}`;
      }

      if (myersDiffMessage.skipped) {
        skipped = true;
      }
    }

    const headerMessage = `${getErrorMessage(operator, customMessage)}\n${header}`;
    const skippedMessage = skipped ? '\n... Skipped lines' : '';

    return `${headerMessage}${skippedMessage}\n${message}\n`;
  }

  function addEllipsis(string) {
    const lines = string.split('\n', 11);
    if (lines.length > 10) {
      lines.length = 10;
      return `${lines.join('\n')}\n...`;
    } else if (string.length > kMaxLongStringLength) {
      return `${string.slice(kMaxLongStringLength)}...`;
    }
    return string;
  }

  class AssertionError extends Error {
    constructor(options) {
      validateObject(options, 'options');
      const {
        message,
        operator,
        stackStartFn,
        details,
        // Compatibility with older versions.
        stackStartFunction,
        diff = 'simple',
      } = options;
      let {
        actual,
        expected,
      } = options;

      const limit = Error.stackTraceLimit;
      if (isErrorStackTraceLimitWritable()) Error.stackTraceLimit = 0;

      if (message != null) {
        if (kMethodsWithCustomMessageDiff.has(operator)) {
          super(createErrDiff(actual, expected, operator, message, diff));
        } else {
          super(String(message));
        }
      } else {
        // Reset colors on each call to make sure we handle dynamically set environment
        // variables correct.
        colors.refresh();
        // Prevent the error stack from being visible by duplicating the error
        // in a very close way to the original in case both sides are actually
        // instances of Error.
        if (typeof actual === 'object' && actual !== null &&
            typeof expected === 'object' && expected !== null &&
            'stack' in actual && actual instanceof Error &&
            'stack' in expected && expected instanceof Error) {
          actual = copyError(actual);
          expected = copyError(expected);
        }

        if (kMethodsWithCustomMessageDiff.has(operator)) {
          super(createErrDiff(actual, expected, operator, message, diff));
        } else if (operator === 'notDeepStrictEqual' ||
          operator === 'notStrictEqual') {
          // In case the objects are equal but the operator requires unequal, show
          // the first object and say A equals B
          let base = kReadableOperator[operator];
          const res = inspectValue(actual).split('\n');

          // In case "actual" is an object or a function, it should not be
          // reference equal.
          if (operator === 'notStrictEqual' &&
              ((typeof actual === 'object' && actual !== null) ||
               typeof actual === 'function')) {
            base = kReadableOperator.notStrictEqualObject;
          }

          // Only remove lines in case it makes sense to collapse those.
          if (res.length > 50 && diff !== 'full') {
            res[46] = `${colors.blue}...${colors.white}`;
            while (res.length > 47) {
              res.pop();
            }
          }

          // Only print a single input.
          if (res.length === 1) {
            super(`${base}${res[0].length > 5 ? '\n\n' : ' '}${res[0]}`);
          } else {
            super(`${base}\n\n${res.join('\n')}\n`);
          }
        } else {
          let res = inspectValue(actual);
          let other = inspectValue(expected);
          const knownOperator = kReadableOperator[operator];
          if (operator === 'notDeepEqual' && res === other) {
            res = `${knownOperator}\n\n${res}`;
            if (res.length > 1024 && diff !== 'full') {
              res = `${res.slice(0, 1021)}...`;
            }
            super(res);
          } else {
            if (res.length > kMaxLongStringLength && diff !== 'full') {
              res = `${res.slice(0, 509)}...`;
            }
            if (other.length > kMaxLongStringLength && diff !== 'full') {
              other = `${other.slice(0, 509)}...`;
            }
            if (operator === 'deepEqual') {
              res = `${knownOperator}\n\n${res}\n\nshould loosely deep-equal\n\n`;
            } else {
              const newOp = kReadableOperator[`${operator}Unequal`];
              if (newOp) {
                res = `${newOp}\n\n${res}\n\nshould not loosely deep-equal\n\n`;
              } else {
                other = ` ${operator} ${other}`;
              }
            }
            super(`${res}${other}`);
          }
        }
      }

      if (isErrorStackTraceLimitWritable()) Error.stackTraceLimit = limit;

      this.generatedMessage = !message;
      Object.defineProperty(this, 'name', {
        __proto__: null,
        value: 'AssertionError [ERR_ASSERTION]',
        enumerable: false,
        writable: true,
        configurable: true,
      });
      this.code = 'ERR_ASSERTION';
      if (details) {
        this.actual = undefined;
        this.expected = undefined;
        this.operator = undefined;
        for (let i = 0; i < details.length; i++) {
          this['message ' + i] = details[i].message;
          this['actual ' + i] = details[i].actual;
          this['expected ' + i] = details[i].expected;
          this['operator ' + i] = details[i].operator;
          this['stack trace ' + i] = details[i].stack;
        }
      } else {
        this.actual = actual;
        this.expected = expected;
        this.operator = operator;
      }
      captureStackTrace(this, stackStartFn || stackStartFunction);
      // Create error message including the error code in the name.
      this.stack; // eslint-disable-line no-unused-expressions
      // Reset the name.
      this.name = 'AssertionError';
      this.diff = diff;
    }

    toString() {
      return `${this.name} [${this.code}]: ${this.message}`;
    }

    [customInspect](recurseTimes, ctx) {
      // Long strings should not be fully inspected.
      const tmpActual = this.actual;
      const tmpExpected = this.expected;

      if (typeof this.actual === 'string') {
        this.actual = addEllipsis(this.actual);
      }
      if (typeof this.expected === 'string') {
        this.expected = addEllipsis(this.expected);
      }

      // This limits the `actual` and `expected` property default inspection to
      // the minimum depth. Otherwise those values would be too verbose compared
      // to the actual error message which contains a combined view of these two
      // input values.
      const result = inspect(this, {
        ...ctx,
        customInspect: false,
        depth: 0,
      });

      // Reset the properties after inspection.
      this.actual = tmpActual;
      this.expected = tmpExpected;

      return result;
    }
  }

  // ---- lib/internal/errors/error_source.js ----

  // The words that acorn does not count as a name.
  const keywords = new Set(('break case catch continue debugger default do else finally for function if ' +
    'return switch throw try var const while with new this super class extends export import null true ' +
    'false in instanceof typeof void delete').split(' '));

  // The end of the text, template or regular expression that starts at `i`; the end of the line if it
  // goes on there.
  function endOfQuoted(code, i) {
    const quote = code[i];
    let inClass = false;
    for (let at = i + 1; at < code.length; at++) {
      const c = code[at];
      if (c === '\\') {
        at++;
      } else if (quote === '`' && c === '$' && code[at + 1] === '{') {
        let depth = 0;
        for (const token of tokens(code, at + 1)) {
          if (token.label === '{') depth++;
          else if (token.label === '}' && --depth === 0) {
            at = token.end - 1;
            break;
          }
        }
        if (depth !== 0) return code.length;
      } else if (quote === '/' && (c === '[' || c === ']')) {
        inClass = c === '[';
      } else if (c === quote && !inClass) {
        return at + 1;
      }
    }
    return code.length;
  }

  // The tokens of a line of source text from `i` on: { label, start, end }. A label is `name`,
  // `string`, `num`, a keyword or the first char of any other token.
  function* tokens(code, i = 0) {
    const word = /[$_\p{ID_Start}\\#][$\u200c\u200d\p{ID_Continue}\\]*/uy;
    const number = /(?:\d|\.\d)[\w.]*/y;
    const space = /(?:\s|\/\/.*|\/\*.*?(?:\*\/|$))*/y;
    let last;
    while (true) {
      space.lastIndex = i;
      space.exec(code);
      const start = space.lastIndex;
      if (start >= code.length) return;
      const c = code[start];
      let label = c;
      word.lastIndex = number.lastIndex = start;
      if (word.test(code)) {
        i = word.lastIndex;
        const text = code.slice(start, i);
        label = keywords.has(text) && last !== '.' && last !== '?.' ? text : 'name';
      } else if (number.test(code)) {
        i = number.lastIndex;
        label = 'num';
      } else if (c === '"' || c === "'" || c === '`' ||
                 (c === '/' && (last === undefined || !(last === 'name' || last === 'num' || last === 'string' ||
                   last === 'this' || last === 'super' || last === 'null' || last === 'true' || last === 'false' ||
                   last === '`' || last === '/' || last === ')' || last === ']' || last === '}')))) {
        i = endOfQuoted(code, start);
        if (c === '"' || c === "'") label = 'string';
      } else if (c === '?' && code[start + 1] === '.' && !(code[start + 2] >= '0' && code[start + 2] <= '9')) {
        i = start + 2;
        label = '?.';
      } else if (code.startsWith('...', start)) {
        i = start + 3;
        label = '...';
      } else {
        i = start + 1;
      }
      last = label;
      yield { label, start, end: i };
    }
  }

  const memberAccessTokens = [ '.', '?.', '[', ']' ];
  const memberNameTokens = [ 'name', 'string', 'num' ];

  /**
   * Get the first expression in a code string at the startColumn.
   * @param {string} code source code line
   * @param {number} startColumn which column the error is constructed
   * @returns {string}
   */
  function getFirstExpression(code, startColumn) {
    let lastToken;
    let firstMemberAccessNameToken;
    let terminatingCol;
    let parenLvl = 0;
    // Tokenize the line to locate the expression at the startColumn.
    // The source line may be an incomplete JavaScript source, so do not parse the source line.
    for (const token of tokens(code)) {
      // Peek before the startColumn.
      if (token.start < startColumn) {
        // There is a semicolon. This is a statement before the startColumn, so reset the memo.
        if (token.label === ';') {
          firstMemberAccessNameToken = null;
          continue;
        }
        // Try to memo the member access expressions before the startColumn, so that the
        // returned source code contains more info:
        //   assert.ok(value)
        //          ^ startColumn
        // The member expression can also be like
        //   assert['ok'](value) or assert?.ok(value)
        //               ^ startColumn      ^ startColumn
        if (memberAccessTokens.includes(token.label) && lastToken?.label === 'name') {
          // First member access name token must be a 'name'.
          firstMemberAccessNameToken ??= lastToken;
        } else if (!memberAccessTokens.includes(token.label) &&
          !memberNameTokens.includes(token.label)) {
          // Reset the memo if it is not a simple member access.
          // For example: assert[(() => 'ok')()](value)
          //                                    ^ startColumn
          firstMemberAccessNameToken = null;
        }
        lastToken = token;
        continue;
      }
      // Now after the startColumn, this must be an expression.
      if (token.label === '(') {
        parenLvl++;
        continue;
      }
      if (token.label === ')') {
        parenLvl--;
        if (parenLvl === 0) {
          // A matched closing parenthesis found after the startColumn,
          // terminate here. Include the token.
          //   (assert.ok(false), assert.ok(true))
          //           ^ startColumn
          terminatingCol = token.start + 1;
          break;
        }
        continue;
      }
      if (token.label === ';') {
        // (node 24.22.1 passes the token itself to slice(): the expression is empty)
        return '';
      }
      // If no semicolon found after the startColumn. The string after the
      // startColumn must be the expression.
      //   assert.ok(false)
      //          ^ startColumn
    }
    const start = firstMemberAccessNameToken?.start ?? startColumn;
    return code.slice(start, terminatingCol);
  }

  // The expressions of the last calls that failed, by their place: ep9 reads the file for each one,
  // and a call in a loop can fail many times. (At most 256; then the map starts again.)
  let expressions = new Map();

  // The source expression of the call of `fn` that is on the stack now, or undefined.
  function getErrorSourceExpression(fn) {
    const err = {};
    const prepare = Object.getOwnPropertyDescriptor(Error, 'prepareStackTrace');
    let site;
    try {
      captureStackTrace(err, fn);
      // (a write would run the setter of a program that has an accessor here)
      Object.defineProperty(Error, 'prepareStackTrace',
                            { __proto__: null, value: (_, sites) => sites, writable: true, configurable: true });
      site = err.stack?.[0];
      const file = site?.getFileName();
      if (typeof file !== 'string') return;
      const lineNumber = site.getLineNumber();
      const columnNumber = site.getColumnNumber();
      const place = `${lineNumber}:${columnNumber}:${file}`;
      if (expressions.has(place)) return expressions.get(place);
      const line = n.sourceLine(file, lineNumber);
      const expression = line === undefined ? undefined : getFirstExpression(line, columnNumber - 1);
      if (expressions.size >= 256) expressions = new Map();
      expressions.set(place, expression);
      return expression;
    } catch {
      // No source text: node's text without one.
    } finally {
      if (prepare !== undefined) Object.defineProperty(Error, 'prepareStackTrace', prepare);
      else delete Error.prepareStackTrace;
    }
  }

  // ---- lib/internal/assert/utils.js ----

  // Escape control characters but not \n and \t to keep the line breaks and
  // indentation intact.
  // eslint-disable-next-line no-control-regex
  const escapeSequencesRegExp = /[\x00-\x08\x0b\x0c\x0e-\x1f]/g;
  const meta = [
    '\\u0000', '\\u0001', '\\u0002', '\\u0003', '\\u0004',
    '\\u0005', '\\u0006', '\\u0007', '\\b', '',
    '', '\\u000b', '\\f', '', '\\u000e',
    '\\u000f', '\\u0010', '\\u0011', '\\u0012', '\\u0013',
    '\\u0014', '\\u0015', '\\u0016', '\\u0017', '\\u0018',
    '\\u0019', '\\u001a', '\\u001b', '\\u001c', '\\u001d',
    '\\u001e', '\\u001f',
  ];

  const escapeFn = (str) => meta[str.charCodeAt(0)];

  function getErrMessage(fn) {
    const tmpLimit = Error.stackTraceLimit;
    const errorStackTraceLimitIsWritable = isErrorStackTraceLimitWritable();
    // Make sure the limit is set to 1. Otherwise it could fail (<= 0) or it
    // does to much work.
    if (errorStackTraceLimitIsWritable) Error.stackTraceLimit = 1;
    let source = getErrorSourceExpression(fn);
    if (errorStackTraceLimitIsWritable) Error.stackTraceLimit = tmpLimit;

    if (source) {
      source = source.replace(escapeSequencesRegExp, escapeFn);
      return `The expression evaluated to a falsy value:\n\n  ${source}\n`;
    }
  }

  function innerOk(fn, argLen, value, message) {
    if (!value) {
      let generatedMessage = false;

      if (argLen === 0) {
        generatedMessage = true;
        message = 'No value argument passed to `assert.ok()`';
      } else if (message == null) {
        generatedMessage = true;
        message = getErrMessage(fn);
      } else if (isError(message)) {
        throw message;
      }

      const err = new AssertionError({
        actual: value,
        expected: true,
        message,
        operator: '==',
        stackStartFn: fn,
      });
      err.generatedMessage = generatedMessage;
      throw err;
    }
  }

  // ---- lib/assert.js ----

  const kOptions = Symbol('options');

  let isDeepEqual;
  let isDeepStrictEqual;
  let isPartialStrictEqual;

  function lazyLoadComparison() {
    const comparison = n.comparisons();
    isDeepEqual = comparison.isDeepEqual;
    isDeepStrictEqual = comparison.isDeepStrictEqual;
    isPartialStrictEqual = comparison.isPartialStrictEqual;
  }

  let warned = false;

  // The assert module provides functions that throw
  // AssertionError's when particular conditions are not met. The
  // assert module must conform to the following interface.

  const assert = ok;

  const NO_EXCEPTION_SENTINEL = {};


  function Assert(options) {
    if (!new.target) {
      throw new ERR_CONSTRUCT_CALL_REQUIRED('Assert');
    }

    options = Object.assign({ __proto__: null, strict: true, skipPrototype: false }, options);

    const allowedDiffs = ['simple', 'full'];
    if (options.diff !== undefined) {
      validateOneOf(options.diff, 'options.diff', allowedDiffs);
    }

    this.AssertionError = AssertionError;
    Object.defineProperty(this, kOptions, {
      __proto__: null,
      value: options,
      enumerable: false,
      configurable: false,
      writable: false,
    });

    if (options.strict) {
      this.equal = this.strictEqual;
      this.deepEqual = this.deepStrictEqual;
      this.notEqual = this.notStrictEqual;
      this.notDeepEqual = this.notDeepStrictEqual;
    }
  }

  // All of the following functions must throw an AssertionError
  // when a corresponding condition is not met, with a message that
  // may be undefined if not provided. All assertion methods provide
  // both the actual and expected values to the assertion error for
  // display purposes.

  // DESTRUCTURING WARNING: All Assert.prototype methods use optional chaining
  // (this?.[kOptions]) to safely access instance configuration. When methods are
  // destructured from an Assert instance (e.g., const {strictEqual} = myAssert),
  // they lose their `this` context and will use default behavior instead of the
  // instance's custom options.

  function innerFail(obj) {
    if (obj.message instanceof Error) throw obj.message;

    throw new AssertionError(obj);
  }

  Assert.prototype.fail = function fail(actual, expected, message, operator, stackStartFn) {
    const argsLen = arguments.length;

    let internalMessage = false;
    if (actual == null && argsLen <= 1) {
      internalMessage = true;
      message = 'Failed';
    } else if (argsLen === 1) {
      message = actual;
      actual = undefined;
    } else {
      if (warned === false) {
        warned = true;
        process.emitWarning(
          'assert.fail() with more than one argument is deprecated. ' +
            'Please use assert.strictEqual() instead or only pass a message.',
          'DeprecationWarning',
          'DEP0094',
        );
      }
      if (argsLen === 2)
        operator = '!=';
    }

    if (message instanceof Error) throw message;

    // IMPORTANT: When adding new references to `this`, ensure they use optional chaining
    // (this?.[kOptions]?.diff) to handle cases where the method is destructured from an
    // Assert instance and loses its context. Destructured methods will fall back
    // to default behavior when `this` is undefined.
    const errArgs = {
      actual,
      expected,
      operator: operator === undefined ? 'fail' : operator,
      stackStartFn: stackStartFn || fail,
      message,
      diff: this?.[kOptions]?.diff,
    };
    const err = new AssertionError(errArgs);
    if (internalMessage) {
      err.generatedMessage = true;
    }
    throw err;
  };

  // The AssertionError is defined in internal/error.
  assert.AssertionError = AssertionError;

  function ok(...args) {
    innerOk(ok, args.length, ...args);
  }

  Assert.prototype.ok = function ok(...args) {
    innerOk(ok, args.length, ...args);
  };

  Assert.prototype.equal = function equal(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    // eslint-disable-next-line eqeqeq
    if (actual != expected && (!Number.isNaN(actual) || !Number.isNaN(expected))) {
      innerFail({
        actual,
        expected,
        message,
        operator: '==',
        stackStartFn: equal,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  Assert.prototype.notEqual = function notEqual(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    // eslint-disable-next-line eqeqeq
    if (actual == expected || (Number.isNaN(actual) && Number.isNaN(expected))) {
      innerFail({
        actual,
        expected,
        message,
        operator: '!=',
        stackStartFn: notEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  Assert.prototype.deepEqual = function deepEqual(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    if (isDeepEqual === undefined) lazyLoadComparison();
    if (!isDeepEqual(actual, expected)) {
      innerFail({
        actual,
        expected,
        message,
        operator: 'deepEqual',
        stackStartFn: deepEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  Assert.prototype.notDeepEqual = function notDeepEqual(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    if (isDeepEqual === undefined) lazyLoadComparison();
    if (isDeepEqual(actual, expected)) {
      innerFail({
        actual,
        expected,
        message,
        operator: 'notDeepEqual',
        stackStartFn: notDeepEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  Assert.prototype.deepStrictEqual = function deepStrictEqual(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    if (isDeepEqual === undefined) lazyLoadComparison();
    if (!isDeepStrictEqual(actual, expected, this?.[kOptions]?.skipPrototype)) {
      innerFail({
        actual,
        expected,
        message,
        operator: 'deepStrictEqual',
        stackStartFn: deepStrictEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  Assert.prototype.notDeepStrictEqual = notDeepStrictEqual;
  function notDeepStrictEqual(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    if (isDeepEqual === undefined) lazyLoadComparison();
    if (isDeepStrictEqual(actual, expected, this?.[kOptions]?.skipPrototype)) {
      innerFail({
        actual,
        expected,
        message,
        operator: 'notDeepStrictEqual',
        stackStartFn: notDeepStrictEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  }

  Assert.prototype.strictEqual = function strictEqual(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    if (!Object.is(actual, expected)) {
      innerFail({
        actual,
        expected,
        message,
        operator: 'strictEqual',
        stackStartFn: strictEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  Assert.prototype.notStrictEqual = function notStrictEqual(actual, expected, message) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    if (Object.is(actual, expected)) {
      innerFail({
        actual,
        expected,
        message,
        operator: 'notStrictEqual',
        stackStartFn: notStrictEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  Assert.prototype.partialDeepStrictEqual = function partialDeepStrictEqual(
    actual,
    expected,
    message,
  ) {
    if (arguments.length < 2) {
      throw new ERR_MISSING_ARGS('actual', 'expected');
    }
    if (isDeepEqual === undefined) lazyLoadComparison();
    if (!isPartialStrictEqual(actual, expected)) {
      innerFail({
        actual,
        expected,
        message,
        operator: 'partialDeepStrictEqual',
        stackStartFn: partialDeepStrictEqual,
        diff: this?.[kOptions]?.diff,
      });
    }
  };

  class Comparison {
    constructor(obj, keys, actual) {
      for (const key of keys) {
        if (key in obj) {
          if (actual !== undefined &&
              typeof actual[key] === 'string' &&
              isRegExp(obj[key]) &&
              obj[key].exec(actual[key]) !== null) {
            this[key] = actual[key];
          } else {
            this[key] = obj[key];
          }
        }
      }
    }
  }

  function compareExceptionKey(actual, expected, key, message, keys, fn) {
    if (!(key in actual) || !isDeepStrictEqual(actual[key], expected[key])) {
      if (!message) {
        // Create placeholder objects to create a nice output.
        const a = new Comparison(actual, keys);
        const b = new Comparison(expected, keys, actual);

        const err = new AssertionError({
          actual: a,
          expected: b,
          operator: 'deepStrictEqual',
          stackStartFn: fn,
          diff: this?.[kOptions]?.diff,
        });
        err.actual = actual;
        err.expected = expected;
        err.operator = fn.name;
        throw err;
      }
      innerFail({
        actual,
        expected,
        message,
        operator: fn.name,
        stackStartFn: fn,
        diff: this?.[kOptions]?.diff,
      });
    }
  }

  function expectedException(actual, expected, message, fn) {
    let generatedMessage = false;
    let throwError = false;

    if (typeof expected !== 'function') {
      // Handle regular expressions.
      if (isRegExp(expected)) {
        const str = String(actual);
        if (expected.exec(str) !== null)
          return;

        if (!message) {
          generatedMessage = true;
          message = 'The input did not match the regular expression ' +
                    `${inspect(expected)}. Input:\n\n${inspect(str)}\n`;
        }
        throwError = true;
        // Handle primitives properly.
      } else if (typeof actual !== 'object' || actual === null) {
        const err = new AssertionError({
          actual,
          expected,
          message,
          operator: 'deepStrictEqual',
          stackStartFn: fn,
          diff: this?.[kOptions]?.diff,
        });
        err.operator = fn.name;
        throw err;
      } else {
        // Handle validation objects.
        const keys = Object.keys(expected);
        // Special handle errors to make sure the name and the message are
        // compared as well.
        if (expected instanceof Error) {
          keys.push('name', 'message');
        } else if (keys.length === 0) {
          throw new ERR_INVALID_ARG_VALUE('error',
                                          expected, 'may not be an empty object');
        }
        if (isDeepEqual === undefined) lazyLoadComparison();
        for (const key of keys) {
          if (typeof actual[key] === 'string' &&
              isRegExp(expected[key]) &&
              expected[key].exec(actual[key]) !== null) {
            continue;
          }
          compareExceptionKey(actual, expected, key, message, keys, fn);
        }
        return;
      }
    // Guard instanceof against arrow functions as they don't have a prototype.
    // Check for matching Error classes.
    } else if (expected.prototype !== undefined && actual instanceof expected) {
      return;
    } else if (Error.isPrototypeOf(expected)) {
      if (!message) {
        generatedMessage = true;
        message = 'The error is expected to be an instance of ' +
          `"${expected.name}". Received `;
        if (isError(actual)) {
          const name = (actual.constructor?.name) ||
                       actual.name;
          if (expected.name === name) {
            message += 'an error with identical name but a different prototype.';
          } else {
            message += `"${name}"`;
          }
          if (actual.message) {
            message += `\n\nError message:\n\n${actual.message}`;
          }
        } else {
          message += `"${inspect(actual, { depth: -1 })}"`;
        }
      }
      throwError = true;
    } else {
      // Check validation functions return value.
      const res = expected.call({}, actual);
      if (res !== true) {
        if (!message) {
          generatedMessage = true;
          const name = expected.name ? `"${expected.name}" ` : '';
          message = `The ${name}validation function is expected to return` +
            ` "true". Received ${inspect(res)}`;

          if (isError(actual)) {
            message += `\n\nCaught error:\n\n${actual}`;
          }
        }
        throwError = true;
      }
    }

    if (throwError) {
      const err = new AssertionError({
        actual,
        expected,
        message,
        operator: fn.name,
        stackStartFn: fn,
        diff: this?.[kOptions]?.diff,
      });
      err.generatedMessage = generatedMessage;
      throw err;
    }
  }

  function getActual(fn) {
    validateFunction(fn, 'fn');
    try {
      fn();
    } catch (e) {
      return e;
    }
    return NO_EXCEPTION_SENTINEL;
  }

  function checkIsPromise(obj) {
    // Accept native ES6 promises and promises that are implemented in a similar
    // way. Do not accept thenables that use a function as `obj` and that have no
    // `catch` handler.
    return isPromise(obj) ||
      (obj !== null && typeof obj === 'object' &&
      typeof obj.then === 'function' &&
      typeof obj.catch === 'function');
  }

  async function waitForActual(promiseFn) {
    let resultPromise;
    if (typeof promiseFn === 'function') {
      // Return a rejected promise if `promiseFn` throws synchronously.
      resultPromise = promiseFn();
      // Fail in case no promise is returned.
      if (!checkIsPromise(resultPromise)) {
        throw new ERR_INVALID_RETURN_VALUE('instance of Promise',
                                           'promiseFn', resultPromise);
      }
    } else if (checkIsPromise(promiseFn)) {
      resultPromise = promiseFn;
    } else {
      throw new ERR_INVALID_ARG_TYPE(
        'promiseFn', ['Function', 'Promise'], promiseFn);
    }

    try {
      await resultPromise;
    } catch (e) {
      return e;
    }
    return NO_EXCEPTION_SENTINEL;
  }

  function expectsError(stackStartFn, actual, error, message) {
    if (typeof error === 'string') {
      if (arguments.length === 4) {
        throw new ERR_INVALID_ARG_TYPE('error',
                                       ['Object', 'Error', 'Function', 'RegExp'],
                                       error);
      }
      if (typeof actual === 'object' && actual !== null) {
        if (actual.message === error) {
          throw new ERR_AMBIGUOUS_ARGUMENT(
            'error/message',
            `The error message "${actual.message}" is identical to the message.`,
          );
        }
      } else if (actual === error) {
        throw new ERR_AMBIGUOUS_ARGUMENT(
          'error/message',
          `The error "${actual}" is identical to the message.`,
        );
      }
      message = error;
      error = undefined;
    } else if (error != null &&
               typeof error !== 'object' &&
               typeof error !== 'function') {
      throw new ERR_INVALID_ARG_TYPE('error',
                                     ['Object', 'Error', 'Function', 'RegExp'],
                                     error);
    }

    if (actual === NO_EXCEPTION_SENTINEL) {
      let details = '';
      if (error?.name) {
        details += ` (${error.name})`;
      }
      details += message ? `: ${message}` : '.';
      const fnType = stackStartFn === Assert.prototype.rejects ? 'rejection' : 'exception';
      innerFail({
        actual: undefined,
        expected: error,
        operator: stackStartFn.name,
        message: `Missing expected ${fnType}${details}`,
        stackStartFn,
        diff: this?.[kOptions]?.diff,
      });
    }

    if (!error)
      return;

    expectedException.call(this, actual, error, message, stackStartFn);
  }

  function hasMatchingError(actual, expected) {
    if (typeof expected !== 'function') {
      if (isRegExp(expected)) {
        const str = String(actual);
        return expected.exec(str) !== null;
      }
      throw new ERR_INVALID_ARG_TYPE(
        'expected', ['Function', 'RegExp'], expected,
      );
    }
    // Guard instanceof against arrow functions as they don't have a prototype.
    if (expected.prototype !== undefined && actual instanceof expected) {
      return true;
    }
    if (Error.isPrototypeOf(expected)) {
      return false;
    }
    return expected.call({}, actual) === true;
  }

  function expectsNoError(stackStartFn, actual, error, message) {
    if (actual === NO_EXCEPTION_SENTINEL)
      return;

    if (typeof error === 'string') {
      message = error;
      error = undefined;
    }

    if (!error || hasMatchingError(actual, error)) {
      const details = message ? `: ${message}` : '.';
      const fnType = stackStartFn === Assert.prototype.doesNotReject ?
        'rejection' : 'exception';
      innerFail({
        actual,
        expected: error,
        operator: stackStartFn.name,
        message: `Got unwanted ${fnType}${details}\n` +
                 `Actual message: "${actual?.message}"`,
        stackStartFn,
        diff: this?.[kOptions]?.diff,
      });
    }
    throw actual;
  }

  Assert.prototype.throws = function throws(promiseFn, ...args) {
    expectsError(throws, getActual(promiseFn), ...args);
  };

  Assert.prototype.rejects = async function rejects(promiseFn, ...args) {
    expectsError(rejects, await waitForActual(promiseFn), ...args);
  };

  Assert.prototype.doesNotThrow = function doesNotThrow(fn, ...args) {
    expectsNoError(doesNotThrow, getActual(fn), ...args);
  };

  Assert.prototype.doesNotReject = async function doesNotReject(fn, ...args) {
    expectsNoError(doesNotReject, await waitForActual(fn), ...args);
  };

  Assert.prototype.ifError = function ifError(err) {
    if (err !== null && err !== undefined) {
      let message = 'ifError got unwanted exception: ';
      if (typeof err === 'object' && typeof err.message === 'string') {
        if (err.message.length === 0 && err.constructor) {
          message += err.constructor.name;
        } else {
          message += err.message;
        }
      } else {
        message += inspect(err);
      }

      const newErr = new AssertionError({
        actual: err,
        expected: null,
        operator: 'ifError',
        message,
        stackStartFn: ifError,
        diff: this?.[kOptions]?.diff,
      });

      // Make sure we actually have a stack trace!
      const origStack = err.stack;

      if (typeof origStack === 'string') {
        // This will remove any duplicated frames from the error frames taken
        // from within `ifError` and add the original error frames to the newly
        // created ones.
        const origStackStart = origStack.indexOf('\n    at');
        if (origStackStart !== -1) {
          const originalFrames = origStack.slice(origStackStart + 1).split('\n',
          );
          // Filter all frames existing in err.stack.
          let newFrames = newErr.stack.split('\n');
          for (const errFrame of originalFrames) {
            // Find the first occurrence of the frame.
            const pos = newFrames.indexOf(errFrame);
            if (pos !== -1) {
              // Only keep new frames.
              newFrames = newFrames.slice(0, pos);
              break;
            }
          }
          const stackStart = newFrames.join('\n');
          const stackEnd = originalFrames.join('\n');
          newErr.stack = `${stackStart}\n${stackEnd}`;
        }
      }

      throw newErr;
    }
  };

  function internalMatch(string, regexp, message, fn) {
    if (!isRegExp(regexp)) {
      throw new ERR_INVALID_ARG_TYPE(
        'regexp', 'RegExp', regexp,
      );
    }
    const match = fn === Assert.prototype.match;
    if (typeof string !== 'string' ||
        regexp.exec(string) !== null !== match) {
      if (message instanceof Error) {
        throw message;
      }

      const generatedMessage = !message;

      // 'The input was expected to not match the regular expression ' +
      message ||= (typeof string !== 'string' ?
        'The "string" argument must be of type string. Received type ' +
          `${typeof string} (${inspect(string)})` :
        (match ?
          'The input did not match the regular expression ' :
          'The input was expected to not match the regular expression ') +
            `${inspect(regexp)}. Input:\n\n${inspect(string)}\n`);
      const err = new AssertionError({
        actual: string,
        expected: regexp,
        message,
        operator: fn.name,
        stackStartFn: fn,
        diff: this?.[kOptions]?.diff,
      });
      err.generatedMessage = generatedMessage;
      throw err;
    }
  }

  Assert.prototype.match = function match(string, regexp, message) {
    internalMatch(string, regexp, message, match);
  };

  Assert.prototype.doesNotMatch = function doesNotMatch(string, regexp, message) {
    internalMatch(string, regexp, message, doesNotMatch);
  };

  function strict(...args) {
    innerOk(strict, args.length, ...args);
  }

  // TODO(aduh95): take `ok` from `Assert.prototype` instead of a self-ref in a next major.
  assert.ok = assert;
  ([
    'fail', 'equal', 'notEqual', 'deepEqual', 'notDeepEqual',
    'deepStrictEqual', 'notDeepStrictEqual', 'strictEqual',
    'notStrictEqual', 'partialDeepStrictEqual', 'match', 'doesNotMatch',
    'throws', 'rejects', 'doesNotThrow', 'doesNotReject', 'ifError',
  ]).forEach((name) => {
    assert[name] = Assert.prototype[name];
  });

  assert.strict = Object.assign(strict, assert, {
    equal: assert.strictEqual,
    deepEqual: assert.deepStrictEqual,
    notEqual: assert.notStrictEqual,
    notDeepEqual: assert.notDeepStrictEqual,
  });

  assert.strict.Assert = Assert;
  assert.strict.strict = assert.strict;

  assert.Assert = Assert;

  return assert;
})
