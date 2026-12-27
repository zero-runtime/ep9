// MIT License
//
// Copyright (c) Matteo Collina and Undici contributors
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

// The fetch classes of ep9_rt (R40 W2-1): Headers, Request, Response and the body handle.
//
// Own code. The error texts, the init read order and the conversion steps follow undici 7.30.1
// as bundled in node v24.22.1 (lib/internal/deps/undici/undici.js: lib/web/fetch/headers.js,
// request.js, response.js, body.js and lib/web/webidl/index.js); MIT (the notice above);
// THIRD-PARTY-LICENSE, "undici".
//
// The file is one function expression; web/fetch/mod.rs runs it at the first read of one of
// the lazy globals and calls it with `n`:
//   n.headerName(s)   s itself when s is a token with no upper case; else a new lower-case
//                     string; -1 when s is not a token (or empty); i >= 0: the index of the
//                     first code unit above 0xFF (the ByteString error)
//   n.headerValue(s)  s itself when no HTTP whitespace (tab, LF, CR, space) is at either end;
//                     else the trimmed string; -1 when NUL, CR or LF is inside; i >= 0 as above
//   n.wideAt(s)       the index of the first code unit above 0xFF, or -1 (the ByteString step)
//   n.isToken(s)      whether s is an RFC 9110 token (a method name)
//   n.wellFormed(s)   s itself when it has no lone surrogate; else a new string with U+FFFD for
//                     each one (the USVString step; String.prototype.toWellFormed always makes
//                     a new string, and this runs for each text answer of a server)
//   n.headersMethods(env)  returns { append, delete, get, has, set, forEach, keys, values, entries,
//                     next } as non-constructor builtin closures (free `args.len()` without
//                     `CreateUnmappedArguments`, direct index scans on `s[0]`, and copy-on-write
//                     detach before mutation); `next` is the one of the Headers Iterator
//   n.fetchClasses(parts)  returns { Headers, Response, serveRequest, newResponse, newRequest }: the
//                     constructors of Headers and Response, which do the common inputs themselves and
//                     call headersSteps and responseSteps below for the others, the maker of a Request
//                     of Ep9.serve, and the makers of a Response and a Request from a state. It also
//                     puts the getters `headers` and `body` on the prototypes of Response and Request,
//                     in the place of the ones here
//   n.record(...items)  the dense array [...items]: a state, for less than an array literal
//   n.copyList(list)  dense copy of an even-length header list (immune to `Array.prototype`
//                     index setters)
//   n.headerRecord(v, type)  the header list of the plain object v of data properties with primitives,
//                     each name and value checked and normal, and with a string `type` a
//                     content-type if it has none; undefined for any other v: nothing was read
//                     then, so the steps of convertRecord and normalizeList follow
//   n.sortedList(list)  the sort-and-combine view of a header list, flat and new; undefined: the
//                     steps of sortAndCombine follow
//   n.textSource(s)   the string body s: reads s[Symbol.asyncIterator] (undefined when that is
//                     truthy), then as n.wellFormed
//   n.sourceText(src)   the text of a body source: a string source with no leading U+FEFF and no
//                     lone surrogate is its own text; else UTF-8 decoded (undici's
//                     utf8DecodeBytes: a leading BOM is dropped, then the decoder drops one more)
//   n.bufferSource(v, copy)   true for an ArrayBuffer or a TypedArray on one, with `copy` a new
//                     Uint8Array of its bytes; undefined for a DataView; else null
//   n.requestUrl(s, any)  the href of the URL s (s itself when equal); 0 when s does not
//                     parse; 1 when it has a user name or password and `any` is false
//   n.encode(s)       a Uint8Array of exact size with the UTF-8 bytes of s (web/encoding.rs)
//   n.isURLSearchParams(v)  the brand check of the record of web/lib/url.js
//   n.requestHeaders(rid)  the header list of the request `rid` of Ep9.serve (src/serve.rs); a
//                     TypeError after its answer was sent
// It runs after user code, so it reads no global and no prototype that user code can change
// after this point (the built-ins below are taken once, at the start). TextEncoder,
// TextDecoder and URL are not used: the host functions do that work.
//
// The state of each object is one private field #s, an Array. Each member reads #s once; a wrong
// receiver is node's TypeError "Illegal invocation" (code ERR_INVALID_THIS). The members are added
// once, so they are enumerable as in node, in node's key order. The host functions of
// n.headersMethods and n.fetchClasses know the private names (each gets an instance of the class,
// once): they read a state, and make an object with one, with no call of a function here. No state
// gets out to user code. A state never has a hole, so an index setter on Array.prototype is not seen.
//
//  Headers   #s = [list, sorted, flags]
//                   list: [name0, value0, name1, value1, ...]   names lower case, in order
//                   sorted: null | [name0, value0, ...]         the sort-and-combine view: made
//                                                               at the first iteration, dropped
//                                                               at any change
//                   flags: bit 0 = shared (CoW), bit 1 = may contain an empty value ''
//  Headers Iterator   #s = [target, kind, index]                target: the #s of its Headers;
//                                                               kind: 0 keys, 1 values, 2 entries
//  Response and Request   #s = [...the 8 items of both, ...its own items]
//    0  src       null | string | Uint8Array     the body (null: no body); bytes are copied at
//                                                construction. true: Ep9.serve sent it (it is used)
//    1  used      read (while there is no hs)
//    2  hs        null | the state of the handle
//    3  h         null | handle                  made at the first read of .body, or taken from a
//                                                handle body
//    4  hlist     null | [name, value, ...]      the checked header list (moved into hbox once
//                                                .headers is read)
//    5  hflags    0..3                           the flags of hlist, while hbox is null
//    6  hbox      null | [list, sorted, flags]   the #s of .headers (no back-pointer from there)
//    7  headers   null | Headers                 made at its first read, on hbox
//  Response
//    8  status
//    9  statusText
//  Request
//    8  method
//    9  url
//    10 stream    the body came from a handle (undici: a stream, no source)
//    11 opts      null (the 8 options are the defaults) | the 8 options
//    12 rid       0 | the request of Ep9.serve: its hlist is null until the first read (requestList)
//  handle    #s = [src, disturbed, locked]                      the state of res.body (node: a
//                                                               ReadableStream), shared by
//                                                               new Response(res.body, res)
// Changes to `list` are made in place when unshared, and copy-on-write detached when shared
// (updating the shared `[list, sorted, flags]` cell directly so a Request or Response sees the
// change without Headers retaining a back-pointer to the Response/Request body). A body is read
// at once: each reader gives a settled promise (node's reads go through a stream).
(function (n) {
  'use strict';

  const JSONParse = JSON.parse;
  const JSONStringify = JSON.stringify;
  const MathAbs = Math.abs;
  const MathFloor = Math.floor;
  const NumberCtor = Number;
  const ObjectDefineProperties = Object.defineProperties;
  const ObjectDefineProperty = Object.defineProperty;
  const ObjectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  const ObjectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
  const ObjectGetOwnPropertyNames = Object.getOwnPropertyNames;
  const ObjectGetOwnPropertySymbols = Object.getOwnPropertySymbols;
  const ObjectGetPrototypeOf = Object.getPrototypeOf;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const PromiseCtor = Promise;
  const PromiseReject = Promise.reject;
  const PromiseResolve = Promise.resolve;
  const RangeErrorCtor = RangeError;
  const StringCtor = String;
  const StringPrototypeCharCodeAt = String.prototype.charCodeAt;
  const StringPrototypeSubstring = String.prototype.substring;
  const StringPrototypeToUpperCase = String.prototype.toUpperCase;
  const SymbolAsyncIterator = Symbol.asyncIterator;
  const SymbolIterator = Symbol.iterator;
  const SymbolToStringTag = Symbol.toStringTag;
  const TypeErrorCtor = TypeError;
  const Uint8ArrayCtor = Uint8Array;
  const call = Function.prototype.call.bind(Function.prototype.call);
  const getterOf = (o, k) => ObjectGetOwnPropertyDescriptor(o, k).get;
  const DataViewPrototype = DataView.prototype;
  const DataViewPrototypeGetBuffer = getterOf(DataViewPrototype, 'buffer');
  const DataViewPrototypeGetByteLength = getterOf(DataViewPrototype, 'byteLength');
  const DataViewPrototypeGetByteOffset = getterOf(DataViewPrototype, 'byteOffset');
  const TypedArrayPrototype = ObjectGetPrototypeOf(Uint8Array.prototype);
  const TypedArrayPrototypeGetBuffer = getterOf(TypedArrayPrototype, 'buffer');
  // %IteratorPrototype%: the prototype of the prototype of an array iterator.
  const IteratorPrototype = ObjectGetPrototypeOf(ObjectGetPrototypeOf([][SymbolIterator]()));

  // ---- webidl (undici lib/web/webidl/index.js) ------------------------------------------------

  // webidl.brandCheck: node's TypeError for a wrong receiver.
  function illegalInvocation() {
    const err = new TypeErrorCtor('Illegal invocation');
    err.code = 'ERR_INVALID_THIS';
    return err;
  }

  // webidl.errors.exception
  function exception(header, message) {
    return new TypeErrorCtor(`${header}: ${message}`);
  }

  // webidl.argumentLengthCheck
  function argumentLengthCheck(length, min, ctx) {
    if (length < min) {
      throw exception(ctx, `${min} argument${min !== 1 ? 's' : ''} required, but${length ? ' only' : ''} ${length} found.`);
    }
  }

  // webidl.util.Stringify for the values it can meet here (an object is never printed).
  function stringify(v) {
    switch (typeof v) {
      case 'symbol': return `Symbol(${v.description})`;
      case 'string': return `"${v}"`;
      case 'bigint': return `${v}n`;
      default: return `${v}`;
    }
  }

  // webidl.converters.ByteString without the per-unit check (the host function finds the unit).
  function byteStringOf(v, prefix, argument) {
    if (typeof v === 'string') return v;
    if (typeof v === 'symbol') {
      throw exception(prefix, `${argument} is a symbol, which cannot be converted to a ByteString.`);
    }
    return StringCtor(v);
  }

  // The ByteString error of the unit at `i` of `s`.
  function wideError(s, i) {
    return new TypeErrorCtor(`Cannot convert argument to a ByteString because the character at index ${i} has a value of ${call(StringPrototypeCharCodeAt, s, i)} which is greater than 255.`);
  }

  // webidl.converters.ByteString, whole: the string, or the ByteString error.
  function byteString(v, prefix, argument) {
    const s = byteStringOf(v, prefix, argument);
    const i = n.wideAt(s);
    if (i !== -1) throw wideError(s, i);
    return s;
  }

  function isObject(v) {
    return (typeof v === 'object' && v !== null) || typeof v === 'function';
  }

  // ---- Headers (undici lib/web/fetch/headers.js) ----------------------------------------------

  // The mark of a pair that is not 2 long in a converted HeadersInit (its length follows).
  const kBadPair = {};
  // Bit flags in Headers `#s[2]` and Response/Request `hflags` (must match `headers.rs`).
  // Bits 2..29 of `#s[2]` carry a wrapping mutation generation counter (+4 per mutation).
  const kFlagShared = 1;
  const kFlagHasEmpty = 2;
  const kFlagBits = 3;
  const kFlagMask = 0x3fffffff;
  // Side-channel output of `convertHeadersInit` and `shareOwnerList`, read immediately by the
  // caller before any user code can run: the flags of the returned list when its names and values
  // are checked and normal (a CoW-shared list of a Headers, a list of n.headerRecord), else
  // kUnchecked: `normalizeList` comes later. `lastTyped`: n.headerRecord saw to the content type.
  const kUnchecked = -1;
  let lastFlags = 0;
  let lastTyped = false;
  // Hook of the static block below: `#s` of a Headers, or null for any other value.
  let headersStateOrNull;

  function throwIllegalInvocation() {
    throw illegalInvocation();
  }

  // HeadersInit (webidl.converters.HeadersInit) to a flat list [name, value, ...] of
  // ByteStrings (not yet checked as header names and values when `lastFlags` is kUnchecked). A pair
  // that is not 2 long is [kBadPair, length] in its place: fill throws there, after all
  // conversions, as undici. `type` (or null) is the content type of a body: a list that
  // n.headerRecord makes has it already (`lastTyped`).
  function convertHeadersInit(v, prefix, argument, type) {
    if (!isObject(v)) {
      throw exception('Headers constructor', 'Argument 1 could not be converted to one of: sequence<sequence<ByteString>>, record<ByteString, ByteString>.');
    }
    const iterator = v[SymbolIterator];
    // undici: a Headers with the original entries iterator gives its list (CoW-shared unless it
    // holds an empty value, where undici's entriesList join + fill trim drops the trailing space).
    if (iterator === HeadersPrototype.entries) {
      const s = headersStateOrNull(v);
      if (s !== null) {
        const list = s[0];
        const f0 = s[2];
        if ((f0 & kFlagHasEmpty) !== 0) {
          for (let i = 1; i < list.length; i += 2) {
            if (list[i] === '') {
              const out = combineList(list);
              lastFlags = kUnchecked;
              lastTyped = false;
              return out;
            }
          }
          // If a hole getter mutated `s` during the scan, an earlier slot may now hold '', or the
          // list is another one.
          if (s[0] !== list || ((s[2] ^ f0) & ~kFlagShared) !== 0) {
            const out = combineList(s[0]);
            lastFlags = kUnchecked;
            lastTyped = false;
            return out;
          }
        }
        const flags = s[2] | kFlagShared;
        s[2] = flags;
        lastFlags = flags & kFlagBits;
        lastTyped = false;
        return list;
      }
    }
    let out;
    if (typeof iterator === 'function') {
      out = convertSequence(v, iterator, prefix, argument);
    } else {
      out = n.headerRecord(v, type);
      if (out !== undefined) {
        lastFlags = 0;
        lastTyped = type !== null;
        return out;
      }
      out = convertRecord(v, prefix, argument);
    }
    // Set after user iterators/getters so re-entrant `new Headers(other)` cannot leak its flags.
    lastFlags = kUnchecked;
    lastTyped = false;
    return out;
  }

  // undici HeadersList.entriesList of the header list `list`, flat: one pair per name with its
  // values joined (", "; "; " for cookie), each set-cookie value its own pair.
  function combineList(list) {
    const out = [];
    for (let i = 0; i < list.length; i += 2) {
      const name = list[i];
      let at = out.length;
      if (name !== 'set-cookie') {
        for (let j = 0; j < out.length; j += 2) {
          if (out[j] === name) {
            at = j;
            break;
          }
        }
      }
      if (at === out.length) {
        out[at] = name;
        out[at + 1] = list[i + 1];
      } else {
        out[at + 1] = out[at + 1] + (name === 'cookie' ? '; ' : ', ') + list[i + 1];
      }
    }
    return out;
  }

  // webidl sequence<sequence<ByteString>>, flat.
  function convertSequence(v, iterator, prefix, argument) {
    const method = call(iterator, v);
    if (method === undefined || typeof method.next !== 'function') {
      throw exception(prefix, `${argument} is not iterable.`);
    }
    const out = [];
    let index = 0;
    while (true) {
      const { done, value } = method.next();
      if (done) break;
      const arg = `${argument}[${index++}]`;
      if (!isObject(value)) {
        throw exception(prefix, `${arg} (${stringify(value)}) is not iterable.`);
      }
      const innerIterator = value[SymbolIterator];
      const inner = innerIterator === undefined || innerIterator === null ? undefined : call(innerIterator, value);
      if (inner === undefined || typeof inner.next !== 'function') {
        throw exception(prefix, `${arg} is not iterable.`);
      }
      let count = 0;
      const at = out.length;
      while (true) {
        const step = inner.next();
        if (step.done) break;
        const s = byteString(step.value, prefix, `${arg}[${count}]`);
        if (count < 2) out[at + count] = s;
        count++;
      }
      if (count !== 2) {
        out[at] = kBadPair;
        out[at + 1] = count;
      }
    }
    return out;
  }

  // webidl record<ByteString, ByteString> (not a Proxy: own names, then own symbols), flat. Each
  // key is converted and checked, then its value is read, converted and checked, then comes the
  // next key: a getter or a toString after a bad entry must not run. Only a symbol needs the text
  // of its place (the error of byteStringOf).
  function convertRecord(v, prefix, argument) {
    const names = ObjectGetOwnPropertyNames(v);
    const symbols = ObjectGetOwnPropertySymbols(v);
    const out = [];
    for (let i = 0; i < names.length + symbols.length; i++) {
      const key = i < names.length ? names[i] : symbols[i - names.length];
      const name = byteString(key, prefix, typeof key === 'symbol' ? `Key ${stringify(key)} in ${argument}` : '');
      const item = v[key];
      const value = byteString(item, prefix, typeof item === 'symbol' ? `${argument}[${stringify(key)}]` : '');
      // undici writes the pairs to a plain object: a "__proto__" key sets nothing there.
      if (name === '__proto__') continue;
      out[out.length] = name;
      out[out.length] = value;
    }
    return out;
  }

  // undici fill + appendHeader over a fresh converted HeadersInit: checks each pair in order (as
  // Headers.append) and writes its normal name and value back in place; returns the flags bitmask
  // (`0` or `kFlagHasEmpty`). Never called on a CoW-shared list.
  function normalizeList(list) {
    let flags = 0;
    for (let i = 0; i < list.length; i += 2) {
      const name = list[i];
      if (name === kBadPair) {
        throw exception('Headers constructor', `expected name/value pair to be length 2, found ${list[i + 1]}.`);
      }
      const value = list[i + 1];
      const nm = nameOf(name);
      const v = valueOf(value);
      if (nm === -1) throw exception('Headers.append', `"${name}" is an invalid header name.`);
      if (v === -1) throw exception('Headers.append', `"${headerValueNormalize(value)}" is an invalid header value.`);
      if (v === '') flags = kFlagHasEmpty;
      list[i] = nm;
      list[i + 1] = v;
    }
    return flags;
  }

  // Copy-on-write detach for a Headers state array `s` before a JS slow-path mutation.
  function detach(s) {
    while ((s[2] & kFlagShared) !== 0) {
      const list = s[0];
      const f0 = s[2];
      const copy = n.copyList(list);
      // If a hole getter detached or mutated `s` during copyList, re-check current state.
      if (s[0] === list && ((s[2] ^ f0) & ~kFlagShared) === 0) {
        s[0] = copy;
        s[2] = ((s[2] & ~kFlagShared) + 4) & kFlagMask;
        return copy;
      }
    }
    return s[0];
  }

  // Drops cached sorted view, bumps the mutation generation counter, and records `kFlagHasEmpty`
  // when `empty` is true.
  function finishMutation(s, empty) {
    s[1] = null;
    const flags = s[2];
    s[2] = ((empty ? (flags | kFlagHasEmpty) : flags) + 4) & kFlagMask;
  }

  // Marks a Response/Request record `s` as CoW-shared, sets `lastFlags` to its flag bits, and
  // returns its header list.
  function shareOwnerList(s) {
    const box = s[6];
    if (box !== null) {
      const flags = box[2] | kFlagShared;
      box[2] = flags;
      lastFlags = flags & kFlagBits;
      return box[0];
    }
    const flags = s[5] | kFlagShared;
    s[5] = flags;
    lastFlags = flags & kFlagBits;
    return s[4];
  }

  // Whether the header list `list` has the (lower-case) name `name`.
  function hasName(list, name) {
    for (let i = 0; i < list.length; i += 2) {
      if (list[i] === name) return true;
    }
    return false;
  }

  // n.headerName of a ByteString: the lower-case name or -1 (not a token); the ByteString
  // error for a unit above 0xFF.
  function nameOf(name) {
    const nm = n.headerName(name);
    if (typeof nm === 'number' && nm >= 0) throw wideError(name, nm);
    return nm;
  }

  // n.headerValue of a ByteString: the normal value or -1 (NUL, CR or LF inside); the
  // ByteString error for a unit above 0xFF.
  function valueOf(value) {
    const v = n.headerValue(value);
    if (typeof v === 'number' && v >= 0) throw wideError(value, v);
    return v;
  }

  // undici headerValueNormalize (for the text of the error only).
  function headerValueNormalize(s) {
    let i = 0;
    let j = s.length;
    const ws = (c) => c === 10 || c === 13 || c === 9 || c === 32;
    while (j > i && ws(call(StringPrototypeCharCodeAt, s, j - 1))) --j;
    while (j > i && ws(call(StringPrototypeCharCodeAt, s, i))) ++i;
    return call(StringPrototypeSubstring, s, i, j);
  }

  // A checked header name (lower case), or the error of `prefix`.
  function checkedName(name, prefix) {
    const nm = nameOf(name);
    if (nm === -1) throw exception(prefix, `"${name}" is an invalid header name.`);
    return nm;
  }

  // The joined value of `name` (", "; "; " for cookie, as undici), or null.
  function getValue(list, name) {
    let out = null;
    for (let i = 0; i < list.length; i += 2) {
      if (list[i] === name) {
        out = out === null ? list[i + 1] : out + (name === 'cookie' ? '; ' : ', ') + list[i + 1];
      }
    }
    return out;
  }

  // undici headersListSortAndCombine, flat: the pairs sorted by name, the values of a name joined,
  // each set-cookie value its own pair (in the order of the list). Kept in s[1].
  function sortAndCombine(s) {
    const list = s[0];
    let out = n.sortedList(list);
    if (out === undefined) out = sortSlow(list);
    s[1] = out;
    return out;
  }

  // The steps of n.sortedList for the lists that it does not take.
  function sortSlow(list) {
    const pairs = combineList(list);
    const out = [];
    for (let i = 0; i < pairs.length; i += 2) {
      const name = pairs[i];
      // Insertion in name order; a set-cookie pair goes after the ones before it.
      let at = out.length;
      while (at > 0 && out[at - 2] > name) at -= 2;
      for (let k = out.length - 1; k >= at; k--) out[k + 2] = out[k];
      out[at] = name;
      out[at + 1] = pairs[i + 1];
    }
    return out;
  }

  function defineEl(arr, i, value) {
    ObjectDefineProperty(arr, i, { __proto__: null, value, writable: true, enumerable: true, configurable: true });
  }

  // Slow paths of the builtin `Headers.prototype` methods (headers.rs): invoked with the exact
  // `argc` (no `arguments` allocation) for missing args, non-string values, invalid names/values,
  // multi-value `get`, or `forEach`.
  function slowAppend(s, argc, name, value) {
    argumentLengthCheck(argc, 2, 'Headers.append');
    name = byteStringOf(name, 'Headers.append', 'name');
    const nm = nameOf(name);
    value = byteStringOf(value, 'Headers.append', 'value');
    const v = valueOf(value);
    if (nm === -1) throw exception('Headers.append', `"${name}" is an invalid header name.`);
    if (v === -1) throw exception('Headers.append', `"${headerValueNormalize(value)}" is an invalid header value.`);
    const list = detach(s);
    const len = list.length;
    defineEl(list, len, nm);
    defineEl(list, len + 1, v);
    finishMutation(s, v === '');
  }

  function slowDelete(s, argc, name) {
    argumentLengthCheck(argc, 1, 'Headers.delete');
    name = checkedName(byteStringOf(name, 'Headers.delete', 'name'), 'Headers.delete');
    while (true) {
      const list = s[0];
      const f0 = s[2];
      let found = false;
      for (let i = 0; i < list.length; i += 2) {
        if (list[i] === name) {
          found = true;
          break;
        }
      }
      if (!found) {
        if (s[0] === list && ((s[2] ^ f0) & ~kFlagShared) === 0) return;
        continue;
      }
      const out = [];
      let w = 0;
      for (let r = 0; r < list.length; r += 2) {
        const k = list[r];
        if (k !== name) {
          defineEl(out, w, k);
          defineEl(out, w + 1, list[r + 1]);
          w += 2;
        }
      }
      if (s[0] === list && ((s[2] ^ f0) & ~kFlagShared) === 0) {
        s[0] = out;
        s[1] = null;
        s[2] = ((s[2] & ~kFlagShared) + 4) & kFlagMask;
        return;
      }
    }
  }

  function slowGet(s, argc, name) {
    argumentLengthCheck(argc, 1, 'Headers.get');
    name = checkedName(byteStringOf(name, 'Headers.get', 'name'), 'Headers.get');
    return getValue(s[0], name);
  }

  function slowHas(s, argc, name) {
    argumentLengthCheck(argc, 1, 'Headers.has');
    name = checkedName(byteStringOf(name, 'Headers.has', 'name'), 'Headers.has');
    return hasName(s[0], name);
  }

  function slowSet(s, argc, name, value) {
    argumentLengthCheck(argc, 2, 'Headers.set');
    name = byteStringOf(name, 'Headers.set', 'name');
    const nm = nameOf(name);
    value = byteStringOf(value, 'Headers.set', 'value');
    const v = valueOf(value);
    if (nm === -1) throw exception('Headers.set', `"${name}" is an invalid header name.`);
    if (v === -1) throw exception('Headers.set', `"${headerValueNormalize(value)}" is an invalid header value.`);
    while (true) {
      const list = s[0];
      const f0 = s[2];
      let at = -1;
      for (let i = 0; i < list.length; i += 2) {
        if (list[i] === nm) {
          at = i;
          break;
        }
      }
      if (at === -1) {
        if (s[0] !== list || ((s[2] ^ f0) & ~kFlagShared) !== 0) continue;
        const target = detach(s);
        const expected = target === list
          ? (f0 & ~kFlagShared)
          : (((f0 & ~kFlagShared) + 4) & kFlagMask);
        if ((s[2] & ~kFlagShared) !== expected) continue;
        const len = target.length;
        defineEl(target, len, nm);
        defineEl(target, len + 1, v);
        finishMutation(s, v === '');
        return;
      }
      const out = [];
      let w = 0;
      for (let r = 0; r < list.length; r += 2) {
        if (r === at) {
          defineEl(out, w, nm);
          defineEl(out, w + 1, v);
          w += 2;
        } else {
          const k = list[r];
          if (k !== nm) {
            defineEl(out, w, k);
            defineEl(out, w + 1, list[r + 1]);
            w += 2;
          }
        }
      }
      if (s[0] === list && ((s[2] ^ f0) & ~kFlagShared) === 0) {
        s[0] = out;
        s[1] = null;
        const base = s[2] & ~kFlagShared;
        s[2] = ((v === '' ? (base | kFlagHasEmpty) : base) + 4) & kFlagMask;
        return;
      }
    }
  }

  function slowForEach(self, s, argc, callbackfn, thisArg = globalThis) {
    argumentLengthCheck(argc, 1, 'Headers.forEach');
    if (typeof callbackfn !== 'function') {
      throw new TypeErrorCtor("Failed to execute 'forEach' on 'Headers': parameter 1 is not of type 'Function'.");
    }
    // As undici: an iterator that reads the sorted view again at each step.
    for (let i = 0; ; i += 2) {
      let pairs = s[1];
      if (pairs === null) pairs = sortAndCombine(s);
      if (i >= pairs.length) break;
      call(callbackfn, thisArg, pairs[i + 1], pairs[i], self);
    }
  }

  // The class that has the private name: an instance of it, or of the constructor `Headers` of
  // n.fetchClasses, or of a class that extends that one, is a Headers. No user code sees this class.
  class HeadersObject {
    #s;

    constructor(s) {
      this.#s = s;
    }

    static {
      headersStateOrNull = (h) => {
        try {
          return h.#s;
        } catch {
          return null;
        }
      };
    }
  }

  // undici createIterator ("Headers Iterator"). Each next() reads the sorted view again, so a change
  // of the list shows at the next step.
  class HeadersIterator {
    #s;

    constructor(s) {
      this.#s = s;
    }
  }

  const HeadersPrototype = HeadersObject.prototype;
  {
    const fast = n.headersMethods([
      new HeadersObject(null),
      new HeadersIterator(null),
      slowAppend,
      slowDelete,
      slowGet,
      slowHas,
      slowSet,
      slowForEach,
      throwIllegalInvocation,
      sortAndCombine,
    ]);

    const members = ObjectGetOwnPropertyDescriptors({
      append: fast.append,
      delete: fast.delete,
      get: fast.get,
      has: fast.has,
      set: fast.set,

      getSetCookie() {
        const s = headersStateOrNull(this);
        if (s === null) throw illegalInvocation();
        const list = s[0];
        const out = [];
        for (let i = 0; i < list.length; i += 2) {
          if (list[i] === 'set-cookie') out[out.length] = list[i + 1];
        }
        return out;
      },

      keys: fast.keys,
      values: fast.values,
      entries: fast.entries,
      forEach: fast.forEach,
    });
    members[SymbolIterator] = {
      value: fast.entries, writable: true, enumerable: false, configurable: true,
    };
    members[SymbolToStringTag] = {
      value: 'Headers', writable: false, enumerable: false, configurable: true,
    };
    ObjectDefineProperties(HeadersPrototype, members);

    const next = ObjectGetOwnPropertyDescriptors({ next: fast.next });
    next[SymbolToStringTag] = {
      value: 'Headers Iterator', writable: false, enumerable: false, configurable: true,
    };
    const proto = HeadersIterator.prototype;
    // undici: no constructor on the prototype; %IteratorPrototype% above it.
    delete proto.constructor;
    ObjectSetPrototypeOf(proto, IteratorPrototype);
    ObjectDefineProperties(proto, next);
  }

  // The steps of `new Headers(init)`, for the values of `init` that n.fetchClasses does not take: the
  // state of the new object.
  function headersSteps(init) {
    if (init === undefined) return [[], null, 0];
    const list = convertHeadersInit(init, 'Headers constructor', 'init', null);
    const flags = lastFlags;
    const all = flags === kUnchecked ? normalizeList(list) : flags;
    return [list, null, all];
  }

  // ---- the body (undici lib/web/fetch/body.js) ------------------------------------------------

  const kTextPlain = 'text/plain;charset=UTF-8';
  const kFormType = 'application/x-www-form-urlencoded;charset=UTF-8';
  // The dictionary of an init that is null or undefined: each key reads undefined.
  const kNoInit = { __proto__: null };

  // The TypeError of a part that this cut does not have.
  function notInMvp(what) {
    return new TypeErrorCtor(`ep9_rt: ${what} is not in the MVP`);
  }

  function rejected(e) {
    return call(PromiseReject, PromiseCtor, e);
  }

  function resolved(v) {
    return call(PromiseResolve, PromiseCtor, v);
  }

  // webidl.is.BufferSource (an ArrayBuffer, or a view on one): null when `v` is not one. Else
  // true, or with `copy` the getCopyOfBytesHeldByBufferSource step: a new Uint8Array.
  function bufferSource(v, copy) {
    const r = n.bufferSource(v, copy);
    if (r !== undefined) return r;
    // A DataView: its getters throw when it is detached or out of bounds.
    const buffer = call(DataViewPrototypeGetBuffer, v);
    const offset = call(DataViewPrototypeGetByteOffset, v);
    const length = call(DataViewPrototypeGetByteLength, v);
    if (n.bufferSource(buffer, false) !== true) return null;
    if (!copy) return true;
    return n.bufferSource(new Uint8ArrayCtor(buffer, offset, length), true);
  }

  // webidl.converters.USVString
  function usvString(v) {
    return n.wellFormed(typeof v === 'string' ? v : `${v}`);
  }

  // webidl.converters.DOMString
  function domString(v, prefix, argument) {
    if (typeof v === 'symbol') {
      throw exception(prefix, `${argument} is a symbol, which cannot be converted to a DOMString.`);
    }
    return StringCtor(v);
  }

  // webidl.converters.BodyInit of a value that is not null: a handle, a string, a BufferSource,
  // a URLSearchParams, else the DOMString of `v`. There is no Blob or FormData in this runtime;
  // an async iterable that is not a handle is not in the MVP.
  function convertBody(v, prefix, argument) {
    if (handleStateOf(v) !== null) return v;
    if (v !== undefined && v !== null && v[SymbolAsyncIterator]) throw notInMvp('ReadableStream');
    if (typeof v === 'string') return n.wellFormed(v);
    if (bufferSource(v, false) !== null) return v;
    if (n.isURLSearchParams(v)) return v;
    return domString(v, prefix, argument);
  }

  // extractBody of a converted body that is not a handle: the source. A string stays; the
  // bytes of a BufferSource are copied; a URLSearchParams gives its text (undici:
  // object.toString()). The content type: kTextPlain for a string body, kFormType for a
  // URLSearchParams (a string source of an object body), none for bytes.
  function extractSource(v) {
    if (typeof v === 'string') return v;
    const bytes = bufferSource(v, true);
    if (bytes !== null) return bytes;
    return StringCtor(v.toString());
  }

  function contentTypeOf(body, src) {
    if (typeof body === 'string') return kTextPlain;
    return typeof src === 'string' ? kFormType : null;
  }

  // The body state of a Request or Response state `s` (its items 0 to 3: src, used, hs, h):
  //   no body:   src null
  //   no handle: hs null; `used` tells if it was read
  //   a handle:  hs = the handle's state [src, disturbed, locked] (shared by the objects that
  //              took the handle as their body)
  function bodyUsed(s) {
    if (s[0] === null) return false;
    const hs = s[2];
    return hs !== null ? hs[1] : s[1];
  }

  // undici bodyUnusable: the stream is disturbed or locked.
  function unusable(s) {
    if (s[0] === null) return false;
    const hs = s[2];
    return hs !== null ? hs[2] || hs[1] : s[1];
  }

  // A read of the whole body: the stream is disturbed and locked (its reader is kept).
  function take(s) {
    const hs = s[2];
    if (hs !== null) {
      hs[1] = true;
      hs[2] = true;
    } else {
      s[1] = true;
    }
  }

  // undici cloneBody for the record `s` (the body is usable): the stream is teed, so a handle of
  // `s` is locked and `s` gets a new body state with no handle. The copy shares `src`.
  function teeBody(s) {
    const hs = s[2];
    if (hs !== null) {
      hs[2] = true;
      s[2] = null;
      s[3] = null;
      s[1] = false;
    }
  }

  // A new Uint8Array with the bytes of a body source.
  function bytesOf(src) {
    if (src === null) return new Uint8ArrayCtor(0);
    if (typeof src === 'string') return n.encode(src);
    return n.bufferSource(src, true);
  }

  // The text of a body source.
  function textOf(src) {
    return src === null ? '' : n.sourceText(src);
  }

  // undici consumeBody after the brand check: a settled promise of the body as `kind` (0
  // arrayBuffer, 1 text, 2 json, 3 bytes). The body is read at once (node reads it through its
  // stream, so its promise settles some jobs later).
  function consume(s, kind) {
    const src = s[0];
    if (src !== null) {
      if (unusable(s)) return rejected(new TypeErrorCtor('Body is unusable: Body has already been read'));
      take(s);
    }
    let v;
    try {
      if (kind === 1) {
        v = textOf(src);
      } else if (kind === 2) {
        v = JSONParse(textOf(src));
      } else {
        const bytes = bytesOf(src);
        v = kind === 0 ? call(TypedArrayPrototypeGetBuffer, bytes) : bytes;
      }
    } catch (e) {
      return rejected(e);
    }
    return resolved(v);
  }

  // ---- the body handle (node: a ReadableStream) -----------------------------------------------

  // The mark of the call that makes the instance for n.fetchClasses (else the constructor throws).
  const kConstruct = {};
  // Hook of the static block: the state of a handle, or null for another value.
  let handleStateOf;

  function streamThis() {
    const err = new TypeErrorCtor('Value of "this" must be of type ReadableStream');
    err.code = 'ERR_INVALID_THIS';
    return err;
  }

  function streamLocked() {
    const err = new TypeErrorCtor('Invalid state: ReadableStream is locked');
    err.code = 'ERR_INVALID_STATE';
    return err;
  }

  // The value of `req.body` and `res.body`: `locked`, `cancel`, and the body of a new Response
  // or Request; no other stream method in this cut.
  class ReadableStream {
    #s;

    constructor(mark = undefined) {
      if (mark !== kConstruct) throw notInMvp('ReadableStream');
      this.#s = null;
    }

    static {
      handleStateOf = (v) => (isObject(v) && #s in v ? v.#s : null);

      const members = ObjectGetOwnPropertyDescriptors({
        get locked() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw streamThis();
          }
          return s[2];
        },
        // The source is a string or a copy of the bytes, so there is nothing to stop: the body
        // is disturbed (its records are used) and the promise is settled at once.
        cancel(reason = undefined) {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(streamThis());
          }
          if (s[2]) return rejected(streamLocked());
          s[1] = true;
          return resolved(undefined);
        },
        getReader(options = undefined) {
          throw notInMvp('ReadableStream');
        },
        pipeThrough(transform, options = undefined) {
          throw notInMvp('ReadableStream');
        },
        pipeTo(destination, options = undefined) {
          throw notInMvp('ReadableStream');
        },
        tee() {
          throw notInMvp('ReadableStream');
        },
        values(options = undefined) {
          throw notInMvp('ReadableStream');
        },
      });
      members[SymbolAsyncIterator] = {
        value: members.values.value, writable: true, enumerable: false, configurable: true,
      };
      members[SymbolToStringTag] = {
        value: 'ReadableStream', writable: false, enumerable: false, configurable: true,
      };
      ObjectDefineProperties(this.prototype, members);
    }
  }

  // ---- Response (undici lib/web/fetch/response.js) --------------------------------------------

  // { status, src, hlist } of the Response `v` for Ep9.serve (web/lib/serve.js), its body marked as
  // read; null when `v` is not a Response. A body that was read, or is locked, is a TypeError.
  // src/serve.rs does it itself for the state of a Response that can be sent.
  let takeResponse;

  // webidl.converters['unsigned short'] (no clamp, no range check).
  function unsignedShort(v) {
    // A whole number of 0 to 65535 is its own value (-0 comes back as -0: out of the range of a
    // status, as 0 is).
    if (typeof v === 'number' && (v & 0xFFFF) === v) return v;
    let x = NumberCtor(v);
    if (x !== x || x === 0 || x === Infinity || x === -Infinity) return 0;
    const r = MathFloor(MathAbs(x));
    x = x < 0 ? -r : r;
    return x % 65536;
  }

  // undici isValidReasonPhrase
  function isReasonPhrase(text) {
    for (let i = 0; i < text.length; i++) {
      const c = call(StringPrototypeCharCodeAt, text, i);
      if (!(c === 9 || (c >= 32 && c <= 126) || (c >= 128 && c <= 255))) return false;
    }
    return true;
  }

  // The body of the constructor call of Response.json: its data is in `jsonData`.
  const kJson = {};
  let jsonData;

  // The steps of `new Response(body, init)`, for the arguments that n.fetchClasses does not take:
  // the state of the new object.
  function responseSteps(body = null, init = undefined) {
    // webidl.converters.BodyInit: `src` for a string body, `hs` for a handle; the source of any
    // other body is made after the init is read. `type` is the content type that the body needs.
    let src = null;
    let hs = null;
    let type = null;
    let data;
    if (typeof body === 'string') {
      src = n.textSource(body);
      if (src === undefined) throw notInMvp('ReadableStream');
      type = kTextPlain;
    } else if (body === kJson) {
      data = jsonData;
      jsonData = undefined;
      type = 'application/json';
    } else if (body !== null) {
      // The state of a handle is read once, no user code runs. A getter of the init can read or
      // cancel the body, so its flags are tested after the init is read.
      hs = handleStateOf(body);
      if (hs === null) {
        body = convertBody(body, 'Response', 'body');
        if (typeof body === 'string') {
          src = body;
          type = kTextPlain;
        }
      }
    }
    // webidl.converters.ResponseInit (keys in sorted order: headers, status, statusText).
    let status = 200;
    let text = '';
    let list = null;
    let flags = 0;
    let typed = false;
    if (init !== undefined && init !== null) {
      if (typeof init !== 'object' && typeof init !== 'function') {
        throw exception(undefined, `Expected ${init} to be one of: Null, Undefined, Object.`);
      }
      let v = init.headers;
      if (v !== undefined) {
        list = convertHeadersInit(v, undefined, 'undefined.headers', type);
        flags = lastFlags;
        typed = lastTyped;
      }
      v = init.status;
      if (v !== undefined) status = unsignedShort(v);
      v = init.statusText;
      if (v !== undefined && v !== '') text = byteString(v, undefined, 'undefined.statusText');
    }
    if (hs !== null) {
      if (hs[1] || hs[2]) throw new TypeErrorCtor('Response body object should not be disturbed or locked');
      src = hs[0];
    } else if (body === kJson) {
      src = JSONStringify(data);
      if (src === undefined) throw new TypeErrorCtor('Value is not JSON serializable');
      // undici reads init.status of a null init here: the engine's TypeError (node: V8's).
      if (init === null) throw new TypeErrorCtor("Cannot read properties of null (reading 'status')");
    } else if (body !== null && src === null) {
      src = extractSource(body);
      if (typeof src === 'string') type = kFormType;
    }
    // undici initializeResponse: the status range, the status text, the headers (fill), then for
    // a body the null-body status check and the content type.
    if (status < 200 || status > 599) {
      throw new RangeErrorCtor('init["status"] must be in the range of 200 to 599, inclusive.');
    }
    if (text !== '' && !isReasonPhrase(text)) throw new TypeErrorCtor('Invalid statusText');
    if (list !== null && flags === kUnchecked) flags = normalizeList(list);
    if (body !== null) {
      if (status === 101 || status === 204 || status === 205 || status === 304) {
        throw exception('Response constructor', `Invalid response status code ${status}`);
      }
      if (list === null) {
        list = type === null ? [] : ['content-type', type];
      } else if (type !== null && !typed && !hasName(list, 'content-type')) {
        if ((flags & kFlagShared) !== 0) {
          list = n.copyList(list);
          flags &= ~kFlagShared;
        }
        list[list.length] = 'content-type';
        list[list.length] = type;
      }
    } else if (list === null) {
      list = [];
    }
    return n.record(src, false, hs, hs !== null ? body : null, list, flags, null, null, status, text);
  }

  // The class that has the private name of a Response (as HeadersObject for Headers): the lib makes 1
  // object with it.
  class ResponseObject {
    #s;

    constructor(s) {
      this.#s = s;
    }

    static {
      // The prototype check first: it answers for nearly every object without a private name.
      const ResponsePrototype = this.prototype;
      takeResponse = (v) => {
        if (v === null || (typeof v !== 'object' && typeof v !== 'function')) return null;
        if (ObjectGetPrototypeOf(v) !== ResponsePrototype && !(#s in v)) return null;
        let s;
        try {
          s = v.#s;
        } catch {
          return null;
        }
        if (unusable(s)) {
          throw new TypeErrorCtor('Response body object should not be disturbed or locked');
        }
        if (s[0] !== null) take(s);
        const box = s[6];
        return { __proto__: null, status: s[8], src: s[0], hlist: n.copyList(box !== null ? box[0] : s[4]) };
      };

      const members = ObjectGetOwnPropertyDescriptors({
        get type() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          return 'default';
        },
        get url() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          return '';
        },
        get redirected() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          return false;
        },
        get status() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return s[8];
        },
        get ok() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return s[8] >= 200 && s[8] <= 299;
        },
        get statusText() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return s[9];
        },
        // n.fetchClasses has these 2: a Headers and a handle, made at the first read.
        get headers() {},
        get body() {},
        get bodyUsed() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return bodyUsed(s);
        },
        clone() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          if (unusable(s)) throw exception('Response.clone', 'Body has already been consumed.');
          teeBody(s);
          const hlist = shareOwnerList(s);
          return newResponse(n.record(s[0], false, null, null, hlist, lastFlags, null, null, s[8], s[9]));
        },
        blob() {
          try {
            this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return rejected(notInMvp('Response.prototype.blob'));
        },
        arrayBuffer() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 0);
        },
        text() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 1);
        },
        json() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 2);
        },
        formData() {
          try {
            this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return rejected(notInMvp('Response.prototype.formData'));
        },
        bytes() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 3);
        },
      });
      members[SymbolToStringTag] = {
        value: 'Response', writable: false, enumerable: false, configurable: true,
      };
      ObjectDefineProperties(this.prototype, members);
    }
  }

  // ---- Request (undici lib/web/fetch/request.js) ----------------------------------------------

  // Hook of the static block: the state of a Request, or null for another value.
  let requestStateOf;

  // The header list of the Request record `s`. A request of Ep9.serve has none until this first
  // read: a handler that reads no header makes no header string (R40 3.4, F1).
  function requestList(s) {
    if (s[6] !== null) return s[6][0];
    let list = s[4];
    if (list === null) {
      list = n.requestHeaders(s[12]);
      s[4] = list;
      // Incoming wire headers may contain empty values.
      s[5] = kFlagHasEmpty;
    }
    return list;
  }

  // The options of a Request whose `opts` is null.
  const kDefaultOpts = {
    __proto__: null,
    mode: 'cors', credentials: 'same-origin', cache: 'default', redirect: 'follow',
    referrer: 'about:client', referrerPolicy: '', integrity: '', keepalive: false,
  };
  const kModes = ['navigate', 'same-origin', 'no-cors', 'cors'];
  const kCredentials = ['omit', 'same-origin', 'include'];
  const kCaches = ['default', 'no-store', 'reload', 'no-cache', 'force-cache', 'only-if-cached'];
  const kRedirects = ['follow', 'manual', 'error'];
  const kReferrerPolicies = [
    '', 'no-referrer', 'no-referrer-when-downgrade', 'same-origin', 'origin', 'strict-origin',
    'origin-when-cross-origin', 'strict-origin-when-cross-origin', 'unsafe-url',
  ];
  const kDuplexes = ['half'];
  const kPriorities = ['high', 'low', 'auto'];

  // A DOMString option of RequestInit that must be one of `list` (the dictionary has no prefix
  // and no argument name: undici's texts start "undefined: ").
  function enumOption(v, key, list) {
    const s = domString(v, undefined, `undefined.${key}`);
    for (let i = 0; i < list.length; i++) {
      if (list[i] === s) return s;
    }
    let text = '';
    for (let i = 0; i < list.length; i++) text += (i === 0 ? '' : ', ') + list[i];
    throw exception(undefined, `${s} is not an accepted type. Expected one of ${text}.`);
  }

  // normalizeMethod and the method checks of the Request constructor.
  function normalMethod(method) {
    switch (method) {
      case 'delete': case 'DELETE': return 'DELETE';
      case 'get': case 'GET': return 'GET';
      case 'head': case 'HEAD': return 'HEAD';
      case 'options': case 'OPTIONS': return 'OPTIONS';
      case 'post': case 'POST': return 'POST';
      case 'put': case 'PUT': return 'PUT';
      case 'patch': case 'PATCH': return method;
    }
    if (!n.isToken(method)) throw new TypeErrorCtor(`'${method}' is not a valid HTTP method.`);
    const upper = call(StringPrototypeToUpperCase, method);
    if (upper === 'CONNECT' || upper === 'TRACE' || upper === 'TRACK') {
      throw new TypeErrorCtor(`'${method}' HTTP method is unsupported.`);
    }
    switch (upper) {
      case 'DELETE': case 'GET': case 'HEAD': case 'OPTIONS': case 'POST': case 'PUT': return upper;
    }
    return method;
  }

  function optsOf(s) {
    const o = s[11];
    return o === null ? kDefaultOpts : o;
  }

  class Request {
    #s;

    constructor(input, init = undefined) {
      if (input === kConstruct) {
        this.#s = null;
        return;
      }
      const prefix = 'Request constructor';
      argumentLengthCheck(arguments.length, 1, prefix);
      // RequestInfo
      const inputS = requestStateOf(input);
      if (inputS === null) input = usvString(input);
      // RequestInit: the keys in sorted order, each read once.
      if (init != null && !isObject(init)) {
        throw exception(undefined, `Expected ${init} to be one of: Null, Undefined, Object.`);
      }
      const o = init == null ? kNoInit : init;
      let v = o.body;
      const body = v === undefined || v === null ? null : convertBody(v, undefined, 'undefined.body');
      v = o.cache;
      const cache = v === undefined ? undefined : enumOption(v, 'cache', kCaches);
      v = o.credentials;
      const credentials = v === undefined ? undefined : enumOption(v, 'credentials', kCredentials);
      v = o.dispatcher;
      v = o.duplex;
      const duplex = v === undefined ? undefined : enumOption(v, 'duplex', kDuplexes);
      v = o.headers;
      let headers;
      let headersFlags = 0;
      if (v !== undefined) {
        headers = convertHeadersInit(v, undefined, 'undefined.headers', null);
        headersFlags = lastFlags;
      }
      v = o.integrity;
      const integrity = v === undefined ? undefined : domString(v, undefined, 'undefined.integrity');
      v = o.keepalive;
      const keepalive = v === undefined ? undefined : !!v;
      v = o.method;
      const method = v === undefined ? undefined : byteString(v, undefined, 'undefined.method');
      v = o.mode;
      const mode = v === undefined ? undefined : enumOption(v, 'mode', kModes);
      v = o.priority;
      enumOption(v === undefined ? 'auto' : v, 'priority', kPriorities);
      v = o.redirect;
      const redirect = v === undefined ? undefined : enumOption(v, 'redirect', kRedirects);
      v = o.referrer;
      const referrer = v === undefined ? undefined : usvString(v);
      v = o.referrerPolicy;
      const referrerPolicy = v === undefined ? undefined : enumOption(v, 'referrerPolicy', kReferrerPolicies);
      // A Request as the init gives no signal (its signal getter is not in the MVP; node
      // follows the signal of that Request): gap G5.
      v = requestStateOf(o) !== null ? undefined : o.signal;
      if (v !== undefined && v !== null) throw notInMvp('Request.prototype.signal');
      const window = o.window;

      // The URL of a string input, or the fields of the input Request.
      let url;
      let m;
      let fallbackMode = null;
      let opts = kDefaultOpts;
      if (inputS === null) {
        const href = n.requestUrl(input, false);
        if (href === 0) throw new TypeErrorCtor('Failed to parse URL from ' + input);
        if (href === 1) {
          throw new TypeErrorCtor('Request cannot be constructed from a URL that includes credentials: ' + input);
        }
        url = href;
        m = 'GET';
        fallbackMode = 'cors';
      } else {
        url = inputS[9];
        m = inputS[8];
        opts = optsOf(inputS);
      }
      if (window !== undefined && window !== null) {
        throw new TypeErrorCtor("'window' option 'client' must be null");
      }
      // The init has a key (priority has a default), so the referrer and its policy are reset.
      let rReferrer = 'about:client';
      if (referrer !== undefined) {
        if (referrer === '') {
          rReferrer = '';
        } else {
          const href = n.requestUrl(referrer, true);
          if (href === 0) throw new TypeErrorCtor(`Referrer "${referrer}" is not a valid URL.`);
          rReferrer = href;
        }
      }
      const rReferrerPolicy = referrerPolicy !== undefined ? referrerPolicy : '';
      const modeIn = mode !== undefined ? mode : fallbackMode;
      if (modeIn === 'navigate') throw exception(prefix, 'invalid request mode navigate.');
      const rMode = modeIn !== null ? modeIn : opts.mode;
      const rCredentials = credentials !== undefined ? credentials : opts.credentials;
      const rCache = cache !== undefined ? cache : opts.cache;
      if (rCache === 'only-if-cached' && rMode !== 'same-origin') {
        throw new TypeErrorCtor("'only-if-cached' can be set only with 'same-origin' mode");
      }
      const rRedirect = redirect !== undefined ? redirect : opts.redirect;
      const rIntegrity = integrity !== undefined ? integrity : opts.integrity;
      const rKeepalive = keepalive !== undefined ? keepalive : opts.keepalive;
      if (method !== undefined) m = normalMethod(method);
      if (modeIn === 'no-cors' && m !== 'GET' && m !== 'HEAD' && m !== 'POST') {
        throw new TypeErrorCtor(`'${m} is unsupported in no-cors mode.`);
      }
      let hlist;
      let hflags = 0;
      if (headers !== undefined) {
        hlist = headers;
        hflags = headersFlags === kUnchecked ? normalizeList(hlist) : headersFlags;
      } else if (inputS !== null) {
        requestList(inputS);
        hlist = shareOwnerList(inputS);
        hflags = lastFlags;
      } else {
        hlist = [];
      }
      const inputHasBody = inputS !== null && inputS[0] !== null;
      if ((body !== null || inputHasBody) && (m === 'GET' || m === 'HEAD')) {
        throw new TypeErrorCtor('Request with GET/HEAD method cannot have body.');
      }
      let src = null;
      let hs = null;
      let h = null;
      let stream = false;
      if (body !== null) {
        const bs = handleStateOf(body);
        if (bs !== null) {
          if (rKeepalive) throw new TypeErrorCtor('keepalive');
          if (bs[1] || bs[2]) throw new TypeErrorCtor('Response body object should not be disturbed or locked');
          src = bs[0];
          hs = bs;
          h = body;
          stream = true;
        } else {
          src = extractSource(body);
          const type = contentTypeOf(body, src);
          if (type !== null && !hasName(hlist, 'content-type')) {
            if ((hflags & kFlagShared) !== 0) {
              hlist = n.copyList(hlist);
              hflags &= ~kFlagShared;
            }
            hlist[hlist.length] = 'content-type';
            hlist[hlist.length] = type;
          }
        }
      }
      // A body from a handle has no source (undici: a stream).
      if (stream || (body === null && inputHasBody && inputS[10])) {
        if (body !== null && duplex === undefined) {
          throw new TypeErrorCtor('RequestInit: duplex option is required when sending a body.');
        }
        if (rMode !== 'same-origin' && rMode !== 'cors') {
          throw new TypeErrorCtor('If request is made from ReadableStream, mode should be "same-origin" or "cors"');
        }
      }
      // The body of the input Request moves to the new one (undici: pipeThrough).
      if (body === null && inputHasBody) {
        if (unusable(inputS)) {
          throw new TypeErrorCtor('Cannot construct a Request with a Request object that has already been used.');
        }
        take(inputS);
        src = inputS[0];
        stream = inputS[10];
      }
      const same = rMode === 'cors' && rCredentials === 'same-origin' && rCache === 'default' &&
        rRedirect === 'follow' && rReferrer === 'about:client' && rReferrerPolicy === '' &&
        rIntegrity === '' && rKeepalive === false;
      const all = same ? null : {
        __proto__: null,
        mode: rMode, credentials: rCredentials, cache: rCache, redirect: rRedirect,
        referrer: rReferrer, referrerPolicy: rReferrerPolicy, integrity: rIntegrity,
        keepalive: rKeepalive,
      };
      this.#s = n.record(src, false, hs, h, hlist, hflags, null, null, m, url, stream, all, 0);
    }

    static {
      requestStateOf = (v) => (isObject(v) && #s in v ? v.#s : null);

      const members = ObjectGetOwnPropertyDescriptors({
        get method() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return s[8];
        },
        get url() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return s[9];
        },
        // n.fetchClasses has it, and `body` too.
        get headers() {},
        get destination() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          return '';
        },
        get referrer() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).referrer;
        },
        get referrerPolicy() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).referrerPolicy;
        },
        get mode() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).mode;
        },
        get credentials() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).credentials;
        },
        get cache() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).cache;
        },
        get redirect() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).redirect;
        },
        get integrity() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).integrity;
        },
        get keepalive() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return optsOf(s).keepalive;
        },
        get isReloadNavigation() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          return false;
        },
        get isHistoryNavigation() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          return false;
        },
        get signal() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          throw notInMvp('Request.prototype.signal');
        },
        get body() {},
        get bodyUsed() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return bodyUsed(s);
        },
        get duplex() {
          try {
            this.#s;
          } catch {
            throw illegalInvocation();
          }
          return 'half';
        },
        clone() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          if (unusable(s)) throw new TypeErrorCtor('unusable');
          requestList(s);
          const hlist = shareOwnerList(s);
          const hflags = lastFlags;
          teeBody(s);
          return newRequest(n.record(
            s[0], false, null, null, hlist, hflags, null, null, s[8], s[9], s[10], s[11], 0,
          ));
        },
        blob() {
          try {
            this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return rejected(notInMvp('Request.prototype.blob'));
        },
        arrayBuffer() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 0);
        },
        text() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 1);
        },
        json() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 2);
        },
        formData() {
          try {
            this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return rejected(notInMvp('Request.prototype.formData'));
        },
        bytes() {
          let s;
          try {
            s = this.#s;
          } catch {
            return rejected(illegalInvocation());
          }
          return consume(s, 3);
        },
      });
      // undici defines `attribute` (a quirk): a data property, value undefined, not writable,
      // enumerable, not configurable.
      members.attribute = { value: undefined, writable: false, enumerable: true, configurable: false };
      members[SymbolToStringTag] = {
        value: 'Request', writable: false, enumerable: false, configurable: true,
      };
      ObjectDefineProperties(this.prototype, members);
    }
  }

  // ---- the constructors -----------------------------------------------------------------------

  // The host functions get each private name from an instance of its class. serveRequest(method, url,
  // body, rid) is a Request of Ep9.serve (web/lib/serve.js) on the values that the server checked: the
  // method, the href, the body (null or a Uint8Array) and the request id (requestList).
  const made = n.fetchClasses([
    new HeadersObject(null),
    new ReadableStream(kConstruct),
    new ResponseObject(null),
    new Request(kConstruct),
    headersSteps,
    responseSteps,
    throwIllegalInvocation,
  ]);
  const { Headers, Response, serveRequest, newResponse, newRequest } = made;
  ObjectDefineProperties(Response, ObjectGetOwnPropertyDescriptors({
    error() {
      throw notInMvp('Response.error');
    },
    json(data, init = undefined) {
      argumentLengthCheck(arguments.length, 1, 'Response.json');
      jsonData = data;
      return newResponse(responseSteps(kJson, init));
    },
    redirect(url, status = 302) {
      throw notInMvp('Response.redirect');
    },
  }));

  return {
    __proto__: null,
    Headers,
    Request,
    Response,
    serveRequest,
    takeResponse,
  };
});
