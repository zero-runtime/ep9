// Ported for ep9 from Node.js lib/buffer.js, with FastBuffer of lib/internal/buffer.js,
// normalizeEncoding of lib/internal/util.js and isInsideNodeModules of src/node_util.cc. Read from
// the sources in the node v24.22.1 binary (the e2e reference node). MIT (THIRD-PARTY-LICENSE,
// "Node.js"):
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
// ep9 changes: no primordials and no internal modules; the bindings are the host functions of
// node/buffer/mod.rs, which also has the pool; Buffer.from, .byteLength, .concat and the methods
// toString, write, copy and subarray are fronts in Rust: they do the usual calls, and each other
// call comes to the function of the same name here (`slow`); an encoding is a number (`encodingId`).
// Left out (node/buffer/mod.rs says why): the functions for numbers, swap16 to swap64,
// copyBytesFrom, SlowBuffer, transcode, isUtf8, isAscii, Blob, File, atob, btoa.
//
// The completion value is a function (n) -> the exports of node:buffer.
(function (n) {
  'use strict';

  const kMaxLength = n.kMaxLength;
  const customInspectSymbol = Symbol.for('nodejs.util.inspect.custom');
  const { isAnyArrayBuffer, isArrayBufferView, isUint8Array } = n.types;
  // The methods of Uint8Array that Buffer has with other rules.
  const uncurryThis = Function.prototype.bind.bind(Function.prototype.call);
  const typedArrayFill = uncurryThis(Uint8Array.prototype.fill);
  const typedArraySet = uncurryThis(Uint8Array.prototype.set);

  // The error classes and checks of lib/errors.js, made at the first use.
  let errorsRecord;
  function errors() {
    return errorsRecord ??= n.errors();
  }

  // The codes that only this file throws.
  let ownCodes;
  function codes() {
    if (ownCodes === undefined) {
      const { codes, makeNodeErrorWithCode } = errors();
      ownCodes = {
        __proto__: codes,
        ERR_BUFFER_OUT_OF_BOUNDS: makeNodeErrorWithCode(RangeError, 'ERR_BUFFER_OUT_OF_BOUNDS', (name) =>
          name ? `"${name}" is outside of buffer bounds` : 'Attempt to access memory outside buffer bounds'),
        ERR_UNKNOWN_ENCODING: makeNodeErrorWithCode(TypeError, 'ERR_UNKNOWN_ENCODING', (encoding) => {
          // (node: util.format with %s)
          const isObject = typeof encoding === 'object' && encoding !== null;
          const text = isObject ? n.inspect(encoding, { depth: 0, colors: false, compact: 3 }) : String(encoding);
          return `Unknown encoding: ${text}`;
        }),
      };
    }
    return ownCodes;
  }

  function invalidArgType(name, expected, actual) {
    return new (codes().ERR_INVALID_ARG_TYPE)(name, expected, actual);
  }

  function unknownEncoding(encoding) {
    return new (codes().ERR_UNKNOWN_ENCODING)(encoding);
  }

  const validateSize = (size) => errors().validateNumber(size, 'size', 0, kMaxLength);
  const validateOffset = (value, name, min = 0, max = kMaxLength) =>
    errors().validateInteger(value, name, min, max);

  // The ids of the encodings (`Enc` in node/buffer/codec.rs).
  const kUtf8 = 0;
  const kUtf16le = 1;
  const kLatin1 = 2;
  const kAscii = 3;
  const encodingIds = {
    '__proto__': null,
    'utf8': kUtf8,
    'utf-8': kUtf8,
    'ucs2': kUtf16le,
    'ucs-2': kUtf16le,
    'utf16le': kUtf16le,
    'utf-16le': kUtf16le,
    'latin1': kLatin1,
    'binary': kLatin1,
    'ascii': kAscii,
    'base64': 4,
    'base64url': 5,
    'hex': 6,
  };

  // node's getEncodingOps: undefined for an unknown name.
  function encodingId(encoding) {
    encoding += '';
    return encodingIds[encoding] ?? encodingIds[encoding.toLowerCase()];
  }

  // node's normalizeEncoding, as an id.
  function normalizeEncoding(encoding) {
    if (encoding == null || encoding === '') return kUtf8;
    return typeof encoding === 'string' ? encodingId(encoding) : undefined;
  }

  class FastBuffer extends Uint8Array {
    // Using an explicit constructor here is required to avoid relying on
    // `Array.prototype[Symbol.iterator]`, which can be mutated by users.
    constructor(bufferOrLength, byteOffset, length) {
      super(bufferOrLength, byteOffset, length);
    }
  }

  FastBuffer.prototype.constructor = Buffer;
  Buffer.prototype = FastBuffer.prototype;

  const constants = Object.defineProperties({}, {
    MAX_LENGTH: {
      __proto__: null,
      value: kMaxLength,
      writable: false,
      enumerable: true,
    },
    MAX_STRING_LENGTH: {
      __proto__: null,
      value: n.kStringMaxLength,
      writable: false,
      enumerable: true,
    },
  });

  Buffer.poolSize = 64 * 1024;

  let bufferWarningAlreadyEmitted = false;
  let nodeModulesCheckCounter = 0;
  const bufferWarning = 'Buffer() is deprecated due to security and usability ' +
                        'issues. Please use the Buffer.alloc(), ' +
                        'Buffer.allocUnsafe(), or Buffer.from() methods instead.';

  // True if the code that called Buffer() is in a node_modules folder.
  function isInsideNodeModules() {
    const { stack } = new Error();
    if (typeof stack !== 'string') return false;
    const caller = stack.split('\n').slice(1).find((line) => !line.includes('node:buffer'));
    return caller !== undefined && /[\\/]node_modules[\\/]/.test(caller);
  }

  function showFlaggedDeprecation() {
    if (bufferWarningAlreadyEmitted ||
        ++nodeModulesCheckCounter > 10000 ||
        isInsideNodeModules()) {
      return;
    }

    n.process().emitWarning(bufferWarning, 'DeprecationWarning', 'DEP0005');
    bufferWarningAlreadyEmitted = true;
  }

  function toInteger(n, defaultVal) {
    n = +n;
    if (!Number.isNaN(n) &&
        n >= Number.MIN_SAFE_INTEGER &&
        n <= Number.MAX_SAFE_INTEGER) {
      return ((n % 1) === 0 ? n : Math.floor(n));
    }
    return defaultVal;
  }

  function Buffer(arg, encodingOrOffset, length) {
    showFlaggedDeprecation();
    // Common case.
    if (typeof arg === 'number') {
      if (typeof encodingOrOffset === 'string') {
        throw invalidArgType('string', 'string', arg);
      }
      return Buffer.alloc(arg);
    }
    return Buffer.from(arg, encodingOrOffset, length);
  }

  Object.defineProperty(Buffer, Symbol.species, {
    __proto__: null,
    enumerable: false,
    configurable: true,
    get() { return FastBuffer; },
  });

  // The functions behind the fronts, by their names.
  const slow = {
    __proto__: null,

    from: function from(value, encodingOrOffset, length) {
      if (typeof value === 'string')
        return fromString(value, encodingOrOffset);

      if (typeof value === 'object' && value !== null) {
        if (isAnyArrayBuffer(value))
          return fromArrayBuffer(value, encodingOrOffset, length);

        const valueOf = value.valueOf && value.valueOf();
        if (valueOf != null &&
            valueOf !== value &&
            (typeof valueOf === 'string' || typeof valueOf === 'object')) {
          return from(valueOf, encodingOrOffset, length);
        }

        const b = fromObject(value);
        if (b)
          return b;

        if (typeof value[Symbol.toPrimitive] === 'function') {
          const primitive = value[Symbol.toPrimitive]('string');
          if (typeof primitive === 'string') {
            return fromString(primitive, encodingOrOffset);
          }
        }
      }

      throw invalidArgType(
        'first argument',
        ['string', 'Buffer', 'ArrayBuffer', 'Array', 'Array-like Object'],
        value,
      );
    },

    byteLength: function byteLength(string, encoding) {
      if (typeof string !== 'string') {
        if (isArrayBufferView(string) || isAnyArrayBuffer(string)) {
          return string.byteLength;
        }

        throw invalidArgType(
          'string', ['string', 'Buffer', 'ArrayBuffer'], string,
        );
      }

      if (string.length === 0)
        return 0;

      return n.byteLength(string, (encoding ? encodingId(encoding) : undefined) ?? kUtf8);
    },

    concat: function concat(list, length) {
      if (!Array.isArray(list)) {
        throw invalidArgType('list', 'Array', list);
      }

      if (list.length === 0)
        return new FastBuffer();

      if (length === undefined) {
        length = 0;
        for (let i = 0; i < list.length; i++) {
          const buf = list[i];
          if (!isUint8Array(buf)) {
            throw invalidArgType(
              `list[${i}]`, ['Buffer', 'Uint8Array'], buf);
          }
          length += buf.byteLength;
        }

        const buffer = allocate(length);
        let pos = 0;
        for (let i = 0; i < list.length; i++) {
          const buf = list[i];
          const bufLength = buf.byteLength;
          typedArraySet(buffer, buf, pos);
          pos += bufLength;
        }

        if (pos < length) {
          n.fill(buffer, 0, pos, length, kUtf8);
        }
        return buffer;
      }

      validateOffset(length, 'length');
      for (let i = 0; i < list.length; i++) {
        if (!isUint8Array(list[i])) {
          throw invalidArgType(
            `list[${i}]`, ['Buffer', 'Uint8Array'], list[i]);
        }
      }

      const buffer = allocate(length);
      let pos = 0;
      for (let i = 0; i < list.length; i++) {
        const buf = list[i];
        const bufLength = buf.byteLength;
        if (pos + bufLength > length) {
          n.copy(buf, buffer, pos, 0, length - pos);
          pos = length;
          break;
        }
        typedArraySet(buffer, buf, pos);
        pos += bufLength;
      }

      // Note: `length` is always equal to `buffer.length` at this point
      if (pos < length) {
        // Zero-fill the remaining bytes if the specified `length` was more than
        // the actual total length, i.e. if we have some remaining allocated bytes
        // there were not initialized.
        n.fill(buffer, 0, pos, length, kUtf8);
      }

      return buffer;
    },

    // No need to verify that "buf.length <= MAX_UINT32" since it's a read-only
    // property of a typed array.
    // This behaves neither like String nor Uint8Array in that we set start/end
    // to their upper/lower bounds if the value passed is out of range.
    toString: function toString(encoding, start, end) {
      if (arguments.length === 0) {
        return n.slice(this, kUtf8, 0, this.length);
      }

      const bufferLength = this.length;

      if (start <= 0)
        start = 0;
      else if (start >= bufferLength)
        return '';
      else
        start = Math.trunc(start) || 0;

      if (end === undefined || end > bufferLength)
        end = bufferLength;
      else
        end = Math.trunc(end) || 0;

      if (end <= start)
        return '';

      if (encoding === undefined)
        return n.slice(this, kUtf8, start, end);

      const id = encodingId(encoding);
      if (id === undefined)
        throw unknownEncoding(encoding);

      return n.slice(this, id, start, end);
    },

    write: function write(string, offset, length, encoding) {
      const bufferLength = this.length;
      // Buffer#write(string);
      if (offset === undefined) {
        return n.write(this, string, kUtf8, 0, bufferLength);
      }
      // Buffer#write(string, encoding)
      if (length === undefined && typeof offset === 'string') {
        encoding = offset;
        length = bufferLength;
        offset = 0;

      // Buffer#write(string, offset[, length][, encoding])
      } else {
        validateOffset(offset, 'offset', 0, bufferLength);

        const remaining = bufferLength - offset;

        if (length === undefined) {
          length = remaining;
        } else if (typeof length === 'string') {
          encoding = length;
          length = remaining;
        } else {
          validateOffset(length, 'length', 0, bufferLength);
          if (length > remaining)
            length = remaining;
        }
      }

      const id = encoding ? encodingId(encoding) : kUtf8;
      if (id === undefined)
        throw unknownEncoding(encoding);
      return n.write(this, string, id, offset, length);
    },

    copy: function copy(target, targetStart, sourceStart, sourceEnd) {
      const source = this;
      if (!isArrayBufferView(source))
        throw invalidArgType('source', ['Buffer', 'Uint8Array'], source);
      if (!isArrayBufferView(target))
        throw invalidArgType('target', ['Buffer', 'Uint8Array'], target);

      if (targetStart === undefined) {
        targetStart = 0;
      } else {
        targetStart = Number.isInteger(targetStart) ? targetStart : toInteger(targetStart, 0);
        if (targetStart < 0)
          throw new (codes().ERR_OUT_OF_RANGE)('targetStart', '>= 0', targetStart);
      }

      if (sourceStart === undefined) {
        sourceStart = 0;
      } else {
        sourceStart = Number.isInteger(sourceStart) ? sourceStart : toInteger(sourceStart, 0);
        if (sourceStart < 0 || sourceStart > source.byteLength)
          throw new (codes().ERR_OUT_OF_RANGE)('sourceStart', `>= 0 && <= ${source.byteLength}`, sourceStart);
      }

      if (sourceEnd === undefined) {
        sourceEnd = source.byteLength;
      } else {
        sourceEnd = Number.isInteger(sourceEnd) ? sourceEnd : toInteger(sourceEnd, 0);
        if (sourceEnd < 0)
          throw new (codes().ERR_OUT_OF_RANGE)('sourceEnd', '>= 0', sourceEnd);
      }

      if (targetStart >= target.byteLength || sourceStart >= sourceEnd)
        return 0;

      // (n.copy cuts the count to the bytes of both views)
      return n.copy(source, target, targetStart, sourceStart, sourceEnd - sourceStart);
    },

    subarray: function subarray(start, end) {
      const srcLength = this.length;
      start = adjustOffset(start, srcLength);
      end = end !== undefined ? adjustOffset(end, srcLength) : srcLength;
      const newLength = end > start ? end - start : 0;
      return new FastBuffer(this.buffer, this.byteOffset + start, newLength);
    },
  };

  const fronts = n.fronts(Buffer, Buffer.prototype, slow);
  // node's allocate(size): in the pool if the size is small.
  const { allocate } = fronts;

  Buffer.from = fronts.from;

  // Identical to the built-in %TypedArray%.of(), but avoids using the deprecated
  // Buffer() constructor. Must use arrow function syntax to avoid automatically
  // adding a `prototype` property and making the function a constructor.
  //
  // Refs: https://tc39.github.io/ecma262/#sec-%typedarray%.of
  // Refs: https://esdiscuss.org/topic/isconstructor#content-11
  const of = (...items) => {
    const len = items.length;
    const newObj = new FastBuffer(len); // In heap for small sizes
    for (let k = 0; k < len; k++)
      newObj[k] = items[k];
    return newObj;
  };
  Buffer.of = of;

  Object.setPrototypeOf(Buffer, Uint8Array);

  Buffer.alloc = function alloc(size, fill, encoding) {
    validateSize(size);
    if (fill !== undefined && fill !== 0 && size > 0) {
      const buf = new FastBuffer(size);
      return _fill(buf, fill, 0, buf.length, encoding);
    }
    return new FastBuffer(size);
  };

  Buffer.allocUnsafe = function allocUnsafe(size) {
    validateSize(size);
    return allocate(size);
  };

  Buffer.allocUnsafeSlow = function allocUnsafeSlow(size) {
    validateSize(size);
    return new FastBuffer(size);
  };

  function fromString(string, encoding) {
    let id;
    if (!encoding || encoding === 'utf8' || typeof encoding !== 'string') {
      id = kUtf8;
    } else {
      id = encodingId(encoding);
      if (id === undefined)
        throw unknownEncoding(encoding);
    }
    return fronts.fromString(string, id);
  }

  function fromArrayBuffer(obj, byteOffset, length) {
    // Convert byteOffset to integer
    if (byteOffset === undefined) {
      byteOffset = 0;
    } else {
      byteOffset = +byteOffset;
      if (Number.isNaN(byteOffset))
        byteOffset = 0;
    }

    const maxLength = obj.byteLength - byteOffset;

    if (maxLength < 0)
      throw new (codes().ERR_BUFFER_OUT_OF_BOUNDS)('offset');

    if (length !== undefined) {
      // Convert length to non-negative integer.
      length = +length;
      if (length > 0) {
        if (length > maxLength)
          throw new (codes().ERR_BUFFER_OUT_OF_BOUNDS)('length');
      } else {
        length = 0;
      }
    }

    return new FastBuffer(obj, byteOffset, length);
  }

  function fromArrayLike(obj) {
    const { length } = obj;
    if (length <= 0)
      return new FastBuffer();
    if (length < (Buffer.poolSize >>> 1)) {
      const b = allocate(length);
      typedArraySet(b, obj, 0);
      return b;
    }
    return new FastBuffer(obj);
  }

  function fromObject(obj) {
    if (obj.length !== undefined || isAnyArrayBuffer(obj.buffer)) {
      if (typeof obj.length !== 'number') {
        return new FastBuffer();
      }
      return fromArrayLike(obj);
    }

    if (obj.type === 'Buffer' && Array.isArray(obj.data)) {
      return fromArrayLike(obj.data);
    }
  }

  // Static methods

  Buffer.isBuffer = function isBuffer(b) {
    return b instanceof Buffer;
  };

  Buffer.compare = function compare(buf1, buf2) {
    if (!isUint8Array(buf1)) {
      throw invalidArgType('buf1', ['Buffer', 'Uint8Array'], buf1);
    }

    if (!isUint8Array(buf2)) {
      throw invalidArgType('buf2', ['Buffer', 'Uint8Array'], buf2);
    }

    if (buf1 === buf2) {
      return 0;
    }

    return n.compare(buf1, 0, Infinity, buf2, 0, Infinity);
  };

  Buffer.isEncoding = function isEncoding(encoding) {
    return typeof encoding === 'string' && encoding.length !== 0 &&
           normalizeEncoding(encoding) !== undefined;
  };

  Buffer.concat = fronts.concat;
  Buffer.byteLength = fronts.byteLength;

  // For backwards compatibility.
  Object.defineProperty(Buffer.prototype, 'parent', {
    __proto__: null,
    enumerable: true,
    get() {
      if (!(this instanceof Buffer))
        return undefined;
      return this.buffer;
    },
  });
  Object.defineProperty(Buffer.prototype, 'offset', {
    __proto__: null,
    enumerable: true,
    get() {
      if (!(this instanceof Buffer))
        return undefined;
      return this.byteOffset;
    },
  });

  Buffer.prototype.copy = fronts.copy;
  Buffer.prototype.toString = fronts.toString;

  Buffer.prototype.equals = function equals(otherBuffer) {
    if (!isUint8Array(otherBuffer)) {
      throw invalidArgType(
        'otherBuffer', ['Buffer', 'Uint8Array'], otherBuffer);
    }

    if (this === otherBuffer)
      return true;
    const len = this.byteLength;
    if (len !== otherBuffer.byteLength)
      return false;

    return len === 0 || n.compare(this, 0, Infinity, otherBuffer, 0, Infinity) === 0;
  };

  // The own keys of a view that are not its indices. A key array of a very long view needs more
  // memory than the view, so its own properties are not looked for (a gap to node).
  const kMaxKeysLength = 1 << 20;
  function getOwnNonIndexProperties(view, showHidden) {
    if (view.length > kMaxKeysLength) return [];
    const keys = Reflect.ownKeys(view).slice(view.length);
    return showHidden ? keys : keys.filter((key) => Object.prototype.propertyIsEnumerable.call(view, key));
  }

  let INSPECT_MAX_BYTES = 50;
  // Override how buffers are presented by util.inspect().
  Buffer.prototype[customInspectSymbol] = function inspect(recurseTimes, ctx) {
    const max = INSPECT_MAX_BYTES;
    const actualMax = Math.min(max, this.length);
    const remaining = this.length - max;
    let str = n.slice(this, 6, 0, actualMax).replace(/(.{2})/g, '$1 ').trim();
    if (remaining > 0)
      str += ` ... ${remaining} more byte${remaining > 1 ? 's' : ''}`;
    // Inspect special properties as well, if possible.
    if (ctx) {
      let extras = false;
      const obj = { __proto__: null };
      getOwnNonIndexProperties(this, ctx.showHidden).forEach((key) => {
        extras = true;
        obj[key] = this[key];
      });
      if (extras) {
        if (this.length !== 0)
          str += ', ';
        // '[Object: null prototype] {'.length === 26
        // This is guarded with a test.
        str += n.inspect(obj, {
          ...ctx,
          breakLength: Infinity,
          compact: true,
        }).slice(27, -2);
      }
    }
    let constructorName = 'Buffer';
    try {
      const { constructor } = this;
      if (typeof constructor === 'function' && Object.prototype.hasOwnProperty.call(constructor, 'name')) {
        constructorName = constructor.name;
      }
    } catch { /* Ignore error and use default name */ }
    return `<${constructorName} ${str}>`;
  };
  Buffer.prototype.inspect = Buffer.prototype[customInspectSymbol];

  Buffer.prototype.compare = function compare(target,
                                              targetStart,
                                              targetEnd,
                                              sourceStart,
                                              sourceEnd) {
    if (!isUint8Array(target)) {
      throw invalidArgType('target', ['Buffer', 'Uint8Array'], target);
    }
    if (arguments.length === 1)
      return n.compare(this, 0, Infinity, target, 0, Infinity);

    if (targetStart === undefined)
      targetStart = 0;
    else
      validateOffset(targetStart, 'targetStart');

    if (targetEnd === undefined)
      targetEnd = target.length;
    else
      validateOffset(targetEnd, 'targetEnd', 0, target.length);

    if (sourceStart === undefined)
      sourceStart = 0;
    else
      validateOffset(sourceStart, 'sourceStart');

    if (sourceEnd === undefined)
      sourceEnd = this.length;
    else
      validateOffset(sourceEnd, 'sourceEnd', 0, this.length);

    if (sourceStart >= sourceEnd)
      return (targetStart >= targetEnd ? 0 : -1);
    if (targetStart >= targetEnd)
      return 1;

    return n.compare(this, sourceStart, sourceEnd, target, targetStart, targetEnd);
  };

  // Finds either the first index of `val` in `buffer` at offset >= `byteOffset`,
  // OR the last index of `val` in `buffer` at offset <= `byteOffset`.
  //
  // Arguments:
  // - buffer - a Buffer to search
  // - val - a string, Buffer, or number
  // - byteOffset - an index into `buffer`; will be clamped to an int32
  // - end - absolute exclusive end of the search range
  // - encoding - an optional encoding, relevant if val is a string
  // - dir - true for indexOf, false for lastIndexOf
  function bidirectionalIndexOf(buffer, val, byteOffset, end, encoding, dir) {
    if (!isArrayBufferView(buffer)) {
      throw invalidArgType('buffer', ['Buffer', 'TypedArray', 'DataView'], buffer);
    }

    if (typeof byteOffset === 'string') {
      encoding = byteOffset;
      byteOffset = undefined;
    } else if (byteOffset > 0x7fffffff) {
      byteOffset = 0x7fffffff;
    } else if (byteOffset < -0x80000000) {
      byteOffset = -0x80000000;
    }
    // Coerce to Number. Values like null and [] become 0.
    byteOffset = +byteOffset;
    // If the offset is undefined, "foo", {}, coerces to NaN, search whole buffer.
    if (Number.isNaN(byteOffset)) {
      byteOffset = dir ? 0 : (buffer.length || buffer.byteLength);
    }

    if (typeof val === 'number')
      return n.indexOf(buffer, val >>> 0, byteOffset, kUtf8, dir, end);

    const id = encoding === undefined ? kUtf8 : encodingId(encoding);

    if (typeof val === 'string') {
      if (id === undefined)
        throw unknownEncoding(encoding);
      return n.indexOf(buffer, val, byteOffset, id, dir, end);
    }

    if (isUint8Array(val)) {
      return n.indexOf(buffer, val, byteOffset, id ?? kUtf8, dir, end);
    }

    throw invalidArgType(
      'value', ['number', 'string', 'Buffer', 'Uint8Array'], val,
    );
  }

  Buffer.prototype.indexOf = function indexOf(val, offset, end, encoding) {
    if (typeof end === 'string') {
      encoding = end;
      end = this.length;
    } else if (end === undefined) {
      end = this.length;
    }
    return bidirectionalIndexOf(this, val, offset, end, encoding, true);
  };

  Buffer.prototype.lastIndexOf = function lastIndexOf(val, offset, end, encoding) {
    if (typeof end === 'string') {
      encoding = end;
      end = this.length;
    } else if (end === undefined) {
      end = this.length;
    }
    return bidirectionalIndexOf(this, val, offset, end, encoding, false);
  };

  Buffer.prototype.includes = function includes(val, offset, end, encoding) {
    if (typeof end === 'string') {
      encoding = end;
      end = this.length;
    } else if (end === undefined) {
      end = this.length;
    }
    return bidirectionalIndexOf(this, val, offset, end, encoding, true) !== -1;
  };

  // Usage:
  //    buffer.fill(number[, offset[, end]])
  //    buffer.fill(buffer[, offset[, end]])
  //    buffer.fill(string[, offset[, end]][, encoding])
  Buffer.prototype.fill = function fill(value, offset, end, encoding) {
    return _fill(this, value, offset, end, encoding);
  };

  function _fill(buf, value, offset, end, encoding) {
    let id = kUtf8;
    if (typeof value === 'string') {
      if (offset === undefined || typeof offset === 'string') {
        encoding = offset;
        offset = 0;
        end = buf.length;
      } else if (typeof end === 'string') {
        encoding = end;
        end = buf.length;
      }

      id = normalizeEncoding(encoding);
      if (id === undefined) {
        errors().validateString(encoding, 'encoding');
        throw unknownEncoding(encoding);
      }

      if (value.length === 0) {
        // If value === '' default to zero.
        value = 0;
      } else if (value.length === 1) {
        // Fast path: If `value` fits into a single byte, use that numeric value.
        // ASCII shares this branch with utf8 since code < 128 covers the full
        // ASCII range; anything outside falls through to n.fill.
        if (id === kUtf8 || id === kAscii) {
          const code = value.charCodeAt(0);
          if (code < 128) {
            value = code;
          }
        } else if (id === kLatin1) {
          value = value.charCodeAt(0);
        }
      }
    }

    if (offset === undefined) {
      offset = 0;
      end = buf.length;
    } else {
      validateOffset(offset, 'offset');
      // Invalid ranges are not set to a default, so can range check early.
      if (end === undefined) {
        end = buf.length;
      } else {
        validateOffset(end, 'end', 0, buf.length);
      }
      if (offset >= end)
        return buf;
    }

    if (typeof value === 'number') {
      // OOB check
      const byteLen = buf.byteLength;
      const fillLength = end - offset;
      if (offset > end || fillLength + offset > byteLen)
        throw new (codes().ERR_BUFFER_OUT_OF_BOUNDS)();

      // (ToUint8 of the value; the fill of the bytes is in Rust, a run at a time. An empty range
      // stays with the function of TypedArray, which throws for a detached buffer)
      if (offset < end && isUint8Array(buf))
        n.fill(buf, value & 255, offset, end, id);
      else
        typedArrayFill(buf, value, offset, end);
    } else {
      // (node's binding reads any value but a string and a view as a Uint32)
      const unit = typeof value === 'string' || isArrayBufferView(value) ? value : (value >>> 0) & 255;
      const res = n.fill(buf, unit, offset, end, id);
      if (res < 0) {
        if (res === -1)
          throw new (codes().ERR_INVALID_ARG_VALUE)('value', value);
        throw new (codes().ERR_BUFFER_OUT_OF_BOUNDS)();
      }
    }

    return buf;
  }

  Buffer.prototype.write = fronts.write;

  Buffer.prototype.toJSON = function toJSON() {
    const bufferLength = this.length;
    if (bufferLength > 0) {
      const data = new Array(bufferLength);
      for (let i = 0; i < bufferLength; ++i)
        data[i] = this[i];
      return { type: 'Buffer', data };
    }
    return { type: 'Buffer', data: [] };
  };

  function adjustOffset(offset, length) {
    // Use Math.trunc() to convert offset to an integer value that can be larger
    // than an Int32. Hence, don't use offset | 0 or similar techniques.
    offset = Math.trunc(offset);
    if (offset === 0) {
      return 0;
    }
    if (offset < 0) {
      offset += length;
      return offset > 0 ? offset : 0;
    }
    if (offset < length) {
      return offset;
    }
    return Number.isNaN(offset) ? 0 : length;
  }

  Buffer.prototype.subarray = fronts.subarray;

  Buffer.prototype.slice = function slice(start, end) {
    return this.subarray(start, end);
  };

  Buffer.prototype.toLocaleString = Buffer.prototype.toString;

  const exports = {
    Buffer,
    kMaxLength,
    kStringMaxLength: n.kStringMaxLength,
  };
  Object.defineProperties(exports, {
    constants: {
      __proto__: null,
      configurable: false,
      enumerable: true,
      value: constants,
    },
    INSPECT_MAX_BYTES: {
      __proto__: null,
      configurable: true,
      enumerable: true,
      get() { return INSPECT_MAX_BYTES; },
      set(val) {
        errors().validateNumber(val, 'INSPECT_MAX_BYTES', 0);
        INSPECT_MAX_BYTES = val;
      },
    },
  });
  return exports;
})
