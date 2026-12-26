// Ported for ep9 from Node.js lib/internal/crypto/hash.js (Hash, hash), lib/internal/crypto/random.js,
// lib/internal/crypto/webcrypto.js (the class Crypto) and lib/crypto.js.
// Read from the sources in the node v24.22.1 binary (the e2e reference node). MIT
// (THIRD-PARTY-LICENSE, "Node.js"):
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
// ep9 changes: no primordials and no internal modules. The hash functions are md5, sha1, sha224, sha256,
// sha384 and sha512: another one of node's throws an error that says so. A Hash becomes a Transform at the
// first use of a name of a stream (node: LazyTransform makes its state then; here node:stream opens only
// then, too). It keeps the strings of update() and gives them to the hash function in one call; above 1 MiB,
// and at 1,024 pieces, it folds them into a state (many small pieces hold much more memory than their
// bytes). A view goes into the state at once: its owner can write into it before digest(). The random bytes
// of randomInt and randomUUID come from a store in Rust. An asynchronous form does its work in the call and
// answers in a later turn of the event loop. Each function and class of node's module that is not here
// throws an error with its name when it is called.
//
// The completion value is a function (n) -> the exports of node:crypto; the global `crypto` is their
// `webcrypto`. The global classes Crypto, CryptoKey and SubtleCrypto of node are not here.
(function (n) {
  'use strict';

  const { Buffer } = n.load('node:buffer');
  const errors = n.errors();
  const {
    codes: { ERR_INVALID_ARG_TYPE, ERR_INVALID_ARG_VALUE, ERR_INVALID_THIS, ERR_OUT_OF_RANGE },
    codedTypeError,
    makeNodeErrorWithCode,
    validateFunction,
    validateNumber,
    validateObject,
    validateString,
  } = errors;
  const { isAnyArrayBuffer, isFloat16Array, isFloat32Array, isFloat64Array, isTypedArray } = n.types;
  const isArrayBufferView = ArrayBuffer.isView;
  const ERR_CRYPTO_HASH_UPDATE_FAILED =
    makeNodeErrorWithCode(Error, 'ERR_CRYPTO_HASH_UPDATE_FAILED', () => 'Hash update failed');
  const ERR_CRYPTO_HASH_FINALIZED =
    makeNodeErrorWithCode(Error, 'ERR_CRYPTO_HASH_FINALIZED', () => 'Digest already called');
  const ERR_ILLEGAL_CONSTRUCTOR =
    makeNodeErrorWithCode(TypeError, 'ERR_ILLEGAL_CONSTRUCTOR', () => 'Illegal constructor');

  function notBuilt(what) {
    const e = new Error(`ep9_rt has no body for ${what} yet`);
    e.code = 'ERR_METHOD_NOT_IMPLEMENTED';
    return e;
  }

  function validateBoolean(value, name) {
    if (typeof value !== 'boolean')
      throw new ERR_INVALID_ARG_TYPE(name, 'boolean', value);
  }

  // ---- lib/internal/crypto/hash.js ----

  // OpenSSL's names of the functions, and the length of a digest. The place in the list is the number of
  // the function in crypto/digest.rs.
  const kNames = [
    [16, 'RSA-MD5 md5 md5WithRSAEncryption ssl3-md5'],
    [20, 'RSA-SHA1 RSA-SHA1-2 sha-1 sha1 sha1WithRSAEncryption ssl3-sha1'],
    [32, 'RSA-SHA256 sha-256 sha2-256 sha256 sha256WithRSAEncryption'],
    [28, 'RSA-SHA224 sha-224 sha2-224 sha224 sha224WithRSAEncryption'],
    [64, 'RSA-SHA512 sha-512 sha2-512 sha512 sha512WithRSAEncryption'],
    [48, 'RSA-SHA384 sha-384 sha2-384 sha384 sha384WithRSAEncryption'],
  ];
  const names = new Map();
  kNames.forEach(([size, list], id) => {
    for (const name of list.split(' ')) names.set(name.toLowerCase(), { id, size });
  });
  // The other functions that node has: ep9 says so.
  const others = /^(rsa-)?(sha|blake2|keccak|shake|ripemd|rmd160|sm3|md5-sha1|id-rsassa)/;

  function getHashes() {
    return kNames.flatMap(([, list]) => list.split(' ')).sort();
  }

  // The entry of the function `algorithm`, or undefined.
  function lookup(algorithm) {
    const found = names.get(algorithm);
    if (found !== undefined) return found;
    const name = algorithm.toLowerCase();
    if (!names.has(name) && others.test(name)) throw notBuilt(`the hash function ${algorithm}`);
    return names.get(name);
  }

  const kFold = 1024 * 1024;
  const kFoldCount = 1024;
  const kAlgorithm = Symbol('kAlgorithm');
  const kChunks = Symbol('kChunks');
  const kSize = Symbol('kSize');
  const kSum = Symbol('kSum');
  const kFinalized = Symbol('kFinalized');
  const kFlushed = Symbol('kFlushed');

  function validateUint32(value, name) {
    if (typeof value !== 'number') {
      throw new ERR_INVALID_ARG_TYPE(name, 'number', value);
    }
    if (!Number.isInteger(value)) {
      throw new ERR_OUT_OF_RANGE(name, 'an integer', value);
    }
    if (value < 0 || value > 4_294_967_295) {
      throw new ERR_OUT_OF_RANGE(name, '>= 0 && <= 4294967295', value);
    }
  }

  function Hash(algorithm, options) {
    if (!new.target)
      return new Hash(algorithm, options);
    this._options = options;
    const from = algorithm instanceof Hash ? algorithm : undefined;
    if (from === undefined) validateString(algorithm, 'algorithm');
    const xofLen = typeof options === 'object' && options !== null ? options.outputLength : undefined;
    if (xofLen !== undefined) validateUint32(xofLen, 'options.outputLength');
    if (from !== undefined) {
      this[kAlgorithm] = from[kAlgorithm];
      this[kChunks] = from[kChunks].slice();
      this[kSize] = from[kSize];
      this[kSum] = from[kSum] && Buffer.from(from[kSum]);
    } else {
      const found = lookup(algorithm);
      if (found === undefined || options?.functionName !== undefined || options?.customization !== undefined) {
        throw new Error('Digest method not supported');
      }
      this[kAlgorithm] = found;
      this[kChunks] = [];
      this[kSize] = 0;
      this[kSum] = undefined;
    }
    if (xofLen !== undefined && xofLen !== this[kAlgorithm].size) {
      const err = new Error('error:030000B2:digital envelope routines::not XOF or invalid length');
      err.library = 'digital envelope routines';
      err.reason = 'not XOF or invalid length';
      err.code = 'ERR_OSSL_EVP_NOT_XOF_OR_INVALID_LENGTH';
      throw err;
    }
    this[kFinalized] = false;
    this[kFlushed] = false;
  }

  Hash.prototype.copy = function copy(options) {
    if (this[kFinalized])
      throw new ERR_CRYPTO_HASH_FINALIZED();

    return new Hash(this, options);
  };

  // The state after the pieces that `hash` kept, and after the view `last`.
  function fold(hash, last) {
    const pieces = hash[kSize] === 0 ? undefined : hash[kChunks];
    hash[kSum] = n.fold(hash[kAlgorithm].id, hash[kSum], pieces, last);
    if (pieces !== undefined) {
      hash[kChunks] = [];
      hash[kSize] = 0;
    }
  }

  Hash.prototype.update = function update(data, encoding) {
    if (this[kFinalized])
      throw new ERR_CRYPTO_HASH_FINALIZED();
    if (this[kFlushed])
      throw new ERR_CRYPTO_HASH_UPDATE_FAILED();
    return add(this, data, encoding);
  };

  function add(hash, data, encoding) {
    let piece = data;
    let size;
    if (typeof data === 'string') {
      if (encoding !== undefined && encoding !== 'utf8') {
        // node:internal/validators validateEncoding
        if (data.length % 2 !== 0 && typeof encoding === 'string' && encoding.toLowerCase() === 'hex') {
          throw new ERR_INVALID_ARG_VALUE('encoding', encoding, `is invalid for data of length ${data.length}`);
        }
        if (Buffer.isEncoding(encoding)) piece = Buffer.from(data, encoding);
      }
      // (a string stays as it is: the hash function takes its UTF-8 bytes)
      size = piece.length;
    } else if (isArrayBufferView(data)) {
      // (a detached view has 0 bytes)
      if (data.byteLength !== 0) fold(hash, data);
      return hash;
    } else {
      throw new ERR_INVALID_ARG_TYPE('data', ['string', 'Buffer', 'TypedArray', 'DataView'], data);
    }
    if (size === 0) return hash;
    const count = hash[kChunks].push(piece);
    hash[kSize] += size;
    if (hash[kSize] > kFold || count === kFoldCount) fold(hash);
    return hash;
  }

  // The digest so far; the state stays.
  function sumOf(hash, hex) {
    const pieces = hash[kSize] === 0 ? undefined : hash[kChunks];
    return n.digest(hash[kAlgorithm].id, hash[kSum], pieces, hex);
  }

  Hash.prototype.digest = function digest(outputEncoding) {
    if (this[kFinalized])
      throw new ERR_CRYPTO_HASH_FINALIZED();

    // Explicit conversion of truthy values for backward compatibility.
    const encoding = outputEncoding && `${outputEncoding}`;
    const hex = encoding === 'hex';
    const sum = sumOf(this, hex);
    this[kFinalized] = true;
    return !hex && Buffer.isEncoding(encoding) ? sum.toString(encoding) : sum;
  };

  Hash.prototype._transform = function _transform(chunk, encoding, callback) {
    // (node: a sum whose digest was read takes no more bytes)
    if (this[kFinalized] || this[kFlushed]) return callback(new ERR_CRYPTO_HASH_UPDATE_FAILED());
    add(this, chunk, encoding);
    callback();
  };

  Hash.prototype._flush = function _flush(callback) {
    this[kFlushed] = true;
    this.push(sumOf(this, false));
    callback();
  };

  // ---- lib/internal/streams/lazy_transform.js ----

  function openStream() {
    const { Transform } = n.load('node:stream');
    const state = (name) => ({
      get() {
        Transform.call(this, this._options);
        this._writableState.decodeStrings = false;
        return this[name];
      },
      set(value) {
        Object.defineProperty(this, name, { value, enumerable: true, configurable: true, writable: true });
      },
      configurable: true,
      enumerable: true,
    });
    Object.defineProperties(Hash.prototype, {
      _readableState: state('_readableState'),
      _writableState: state('_writableState'),
    });
    Object.setPrototypeOf(Hash.prototype, Transform.prototype);
    Object.setPrototypeOf(Hash, Transform);
  }

  // The names with which the use of a stream starts; the first one opens it, and then all are there.
  const closed = {};
  for (const name of ['_readableState', '_writableState', 'on', 'once', 'addListener', 'prependListener', 'emit',
    'pipe', 'read', 'resume', 'pause', 'setEncoding', 'write', 'end', 'cork', 'setDefaultEncoding', 'destroy',
    'destroyed', 'readable', 'writable', Symbol.asyncIterator]) {
    Object.defineProperty(closed, name, {
      get() {
        if (Object.getPrototypeOf(Hash.prototype) === closed) openStream();
        return Reflect.get(Hash.prototype, name, this);
      },
      set(value) {
        if (Object.getPrototypeOf(Hash.prototype) === closed) openStream();
        Reflect.set(Hash.prototype, name, value, this);
      },
      configurable: true,
    });
  }
  Object.setPrototypeOf(Hash.prototype, closed);

  // (node: these helpers are there because a constructor that calls itself with `new` is not inlined)
  function createHash(algorithm, options) {
    return new Hash(algorithm, options);
  }

  function hash(algorithm, input, options) {
    validateString(algorithm, 'algorithm');
    if (typeof input !== 'string' && !isArrayBufferView(input)) {
      throw new ERR_INVALID_ARG_TYPE('input', ['Buffer', 'TypedArray', 'DataView', 'string'], input);
    }
    let outputEncoding;
    let outputLength;
    let special = false;

    if (typeof options === 'string') {
      outputEncoding = options;
    } else if (options !== undefined) {
      validateObject(options, 'options');
      outputLength = options.outputLength;
      outputEncoding = options.outputEncoding;
      special = options.functionName !== undefined || options.customization !== undefined;
    }

    outputEncoding ??= 'hex';

    // Fast case: if it's 'hex', we don't need to validate it further.
    if (outputEncoding !== 'hex') {
      validateString(outputEncoding, 'outputEncoding');
      // If the encoding is invalid, normalizeEncoding() returns undefined.
      if (outputEncoding.toLowerCase() === 'buffer') {
        outputEncoding = 'buffer';
      } else if (outputEncoding !== '' && !Buffer.isEncoding(outputEncoding)) {
        throw new ERR_INVALID_ARG_VALUE('outputEncoding', outputEncoding);
      }
    }

    if (outputLength !== undefined) validateUint32(outputLength, 'outputLength');

    const found = lookup(algorithm);
    if (found === undefined || special) {
      throw new Error(`Digest method ${algorithm} is not supported`);
    }
    if (outputLength !== undefined && outputLength !== found.size) {
      throw new Error(`Output length ${outputLength} is invalid for ${algorithm}, which does not support XOF`);
    }
    const hex = outputEncoding === 'hex';
    const sum = n.digest(found.id, undefined, [input], hex);
    return hex || outputEncoding === 'buffer' ? sum : sum.toString(outputEncoding || 'utf8');
  }

  // ---- lib/internal/crypto/random.js ----

  const kMaxInt32 = 2 ** 31 - 1;
  const kMaxPossibleLength = kMaxInt32;

  function assertOffset(offset, elementSize, length) {
    validateNumber(offset, 'offset');
    offset *= elementSize;

    const maxLength = Math.min(length, kMaxPossibleLength);
    if (Number.isNaN(offset) || offset > maxLength || offset < 0) {
      throw new ERR_OUT_OF_RANGE('offset', `>= 0 && <= ${maxLength}`, offset);
    }

    return offset >>> 0;  // Convert to uint32.
  }

  function assertSize(size, elementSize, offset, length) {
    validateNumber(size, 'size');
    size *= elementSize;

    if (Number.isNaN(size) || size > kMaxPossibleLength || size < 0) {
      throw new ERR_OUT_OF_RANGE('size',
                                 `>= 0 && <= ${kMaxPossibleLength}`, size);
    }

    if (size + offset > length) {
      throw new ERR_OUT_OF_RANGE('size + offset', `<= ${length}`, size + offset);
    }

    return size >>> 0;  // Convert to uint32.
  }

  // The answer of an asynchronous form: `callback(...args)` in a later turn of the event loop.
  function later(callback, ...args) {
    n.load('node:timers').setImmediate(callback, ...args);
  }

  function randomBytes(size, callback) {
    size = assertSize(size, 1, 0, Infinity);
    if (callback !== undefined) {
      validateFunction(callback, 'callback');
    }

    // (node: a Buffer with an ArrayBuffer of its own)
    const buf = Buffer.from(new ArrayBuffer(size));
    if (size !== 0) n.fill(buf, 0, size);
    if (callback === undefined) return buf;
    if (size === 0) {
      callback(null, buf);
      return;
    }
    later(callback, null, buf);
  }

  function validateBuf(buf) {
    if (!isAnyArrayBuffer(buf) && !isArrayBufferView(buf)) {
      throw new ERR_INVALID_ARG_TYPE(
        'buf',
        ['ArrayBuffer', 'ArrayBufferView'],
        buf);
    }
  }

  function randomFillSync(buf, offset = 0, size) {
    validateBuf(buf);

    const elementSize = buf.BYTES_PER_ELEMENT || 1;

    offset = assertOffset(offset, elementSize, buf.byteLength);

    if (size === undefined) {
      size = buf.byteLength - offset;
    } else {
      size = assertSize(size, elementSize, offset, buf.byteLength);
    }

    if (size !== 0) n.fill(buf, offset, size);
    return buf;
  }

  function randomFill(buf, offset, size, callback) {
    validateBuf(buf);

    const elementSize = buf.BYTES_PER_ELEMENT || 1;

    if (typeof offset === 'function') {
      callback = offset;
      offset = 0;
      // Size is a length here, assertSize() call turns it into a number of bytes
      size = buf.length;
    } else if (typeof size === 'function') {
      callback = size;
      size = (buf.length ?? buf.byteLength) - offset;
    } else {
      validateFunction(callback, 'callback');
    }

    offset = assertOffset(offset, elementSize, buf.byteLength);

    if (size === undefined) {
      size = buf.byteLength - offset;
    } else {
      size = assertSize(size, elementSize, offset, buf.byteLength);
    }

    if (size === 0) {
      callback(null, buf);
      return;
    }

    n.fill(buf, offset, size);
    later(callback, null, buf);
  }

  // Largest integer we can read from a buffer.
  // e.g.: Buffer.from("ff".repeat(6), "hex").readUIntBE(0, 6);
  const RAND_MAX = 0xFFFF_FFFF_FFFF;

  // node answers the first asynchronous call after a read of its thread pool, and the next ones from its
  // store of 1,024 numbers on the next tick.
  const kStoreCount = 1024;
  let storeLeft = 0;

  // Generates an integer in [min, max) range where min is inclusive and max is
  // exclusive.
  function randomInt(min, max, callback) {
    // Detect optional min syntax
    // randomInt(max)
    // randomInt(max, callback)
    const minNotSpecified = typeof max === 'undefined' ||
      typeof max === 'function';

    if (minNotSpecified) {
      callback = max;
      max = min;
      min = 0;
    }

    const isSync = typeof callback === 'undefined';
    if (!isSync) {
      validateFunction(callback, 'callback');
    }
    if (!Number.isSafeInteger(min)) {
      throw new ERR_INVALID_ARG_TYPE('min', 'a safe integer', min);
    }
    if (!Number.isSafeInteger(max)) {
      throw new ERR_INVALID_ARG_TYPE('max', 'a safe integer', max);
    }
    if (max <= min) {
      throw new ERR_OUT_OF_RANGE(
        'max', `greater than the value of "min" (${min})`, max,
      );
    }

    // First we generate a random int between [0..range)
    const range = max - min;

    if (!(range <= RAND_MAX)) {
      throw new ERR_OUT_OF_RANGE(`max${minNotSpecified ? '' : ' - min'}`,
                                 `<= ${RAND_MAX}`, range);
    }

    // For (x % range) to produce an unbiased value greater than or equal to 0 and
    // less than range, x must be drawn randomly from the set of integers greater
    // than or equal to 0 and less than randLimit.
    const randLimit = RAND_MAX - (RAND_MAX % range);
    let x;
    do {
      x = n.random48();
    } while (x >= randLimit);
    const value = (x % range) + min;

    const stored = storeLeft > 0;
    storeLeft = stored ? storeLeft - 1 : kStoreCount - 1;
    if (isSync) return value;
    if (stored) {
      n.load('node:process').nextTick(callback, undefined, value);
    } else {
      later(callback, undefined, value);
    }
  }

  // Really just the Web Crypto API alternative
  // to require('crypto').randomFillSync() with an
  // additional limitation that the input buffer is
  // not allowed to exceed 65536 bytes, and can only
  // be an integer-type TypedArray.
  function fillRandomValues(data) {
    if (!isTypedArray(data) ||
        isFloat16Array(data) ||
        isFloat32Array(data) ||
        isFloat64Array(data)) {
      // Ordinarily this would be an ERR_INVALID_ARG_TYPE. However,
      // the Web Crypto API and web platform tests expect this to
      // be a DOMException with type TypeMismatchError.
      throw new (n.domException())(
        'The data argument must be an integer-type TypedArray',
        'TypeMismatchError');
    }
    if (data.byteLength > 65536) {
      throw new (n.domException())(
        'The requested length exceeds 65,536 bytes',
        'QuotaExceededError');
    }
    randomFillSync(data, 0);
    return data;
  }

  function validateUUIDOptions(options) {
    if (options === undefined) return;
    validateObject(options, 'options');
    const {
      disableEntropyCache = false,
    } = options;
    validateBoolean(disableEntropyCache, 'options.disableEntropyCache');
  }

  // Implements an RFC 4122 version 4 random UUID.
  function randomUUID(options) {
    validateUUIDOptions(options);
    return n.uuid();
  }

  function randomUUIDv7(options) {
    validateUUIDOptions(options);
    return n.uuid(Date.now());
  }

  // ---- src/crypto/crypto_timing.cc ----

  // (node: a function of its core, so its length is 0)
  function timingSafeEqual() {
    const equal = n.equal(arguments[0], arguments[1]);
    if (typeof equal === 'boolean') return equal;
    if (equal === null) {
      const err = new RangeError('Input buffers must have the same byte length');
      err.code = 'ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH';
      throw err;
    }
    throw codedTypeError(
      `The "buf${equal}" argument must be an instance of ArrayBuffer, Buffer, TypedArray, or DataView.`,
      'ERR_INVALID_ARG_TYPE');
  }

  // ---- lib/internal/crypto/webcrypto.js: the object `crypto` ----

  class SubtleCrypto {
    constructor() {
      throw new ERR_ILLEGAL_CONSTRUCTOR();
    }
  }

  class Crypto {
    constructor() {
      throw new ERR_ILLEGAL_CONSTRUCTOR();
    }

    get subtle() {
      if (this !== crypto) throw new ERR_INVALID_THIS('Crypto');
      return subtle;
    }
  }

  const subtle = Object.create(SubtleCrypto.prototype);
  const crypto = Object.create(Crypto.prototype);

  function tag(C) {
    Object.defineProperty(C.prototype, Symbol.toStringTag, {
      __proto__: null,
      enumerable: false,
      configurable: true,
      writable: false,
      value: C.name,
    });
  }

  function method(C, name, value) {
    Object.defineProperty(C.prototype, name, {
      __proto__: null,
      enumerable: true,
      configurable: true,
      writable: true,
      value,
    });
  }

  tag(SubtleCrypto);
  tag(Crypto);
  Object.defineProperty(Crypto.prototype, 'subtle', { __proto__: null, enumerable: true });
  method(Crypto, 'getRandomValues', function getRandomValues(array) {
    if (this !== crypto) throw new ERR_INVALID_THIS('Crypto');
    if (arguments.length < 1) {
      throw codedTypeError(
        "Failed to execute 'getRandomValues' on 'Crypto': 1 argument required, but only 0 present.",
        'ERR_MISSING_ARGS');
    }
    return fillRandomValues(array);
  });
  method(Crypto, 'randomUUID', {
    randomUUID(options) {
      if (this !== crypto) throw new ERR_INVALID_THIS('Crypto');
      return randomUUID(options);
    },
  }.randomUUID);
  for (const name of ('encrypt decrypt sign verify digest generateKey deriveKey deriveBits importKey exportKey ' +
    'wrapKey unwrapKey getPublicKey encapsulateBits encapsulateKey decapsulateBits decapsulateKey').split(' ')) {
    method(SubtleCrypto, name, {
      async [name]() {
        throw notBuilt(`crypto.subtle.${name}()`);
      },
    }[name]);
  }

  function getRandomValues(array) {
    return crypto.getRandomValues(array);
  }

  // ---- lib/crypto.js ----

  // A function or a class of node that is not here.
  function absent(name) {
    return {
      [name]: function() {
        throw notBuilt(`crypto.${name}()`);
      },
    }[name];
  }

  const built = {
    __proto__: null,
    createHash,
    getHashes,
    randomBytes,
    randomFill,
    randomFillSync,
    randomInt,
    randomUUID,
    randomUUIDv7,
    timingSafeEqual,
    getFips: function getFips() {
      return 0;
    },
    hash,
    Hash,
  };

  // The names of node's module, in its order.
  const exports = {};
  for (const name of ('argon2 argon2Sync checkPrime checkPrimeSync createCipheriv createDecipheriv ' +
    'createDiffieHellman createDiffieHellmanGroup createECDH createHash createHmac createMac createPrivateKey ' +
    'createPublicKey createSecretKey createSign createVerify diffieHellman generatePrime generatePrimeSync ' +
    'getCiphers getCipherInfo getCurves getDiffieHellman getHashes getMacs hkdf hkdfSync parsePKCS12 pbkdf2 ' +
    'pbkdf2Sync generateKeyPair generateKeyPairSync generateKey generateKeySync privateDecrypt privateEncrypt ' +
    'publicDecrypt publicEncrypt randomBytes randomFill randomFillSync randomInt randomUUID randomUUIDv7 scrypt ' +
    'scryptSync sign setEngine timingSafeEqual getFips setFips verify hash encapsulate decapsulate Certificate ' +
    'Cipheriv Decipheriv DiffieHellman DiffieHellmanGroup ECDH Hash Hmac KeyObject Sign Verify X509Certificate ' +
    'secureHeapUsed').split(' ')) {
    exports[name] = built[name] ?? absent(name);
  }

  // The numbers of OpenSSL and of node (all systems have the same ones).
  const kCipherList =
    'TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:' +
    'ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:' +
    'ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-SHA256:' +
    'DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:' +
    'DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA';
  const constants = {
    __proto__: null,
    OPENSSL_VERSION_NUMBER: 0x30500090,
    SSL_OP_ALL: 0x80000850,
    SSL_OP_ALLOW_NO_DHE_KEX: 1024,
    SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION: 0x40000,
    SSL_OP_CIPHER_SERVER_PREFERENCE: 0x400000,
    SSL_OP_CISCO_ANYCONNECT: 0x8000,
    SSL_OP_COOKIE_EXCHANGE: 8192,
    SSL_OP_CRYPTOPRO_TLSEXT_BUG: 0x80000000,
    SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS: 2048,
    SSL_OP_LEGACY_SERVER_CONNECT: 4,
    SSL_OP_NO_COMPRESSION: 0x20000,
    SSL_OP_NO_ENCRYPT_THEN_MAC: 0x80000,
    SSL_OP_NO_QUERY_MTU: 4096,
    SSL_OP_NO_RENEGOTIATION: 0x40000000,
    SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION: 0x10000,
    SSL_OP_NO_SSLv2: 0,
    SSL_OP_NO_SSLv3: 0x2000000,
    SSL_OP_NO_TICKET: 0x4000,
    SSL_OP_NO_TLSv1: 0x4000000,
    SSL_OP_NO_TLSv1_1: 0x10000000,
    SSL_OP_NO_TLSv1_2: 0x8000000,
    SSL_OP_NO_TLSv1_3: 0x20000000,
    SSL_OP_PRIORITIZE_CHACHA: 0x200000,
    SSL_OP_TLS_ROLLBACK_BUG: 0x800000,
    ENGINE_METHOD_RSA: 1,
    ENGINE_METHOD_DSA: 2,
    ENGINE_METHOD_DH: 4,
    ENGINE_METHOD_RAND: 8,
    ENGINE_METHOD_EC: 2048,
    ENGINE_METHOD_CIPHERS: 64,
    ENGINE_METHOD_DIGESTS: 128,
    ENGINE_METHOD_PKEY_METHS: 512,
    ENGINE_METHOD_PKEY_ASN1_METHS: 1024,
    ENGINE_METHOD_ALL: 0xFFFF,
    ENGINE_METHOD_NONE: 0,
    DH_CHECK_P_NOT_SAFE_PRIME: 2,
    DH_CHECK_P_NOT_PRIME: 1,
    DH_UNABLE_TO_CHECK_GENERATOR: 4,
    DH_NOT_SUITABLE_GENERATOR: 8,
    RSA_PKCS1_PADDING: 1,
    RSA_SSLV23_PADDING: 2,
    RSA_NO_PADDING: 3,
    RSA_PKCS1_OAEP_PADDING: 4,
    RSA_X931_PADDING: 5,
    RSA_PKCS1_PSS_PADDING: 6,
    RSA_PSS_SALTLEN_DIGEST: -1,
    RSA_PSS_SALTLEN_MAX_SIGN: -2,
    RSA_PSS_SALTLEN_AUTO: -2,
    defaultCoreCipherList: kCipherList,
    TLS1_VERSION: 769,
    TLS1_1_VERSION: 770,
    TLS1_2_VERSION: 771,
    TLS1_3_VERSION: 772,
    POINT_CONVERSION_COMPRESSED: 2,
    POINT_CONVERSION_UNCOMPRESSED: 4,
    POINT_CONVERSION_HYBRID: 6,
    defaultCipherList: kCipherList,
  };

  function getRandomBytesAlias(key) {
    return {
      __proto__: null,
      enumerable: false,
      configurable: true,
      get() {
        Object.defineProperty(this, key, {
          __proto__: null,
          enumerable: false,
          configurable: true,
          writable: true,
          value: randomBytes,
        });
        return randomBytes;
      },
      set(value) {
        Object.defineProperty(this, key, {
          __proto__: null,
          enumerable: true,
          configurable: true,
          writable: true,
          value,
        });
      },
    };
  }

  Object.defineProperties(exports, {
    // crypto.fips is deprecated. DEP0093. Use crypto.getFips()/crypto.setFips()
    fips: {
      __proto__: null,
      get: built.getFips,
      set: exports.setFips,
    },
    constants: {
      __proto__: null,
      configurable: false,
      enumerable: true,
      value: constants,
    },
    webcrypto: {
      __proto__: null,
      configurable: false,
      enumerable: true,
      get() { return crypto; },
      set: undefined,
    },

    subtle: {
      __proto__: null,
      configurable: false,
      enumerable: true,
      get() { return subtle; },
      set: undefined,
    },

    getRandomValues: {
      __proto__: null,
      configurable: false,
      enumerable: true,
      get: () => getRandomValues,
      set: undefined,
    },

    // Aliases for randomBytes are deprecated.
    // The ecosystem needs those to exist for backwards compatibility.
    prng: getRandomBytesAlias('prng'),
    pseudoRandomBytes: getRandomBytesAlias('pseudoRandomBytes'),
    rng: getRandomBytesAlias('rng'),
  });

  return exports;
})
