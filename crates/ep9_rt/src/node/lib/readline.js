// Ported for ep9 from Node.js lib/internal/readline/callbacks.js and CSI of
// lib/internal/readline/utils.js. Read from the sources in the node v24.22.1 binary (the e2e
// reference node). MIT (THIRD-PARTY-LICENSE, "Node.js"):
//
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
// ep9 changes: no primordials and no internal modules. Not here: Interface, createInterface,
// emitKeypressEvents and readline/promises (ep9 has no process.stdin).
//
// The completion value is a function (n) -> the exports of node:readline.
(function (n) {
  'use strict';

  const {
    codes: { ERR_INVALID_ARG_VALUE },
    makeNodeErrorWithCode,
    validateFunction,
  } = n.errors();
  const process = n.load('node:process');
  const ERR_INVALID_CURSOR_POS = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_CURSOR_POS',
    () => 'Cannot set cursor row without setting its column');

  // The control sequences of the terminal: ESC [ ...
  const CSI = (strings, ...args) => '\x1b[' + String.raw({ raw: strings }, ...args);
  const kClearToLineBeginning = CSI`1K`;
  const kClearToLineEnd = CSI`0K`;
  const kClearLine = CSI`2K`;
  const kClearScreenDown = CSI`0J`;

  function cursorTo(stream, x, y, callback) {
    if (callback !== undefined) {
      validateFunction(callback, 'callback');
    }

    if (typeof y === 'function') {
      callback = y;
      y = undefined;
    }

    if (Number.isNaN(x)) throw new ERR_INVALID_ARG_VALUE('x', x);
    if (Number.isNaN(y)) throw new ERR_INVALID_ARG_VALUE('y', y);

    if (stream == null || (typeof x !== 'number' && typeof y !== 'number')) {
      if (typeof callback === 'function') process.nextTick(callback, null);
      return true;
    }

    if (typeof x !== 'number') throw new ERR_INVALID_CURSOR_POS();

    const data = typeof y !== 'number' ? CSI`${x + 1}G` : CSI`${y + 1};${x + 1}H`;
    return stream.write(data, callback);
  }

  function moveCursor(stream, dx, dy, callback) {
    if (callback !== undefined) {
      validateFunction(callback, 'callback');
    }

    if (stream == null || !(dx || dy)) {
      if (typeof callback === 'function') process.nextTick(callback, null);
      return true;
    }

    let data = '';

    if (dx < 0) {
      data += CSI`${-dx}D`;
    } else if (dx > 0) {
      data += CSI`${dx}C`;
    }

    if (dy < 0) {
      data += CSI`${-dy}A`;
    } else if (dy > 0) {
      data += CSI`${dy}B`;
    }

    return stream.write(data, callback);
  }

  function clearLine(stream, dir, callback) {
    if (callback !== undefined) {
      validateFunction(callback, 'callback');
    }

    if (stream === null || stream === undefined) {
      if (typeof callback === 'function') process.nextTick(callback, null);
      return true;
    }

    const type =
      dir < 0 ? kClearToLineBeginning : dir > 0 ? kClearToLineEnd : kClearLine;
    return stream.write(type, callback);
  }

  function clearScreenDown(stream, callback) {
    if (callback !== undefined) {
      validateFunction(callback, 'callback');
    }

    if (stream === null || stream === undefined) {
      if (typeof callback === 'function') process.nextTick(callback, null);
      return true;
    }

    return stream.write(kClearScreenDown, callback);
  }

  return { clearLine, clearScreenDown, cursorTo, moveCursor };
})
