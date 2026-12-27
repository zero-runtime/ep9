// Ported for ep9 from Node.js lib/string_decoder.js and src/string_decoder.cc (v24.22.1; the e2e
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
// ep9 changes: no primordials and no internal modules; the steps of the C++ part (decode, flush) are here,
// on the state of 7 bytes that node has. The texts come from Buffer.prototype.toString.
//
//   chunk ─► the bytes that an open character of the last chunk misses ─► its text
//         ─► the rest, but for an open character at its end (kept in the state) ─► its text
//
// The completion value is a function (n) -> the exports of node:string_decoder.
(function (n) {
  'use strict';

  const { Buffer } = n.load('node:buffer');
  const { codes, makeNodeErrorWithCode } = n.errors();
  const ERR_UNKNOWN_ENCODING = makeNodeErrorWithCode(TypeError, 'ERR_UNKNOWN_ENCODING',
    (encoding) => n.load('node:util').format('Unknown encoding: %s', encoding));

  // The state: the bytes of an open character, then these.
  const kIncompleteCharactersStart = 0;
  const kIncompleteCharactersEnd = 4;
  const kMissingBytes = 4;
  const kBufferedBytes = 5;
  const kEncodingField = 6;
  const kSize = 7;

  const kNativeDecoder = Symbol('kNativeDecoder');
  // (the numbers of node's enum)
  const encodingsMap = { ascii: 0, utf8: 1, base64: 2, utf16le: 3, latin1: 4, hex: 5, base64url: 7 };
  const names = Object.keys(encodingsMap);
  const nameOf = (state) => names.find((name) => encodingsMap[name] === state[kEncodingField]);

  function normalizeEncoding(encoding) {
    if (encoding == null || encoding === '') return 'utf8';
    // (node asks the length first: a symbol or ['utf8'] is no name)
    const { length } = encoding;
    if (typeof length !== 'number') return undefined;
    const name = `${encoding}`.toLowerCase();
    if (name.length !== length) return undefined;
    switch (name) {
      case 'utf-8': return 'utf8';
      case 'ucs2':
      case 'ucs-2':
      case 'utf-16le': return 'utf16le';
      case 'binary': return 'latin1';
      default: return Object.hasOwn(encodingsMap, name) ? name : undefined;
    }
  }

  function StringDecoder(encoding) {
    this.encoding = normalizeEncoding(encoding);
    if (this.encoding === undefined) {
      throw new ERR_UNKNOWN_ENCODING(encoding);
    }
    this[kNativeDecoder] = Buffer.alloc(kSize);
    this[kNativeDecoder][kEncodingField] = encodingsMap[this.encoding];
  }

  // Counts the bytes at the end of `data` that belong to an open character.
  function findOpen(state, data, encoding) {
    const { length } = data;
    const last = data[length - 1];
    if (encoding === 'utf8') {
      if ((last & 0x80) === 0) return;
      for (let i = length - 1; ; i--) {
        state[kBufferedBytes]++;
        const byte = data[i];
        if ((byte & 0xC0) === 0x80) {
          // This byte does not start a character. With 4 of them, or with no start at all, the text is
          // no UTF-8: toString handles it.
          if (state[kBufferedBytes] >= 4 || i === 0) {
            state[kBufferedBytes] = 0;
            return;
          }
          continue;
        }
        // The first byte says how long the character should be.
        let size;
        if ((byte & 0xE0) === 0xC0) size = 2;
        else if ((byte & 0xF0) === 0xE0) size = 3;
        else if ((byte & 0xF8) === 0xF0) size = 4;
        else size = 0;
        if (state[kBufferedBytes] >= size) state[kBufferedBytes] = 0;
        else state[kMissingBytes] = size - state[kBufferedBytes];
        return;
      }
    }
    if (encoding === 'utf16le') {
      if (length % 2 === 1) {
        state[kBufferedBytes] = 1;
        state[kMissingBytes] = 1;
      } else if ((last & 0xFC) === 0xD8) {
        // The first half of a surrogate pair.
        state[kBufferedBytes] = 2;
        state[kMissingBytes] = 2;
      }
      return;
    }
    state[kBufferedBytes] = length % 3;
    if (state[kBufferedBytes] > 0) state[kMissingBytes] = 3 - state[kBufferedBytes];
  }

  function decode(state, view) {
    // (also a view whose buffer was transferred)
    if (view.byteLength === 0) return '';
    let data = Buffer.from(view.buffer, view.byteOffset, view.byteLength);
    const encoding = nameOf(state);
    if (encoding === 'ascii' || encoding === 'latin1' || encoding === 'hex') return data.toString(encoding);

    let prepend = '';
    if (state[kMissingBytes] > 0) {
      if (encoding === 'utf8') {
        for (let i = 0; i < data.length && i < state[kMissingBytes]; i++) {
          if ((data[i] & 0xC0) !== 0x80) {
            // This byte should continue the character and does not: it starts a new one.
            state[kMissingBytes] = 0;
            data.copy(state, state[kBufferedBytes], 0, i);
            state[kBufferedBytes] += i;
            data = data.subarray(i);
            break;
          }
        }
      }
      const found = Math.min(data.length, state[kMissingBytes]);
      data.copy(state, state[kBufferedBytes], 0, found);
      data = data.subarray(found);
      state[kMissingBytes] -= found;
      state[kBufferedBytes] += found;
      if (state[kMissingBytes] === 0) {
        prepend = state.toString(encoding, 0, state[kBufferedBytes]);
        state[kBufferedBytes] = 0;
      }
    }
    if (data.length === 0) return prepend;

    findOpen(state, data, encoding);
    const end = data.length - state[kBufferedBytes];
    data.copy(state, 0, end);
    return prepend + data.toString(encoding, 0, end);
  }

  function flush(state) {
    const encoding = nameOf(state);
    if (encoding === 'utf16le' && state[kBufferedBytes] % 2 === 1) {
      // Ignore a single trailing byte, like the JS decoder does.
      state[kMissingBytes]--;
      state[kBufferedBytes]--;
    }
    const text = state.toString(encoding, 0, state[kBufferedBytes]);
    state[kMissingBytes] = 0;
    state[kBufferedBytes] = 0;
    return text;
  }

  StringDecoder.prototype.write = function write(buf) {
    if (typeof buf === 'string')
      return buf;
    if (!ArrayBuffer.isView(buf))
      throw new codes.ERR_INVALID_ARG_TYPE('buf', ['Buffer', 'TypedArray', 'DataView'], buf);
    if (!this[kNativeDecoder]) {
      throw new codes.ERR_INVALID_THIS('StringDecoder');
    }
    return decode(this[kNativeDecoder], buf);
  };

  StringDecoder.prototype.end = function end(buf) {
    const ret = buf === undefined ? '' : this.write(buf);
    if (this[kNativeDecoder][kBufferedBytes] > 0)
      return ret + flush(this[kNativeDecoder]);
    return ret;
  };

  /* Everything below this line is undocumented legacy stuff. */
  StringDecoder.prototype.text = function text(buf, offset) {
    this[kNativeDecoder][kMissingBytes] = 0;
    this[kNativeDecoder][kBufferedBytes] = 0;
    return this.write(buf.slice(offset));
  };

  Object.defineProperties(StringDecoder.prototype, {
    lastChar: {
      __proto__: null,
      configurable: true,
      enumerable: true,
      get() {
        return this[kNativeDecoder].subarray(kIncompleteCharactersStart, kIncompleteCharactersEnd);
      },
    },
    lastNeed: {
      __proto__: null,
      configurable: true,
      enumerable: true,
      get() {
        return this[kNativeDecoder][kMissingBytes];
      },
    },
    lastTotal: {
      __proto__: null,
      configurable: true,
      enumerable: true,
      get() {
        return this[kNativeDecoder][kBufferedBytes] + this[kNativeDecoder][kMissingBytes];
      },
    },
  });

  return { StringDecoder };
})
