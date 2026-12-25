// Ported for ep9 from Node.js lib/internal/crypto/hash.js (Hash) and lib/crypto.js (createHash).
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
// ep9 changes: no primordials and no internal modules. Only sha256, sha1 and md5: another
// algorithm throws. A Hash is no stream (node's is a Transform). It keeps the bytes of update()
// and gives them to the hash function in one call; above 1 MiB, and at 1,024 pieces, it folds them into
// a state (many small pieces hold much more memory than their bytes).
//
// The completion value is a function (n) -> the exports of node:crypto.
(function (n) {
  'use strict';

  const { Buffer } = n.load('node:buffer');
  const {
    codes: { ERR_INVALID_ARG_TYPE, ERR_INVALID_ARG_VALUE, ERR_OUT_OF_RANGE },
    makeNodeErrorWithCode,
    validateString,
  } = n.errors();
  const ERR_CRYPTO_HASH_FINALIZED =
    makeNodeErrorWithCode(Error, 'ERR_CRYPTO_HASH_FINALIZED', () => 'Digest already called');

  // OpenSSL's names of the 3 functions, and the length of a digest.
  const names = new Map();
  [
    [16, 'md5 ssl3-md5 rsa-md5 md5withrsaencryption'],
    [20, 'sha1 sha-1 ssl3-sha1 rsa-sha1 rsa-sha1-2 sha1withrsaencryption'],
    [32, 'sha256 sha-256 sha2-256 rsa-sha256 sha256withrsaencryption'],
  ].forEach(([size, list], id) => {
    for (const name of list.split(' ')) names.set(name, { id, size });
  });
  // The other functions that node has: ep9 says so.
  const others = /^(rsa-)?(sha|blake2|keccak|shake|ripemd|rmd160|sm3|md5-sha1)/;

  const kFold = 1024 * 1024;
  const kFoldCount = 1024;
  const kAlgorithm = Symbol('kAlgorithm');
  const kChunks = Symbol('kChunks');
  const kSize = Symbol('kSize');
  const kSum = Symbol('kSum');
  const kFinalized = Symbol('kFinalized');

  function Hash(algorithm, options) {
    if (!new.target)
      return new Hash(algorithm, options);
    const from = algorithm instanceof Hash ? algorithm : undefined;
    if (from === undefined) validateString(algorithm, 'algorithm');
    const xofLen = typeof options === 'object' && options !== null ? options.outputLength : undefined;
    if (xofLen !== undefined) {
      if (typeof xofLen !== 'number') {
        throw new ERR_INVALID_ARG_TYPE('options.outputLength', 'number', xofLen);
      }
      if (!Number.isInteger(xofLen)) {
        throw new ERR_OUT_OF_RANGE('options.outputLength', 'an integer', xofLen);
      }
      if (xofLen < 0 || xofLen > 4_294_967_295) {
        throw new ERR_OUT_OF_RANGE('options.outputLength', '>= 0 && <= 4294967295', xofLen);
      }
    }
    if (from !== undefined) {
      this[kAlgorithm] = from[kAlgorithm];
      this[kChunks] = from[kChunks].slice();
      this[kSize] = from[kSize];
      this[kSum] = from[kSum];
    } else {
      const name = algorithm.toLowerCase();
      const found = names.get(name);
      if (found === undefined && others.test(name)) {
        throw new Error(`ep9_rt has no body for the hash function ${algorithm} yet (it has md5, sha1, sha256)`);
      }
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
  }

  Hash.prototype.copy = function copy(options) {
    if (this[kFinalized])
      throw new ERR_CRYPTO_HASH_FINALIZED();

    return new Hash(this, options);
  };

  Hash.prototype.update = function update(data, encoding) {
    if (this[kFinalized])
      throw new ERR_CRYPTO_HASH_FINALIZED();

    let bytes;
    if (typeof data === 'string') {
      // node:internal/validators validateEncoding
      if (data.length % 2 !== 0 && typeof encoding === 'string' && encoding.toLowerCase() === 'hex') {
        throw new ERR_INVALID_ARG_VALUE('encoding', encoding, `is invalid for data of length ${data.length}`);
      }
      bytes = Buffer.from(data, Buffer.isEncoding(encoding) ? encoding : 'utf8');
    } else if (ArrayBuffer.isView(data)) {
      // (a copy: the caller can write into its view before digest(); a detached view has 0 bytes)
      bytes = data.byteLength === 0 ? Buffer.alloc(0) :
        Buffer.from(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
    } else {
      throw new ERR_INVALID_ARG_TYPE('data', ['string', 'Buffer', 'TypedArray', 'DataView'], data);
    }
    if (bytes.length === 0) return this;
    const count = this[kChunks].push(bytes);
    this[kSize] += bytes.length;
    if (this[kSize] > kFold || count === kFoldCount) {
      this[kSum] = n.fold(this[kAlgorithm].id, this[kSum], this[kChunks]);
      this[kChunks] = [];
      this[kSize] = 0;
    }
    return this;
  };

  Hash.prototype.digest = function digest(outputEncoding) {
    if (this[kFinalized])
      throw new ERR_CRYPTO_HASH_FINALIZED();

    // Explicit conversion of truthy values for backward compatibility.
    const encoding = outputEncoding && `${outputEncoding}`;
    const sum = n.digest(this[kAlgorithm].id, this[kSum], this[kChunks]);
    this[kFinalized] = true;
    this[kChunks] = [];
    this[kSum] = undefined;
    return Buffer.isEncoding(encoding) ? sum.toString(encoding) : sum;
  };

  function createHash(algorithm, options) {
    return new Hash(algorithm, options);
  }

  return { createHash, Hash };
})
