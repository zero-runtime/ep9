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
//   n.isToken(s)      whether s is an RFC 9110 token (a method name)
//   n.encode(s)       a Uint8Array of exact size with the UTF-8 bytes of s (web/encoding.rs)
//   n.decode(bytes, n.utf8, 0, 0)   { text, state }: the UTF-8 text; a BOM is dropped, a bad
//                     byte is U+FFFD (web/encoding.rs)
// It runs after user code, so it reads no global and no prototype that user code can change
// after this point (the built-ins below are taken once, at the start). TextEncoder,
// TextDecoder and URL are not used: the host functions do that work.
//
// The state of each object is one private field #s, a record made by one object literal (all
// fields present). Each member reads #s once; a wrong receiver is node's TypeError "Illegal
// invocation" (code ERR_INVALID_THIS). The members are added once, in the class static block
// (the F-1 form of web/lib/url.js), so they are enumerable as in node, in node's key order.
//
//  Headers   #s = { list: [name0, value0, name1, value1, ...],  names lower case, in order
//                   sorted: null | [[name, value], ...] }       the sort-and-combine view: made
//                                                               at the first iteration, dropped
//                                                               at any change
// Changes to `list` are made in place (the array stays the same), so a Request or Response that
// made its Headers from its own list sees the changes.
(function (n) {
  'use strict';

  const ArrayIsArray = Array.isArray;
  const ObjectDefineProperties = Object.defineProperties;
  const ObjectDefineProperty = Object.defineProperty;
  const ObjectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors;
  const ObjectGetOwnPropertyNames = Object.getOwnPropertyNames;
  const ObjectGetOwnPropertySymbols = Object.getOwnPropertySymbols;
  const ObjectGetPrototypeOf = Object.getPrototypeOf;
  const ObjectSetPrototypeOf = Object.setPrototypeOf;
  const StringCtor = String;
  const StringPrototypeCharCodeAt = String.prototype.charCodeAt;
  const SymbolIterator = Symbol.iterator;
  const SymbolToStringTag = Symbol.toStringTag;
  const TypeErrorCtor = TypeError;
  const call = Function.prototype.call.bind(Function.prototype.call);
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
    for (let i = 0; i < s.length; i++) {
      if (call(StringPrototypeCharCodeAt, s, i) > 255) throw wideError(s, i);
    }
    return s;
  }

  function isObject(v) {
    return (typeof v === 'object' && v !== null) || typeof v === 'function';
  }

  // ---- Headers (undici lib/web/fetch/headers.js) ----------------------------------------------

  const kConstruct = {};
  // The mark of a pair that is not 2 long in a converted HeadersInit (its length follows).
  const kBadPair = {};
  // The list of a Headers that the next `new Headers(kConstruct)` adopts.
  let adoptList = null;
  // Hooks of the Headers static block: the state of a Headers (throws for another value).
  let headersState;

  // HeadersInit (webidl.converters.HeadersInit) to a flat list [name, value, ...] of
  // ByteStrings (not yet checked as header names and values). A pair that is not 2 long is
  // [kBadPair, length] in its place: fill throws there, after all conversions, as undici.
  function convertHeadersInit(v, prefix, argument) {
    if (!isObject(v)) {
      throw exception('Headers constructor', 'Argument 1 could not be converted to one of: sequence<sequence<ByteString>>, record<ByteString, ByteString>.');
    }
    const iterator = v[SymbolIterator];
    // undici: a Headers with the original entries iterator gives its list (a copy).
    if (iterator === HeadersPrototype.entries) {
      let s;
      try {
        s = headersState(v);
      } catch {
        s = null;
      }
      if (s !== null) {
        const list = s.list;
        const out = [];
        for (let i = 0; i < list.length; i++) out[i] = list[i];
        return out;
      }
    }
    if (typeof iterator === 'function') return convertSequence(v, iterator, prefix, argument);
    return convertRecord(v, prefix, argument);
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

  // webidl record<ByteString, ByteString> (not a Proxy: own names, then own symbols), flat.
  function convertRecord(v, prefix, argument) {
    const names = ObjectGetOwnPropertyNames(v);
    const symbols = ObjectGetOwnPropertySymbols(v);
    const out = [];
    for (let i = 0; i < names.length + symbols.length; i++) {
      const key = i < names.length ? names[i] : symbols[i - names.length];
      const keyName = stringify(key);
      const name = byteString(key, prefix, `Key ${keyName} in ${argument}`);
      const value = byteString(v[key], prefix, `${argument}[${keyName}]`);
      // undici writes the pairs to a plain object: a "__proto__" key sets nothing there.
      if (name === '__proto__') continue;
      out[out.length] = name;
      out[out.length] = value;
    }
    return out;
  }

  // undici fill + appendHeader over a converted HeadersInit: checks each pair (as
  // Headers.append) and adds it to `list` in place.
  function fill(list, converted) {
    for (let i = 0; i < converted.length; i += 2) {
      const name = converted[i];
      if (name === kBadPair) {
        throw exception('Headers constructor', `expected name/value pair to be length 2, found ${converted[i + 1]}.`);
      }
      const value = converted[i + 1];
      pushChecked(list, name, nameOf(name), value, valueOf(value), 'Headers.append');
    }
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

  // undici appendHeader after the ByteString steps: the name check, then the value check,
  // then the pair goes to the end of `list`.
  function pushChecked(list, name, nm, value, v, prefix) {
    if (nm === -1) throw exception(prefix, `"${name}" is an invalid header name.`);
    if (v === -1) throw exception(prefix, `"${headerValueNormalize(value)}" is an invalid header value.`);
    list[list.length] = nm;
    list[list.length] = v;
  }

  // undici headerValueNormalize (for the text of the error only).
  function headerValueNormalize(s) {
    let i = 0;
    let j = s.length;
    const ws = (c) => c === 10 || c === 13 || c === 9 || c === 32;
    while (j > i && ws(call(StringPrototypeCharCodeAt, s, j - 1))) --j;
    while (j > i && ws(call(StringPrototypeCharCodeAt, s, i))) ++i;
    let out = '';
    for (let k = i; k < j; k++) out += s[k];
    return out;
  }

  // A checked header name (lower case), or the error of `prefix`.
  function checkedName(name, prefix) {
    const nm = nameOf(name);
    if (nm === -1) throw exception(prefix, `"${name}" is an invalid header name.`);
    return nm;
  }

  // Removes every pair of `name` from `list` (in place).
  function removeAll(list, name) {
    let w = 0;
    for (let r = 0; r < list.length; r += 2) {
      if (list[r] !== name) {
        if (w !== r) {
          list[w] = list[r];
          list[w + 1] = list[r + 1];
        }
        w += 2;
      }
    }
    list.length = w;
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

  // undici headersListSortAndCombine: [name, value] pairs sorted by name, the values of a name
  // joined, each set-cookie value its own pair (in the order of the list).
  function sortAndCombine(s) {
    if (s.sorted !== null) return s.sorted;
    const list = s.list;
    const out = [];
    for (let i = 0; i < list.length; i += 2) {
      const name = list[i];
      const value = list[i + 1];
      let found = -1;
      if (name !== 'set-cookie') {
        for (let j = 0; j < out.length; j++) {
          if (out[j][0] === name) {
            found = j;
            break;
          }
        }
      }
      if (found === -1) {
        // Insertion in name order; a set-cookie pair goes after the ones before it.
        let at = out.length;
        while (at > 0 && out[at - 1][0] > name) at--;
        for (let k = out.length; k > at; k--) out[k] = out[k - 1];
        out[at] = [name, value];
      } else {
        out[found][1] = out[found][1] + (name === 'cookie' ? '; ' : ', ') + value;
      }
    }
    s.sorted = out;
    return out;
  }

  // The state of a Headers, or the Illegal invocation error.
  function stateOf(h) {
    try {
      return headersState(h);
    } catch {
      throw illegalInvocation();
    }
  }

  class Headers {
    #s;

    constructor(init = undefined) {
      if (init === kConstruct) {
        this.#s = { list: adoptList, sorted: null };
        adoptList = null;
        return;
      }
      const s = { list: [], sorted: null };
      this.#s = s;
      if (init !== undefined) {
        fill(s.list, convertHeadersInit(init, 'Headers constructor', 'init'));
      }
    }

    static {
      headersState = (h) => h.#s;

      const members = ObjectGetOwnPropertyDescriptors({
        append(name, value) {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          argumentLengthCheck(arguments.length, 2, 'Headers.append');
          name = byteStringOf(name, 'Headers.append', 'name');
          const nm = nameOf(name);
          value = byteStringOf(value, 'Headers.append', 'value');
          pushChecked(s.list, name, nm, value, valueOf(value), 'Headers.append');
          s.sorted = null;
        },

        delete(name) {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          argumentLengthCheck(arguments.length, 1, 'Headers.delete');
          name = checkedName(byteStringOf(name, 'Headers.delete', 'name'), 'Headers.delete');
          if (getValue(s.list, name) === null) return;
          removeAll(s.list, name);
          s.sorted = null;
        },

        get(name) {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          argumentLengthCheck(arguments.length, 1, 'Headers.get');
          name = checkedName(byteStringOf(name, 'Headers.get', 'name'), 'Headers.get');
          return getValue(s.list, name);
        },

        has(name) {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          argumentLengthCheck(arguments.length, 1, 'Headers.has');
          name = checkedName(byteStringOf(name, 'Headers.has', 'name'), 'Headers.has');
          const list = s.list;
          for (let i = 0; i < list.length; i += 2) {
            if (list[i] === name) return true;
          }
          return false;
        },

        set(name, value) {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          argumentLengthCheck(arguments.length, 2, 'Headers.set');
          name = byteStringOf(name, 'Headers.set', 'name');
          const nm = nameOf(name);
          value = byteStringOf(value, 'Headers.set', 'value');
          // The checks of append on a scratch list, then the change in place: the first pair of
          // the name takes the value (its place is kept), the others go.
          const one = [];
          pushChecked(one, name, nm, value, valueOf(value), 'Headers.set');
          const list = s.list;
          let at = -1;
          for (let i = 0; i < list.length; i += 2) {
            if (list[i] === nm) {
              at = i;
              break;
            }
          }
          if (at === -1) {
            list[list.length] = nm;
            list[list.length] = one[1];
          } else {
            list[at + 1] = one[1];
            let w = at + 2;
            for (let r = at + 2; r < list.length; r += 2) {
              if (list[r] !== nm) {
                if (w !== r) {
                  list[w] = list[r];
                  list[w + 1] = list[r + 1];
                }
                w += 2;
              }
            }
            list.length = w;
          }
          s.sorted = null;
        },

        getSetCookie() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          const list = s.list;
          const out = [];
          for (let i = 0; i < list.length; i += 2) {
            if (list[i] === 'set-cookie') out[out.length] = list[i + 1];
          }
          return out;
        },

        keys() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return makeIterator(s, 0);
        },

        values() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return makeIterator(s, 1);
        },

        entries() {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          return makeIterator(s, 2);
        },

        forEach(callbackfn, thisArg = globalThis) {
          let s;
          try {
            s = this.#s;
          } catch {
            throw illegalInvocation();
          }
          argumentLengthCheck(arguments.length, 1, 'Headers.forEach');
          if (typeof callbackfn !== 'function') {
            throw new TypeErrorCtor("Failed to execute 'forEach' on 'Headers': parameter 1 is not of type 'Function'.");
          }
          // As undici: an iterator that reads the sorted view again at each step.
          for (let i = 0; ; i++) {
            const pairs = sortAndCombine(s);
            if (i >= pairs.length) break;
            const pair = pairs[i];
            call(callbackfn, thisArg, pair[1], pair[0], this);
          }
        },
      });
      members[SymbolIterator] = {
        value: members.entries.value, writable: true, enumerable: false, configurable: true,
      };
      members[SymbolToStringTag] = {
        value: 'Headers', writable: false, enumerable: false, configurable: true,
      };
      ObjectDefineProperties(this.prototype, members);
    }
  }

  const HeadersPrototype = Headers.prototype;

  // A Headers over `list` (adopted, not copied).
  function adoptHeaders(list) {
    adoptList = list;
    return new Headers(kConstruct);
  }

  // undici createIterator ("Headers Iterator"): `kind` 0 keys, 1 values, 2 entries. Each next()
  // reads the sorted view again, so a change of the list shows at the next step.
  class HeadersIterator {
    #s;

    constructor(s, kind) {
      this.#s = { target: s, kind, index: 0 };
    }

    static {
      const members = ObjectGetOwnPropertyDescriptors({
        next() {
          let st;
          try {
            st = this.#s;
          } catch {
            throw new TypeErrorCtor("'next' called on an object that does not implement interface Headers Iterator.");
          }
          const index = st.index;
          const pairs = sortAndCombine(st.target);
          if (index >= pairs.length) return { value: undefined, done: true };
          const pair = pairs[index];
          st.index = index + 1;
          const kind = st.kind;
          const value = kind === 0 ? pair[0] : kind === 1 ? pair[1] : [pair[0], pair[1]];
          return { value, done: false };
        },
      });
      members[SymbolToStringTag] = {
        value: 'Headers Iterator', writable: false, enumerable: false, configurable: true,
      };
      // undici: no constructor on the prototype; %IteratorPrototype% above it.
      delete this.prototype.constructor;
      ObjectSetPrototypeOf(this.prototype, IteratorPrototype);
      ObjectDefineProperties(this.prototype, members);
    }
  }

  function makeIterator(s, kind) {
    return new HeadersIterator(s, kind);
  }

  return {
    __proto__: null,
    Headers,
  };
});
