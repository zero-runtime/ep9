// stress-every: 7
'use strict';
// Twin test for replaced members, mutated inspect.colors before/after first styleText, and stack lines.
const util = require('node:util');
const tty = require('node:tty');

// 1. Mutating util.inspect.colors BEFORE the first styleText call in a fresh module state
// (we test both array slow-path live read and string path cache behavior).
{
  const origBlue = util.inspect.colors.blue;
  util.inspect.colors.blue = [94, 39];
  try {
    console.log('blue modified first:', JSON.stringify(util.styleText('blue', 'x', { validateStream: false })));
    console.log('blue modified arr:', JSON.stringify(util.styleText(['blue'], 'x', { validateStream: false })));
    // Restore: array path reads live inspect.colors, string path keeps its initialized cache.
    util.inspect.colors.blue = origBlue;
    console.log('blue restored str:', JSON.stringify(util.styleText('blue', 'x', { validateStream: false })));
    console.log('blue restored arr:', JSON.stringify(util.styleText(['blue'], 'x', { validateStream: false })));
  } finally {
    util.inspect.colors.blue = origBlue;
  }
}

// 2. Replaced Array.isArray and ArrayBuffer.isView do not break util.isArray or util.types.isArrayBufferView.
{
  const origIsArray = Array.isArray;
  const origIsView = ArrayBuffer.isView;
  Array.isArray = () => 'replaced';
  ArrayBuffer.isView = () => 'replaced';
  try {
    const origEmit = process.emitWarning;
    process.emitWarning = () => {};
    try {
      console.log('util.isArray:', util.isArray([]), util.isArray({}));
    } finally {
      process.emitWarning = origEmit;
    }
    console.log('util.types.isArrayBufferView:', util.types.isArrayBufferView(new Uint8Array(1)), util.types.isArrayBufferView({}));
  } finally {
    Array.isArray = origIsArray;
    ArrayBuffer.isView = origIsView;
  }
}

// 3. util.inspect.styles mutation is observed by colors: true.
{
  const origNum = util.inspect.styles.number;
  util.inspect.styles.number = 'red';
  try {
    console.log('inspect style num:', JSON.stringify(util.inspect(42, { colors: true })));
  } finally {
    util.inspect.styles.number = origNum;
  }
}

// 4. util.format & util.formatWithOptions basics + replaced Object.prototype keys.
{
  Object.prototype.validateStream = false;
  try {
    // validateStream inherited from Object.prototype is seen by styleText fast path.
    console.log('proto validateStream:', JSON.stringify(util.styleText('green', 'ok', {})));
  } finally {
    delete Object.prototype.validateStream;
  }
  console.log('format:', util.format('%s:%d:%j', 'a', 7, { b: 1 }));
  console.log('formatWithOptions:', util.formatWithOptions({ depth: 0 }, '%O', { a: { b: 1 } }));
}

// 5. Stack frames carry node:util / node:internal/tty module tags.
{
  for (const [label, fn] of [
    ['promisify', () => util.promisify(1)],
    ['deprecate', () => util.deprecate(() => {}, 'm', 1)],
    ['styleText', () => util.styleText('nope', 'a', { validateStream: false })],
    ['stripVT', () => util.stripVTControlCharacters(1)],
    ['callbackify', () => util.callbackify(1)],
    ['hasColors', () => tty.WriteStream.prototype.hasColors(1)],
  ]) {
    try {
      fn();
    } catch (e) {
      const hasNodeFrame = e.stack.includes('node:util') || e.stack.includes('node:internal/');
      console.log('stack', label, e.code, hasNodeFrame);
    }
  }
}
