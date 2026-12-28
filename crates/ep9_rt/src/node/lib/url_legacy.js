// Ported for ep9 from Node.js lib/url.js, and of lib/internal/url.js the 3 sets of protocols and
// fileURLToPathBuffer; of lib/internal/util.js spliceOne; of src/node_url.cc Format and of
// src/node_util.cc IsInsideNodeModules (v24.22.1; the e2e reference node). MIT (THIRD-PARTY-LICENSE,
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
// ep9 changes: no primordials and no internal modules; formatHref() writes the text of node's C++
// part; the functions that a program sees are made by node/more.rs, which opens this file at the first
// call of one of them: most programs import node:url for fileURLToPath; the file is one function
// expression.
//
// The completion value is a function (n) -> the functions of node:url, and the methods of Url
// (Url.prototype.x is `x` here). n.record has the functions of web/url/node_url.rs; n.Url is the class
// that a program sees, whose constructor calls `Url` of this file.
(function (n) {
  'use strict';

  const { record: { URL, domainToUnicode, isURL }, toUnicode } = n;
  // node's StringPrototypeCharCodeAt(v, i) and the others take any value. A program can give
  // url.format() and resolveObject() an object with fields of any type.
  const { charCodeAt, indexOf, replaceAll, slice } = String.prototype;

  const { codes: { ERR_INVALID_ARG_TYPE }, makeNodeErrorWithCode, validateObject, validateString } = n.errors();
  const ERR_INVALID_FILE_URL_HOST = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_FILE_URL_HOST',
    (platform) => `File URL host must be "localhost" or empty on ${platform}`);
  const ERR_INVALID_URL_SCHEME = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_URL_SCHEME',
    (expected) => `The URL must be of scheme ${expected}`);
  const InvalidURL = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_URL', () => 'Invalid URL');
  const InvalidFileURLPath = makeNodeErrorWithCode(TypeError, 'ERR_INVALID_FILE_URL_PATH',
    (reason) => `File URL path ${reason}`);

  // The property `input` that node writes to the last 2 of these errors.
  function withInput(e, input) {
    e.input = input;
    return e;
  }

  // The record of lib/querystring.js, at the first call that needs it.
  let querystringRecord;
  function querystring() {
    querystringRecord ??= n.querystring();
    return querystringRecord;
  }

  // ---- lib/internal/util.js ----

  // As of V8 6.6, depending on the size of the array, this is anywhere
  // between 1.5-10x faster than the two-arg version of Array#splice()
  function spliceOne(list, index) {
    for (; index + 1 < list.length; index++)
      list[index] = list[index + 1];
    list.pop();
  }

  // ---- src/node_url.cc ----

  function formatHref(href, fragment, unicode, search, auth) {
    const u = new URL(href);
    if (!fragment) u.hash = '';
    if (!search) u.search = '';
    if (!auth) {
      u.username = '';
      u.password = '';
    }
    const { hostname } = u;
    if (!unicode || hostname === '') return u.href;
    // The host is the first text behind `//` and the user. (Only its labels change: domainToUnicode() also
    // parses it, and the host of a scheme that is not special is kept as it is written.)
    const start = u.protocol.length + 2;
    const at = u.username === '' && u.password === '' ? start : u.href.indexOf('@', start) + 1;
    return u.href.slice(0, at) + toUnicode(hostname) + u.href.slice(at + hostname.length);
  }

  // ---- lib/internal/url.js ----

  // Protocols that can allow "unsafe" and "unwise" chars.
  const unsafeProtocol = new Set(['javascript', 'javascript:']);
  // Protocols that never have a hostname.
  const hostlessProtocol = new Set(['javascript', 'javascript:']);
  // Protocols that always contain a // bit.
  const slashedProtocol = new Set([
    'http', 'http:', 'https', 'https:', 'ftp', 'ftp:', 'gopher', 'gopher:',
    'file', 'file:', 'ws', 'ws:', 'wss', 'wss:',
  ]);

  /**
   * @param {number} byte
   * @returns {boolean}
   */
  function isHexCharByte(byte) {
    // 0-9 A-F a-f
    return (byte >= 0x30 && byte <= 0x39) || (byte >= 0x41 && byte <= 0x46) || (byte >= 0x61 && byte <= 0x66);
  }

  /**
   * @param {number} byte
   * @returns {number}
   */
  function hexByteToNumber(byte) {
    return (
      // 0-9
      byte >= 0x30 && byte <= 0x39 ?
        (byte - 48) :
      // Convert to uppercase
      // ((byte & 0xDF) - 65) + 10
        ((byte & 0xDF) - 55)
    );
  }

  // https://url.spec.whatwg.org/#percent-decode
  /**
   * @param {Uint8Array} input
   * @returns {Uint8Array}
   */
  function percentDecode(input) {
    const length = input.length;
    // 1. Let output be an empty byte sequence.
    /** @type {Uint8Array} */
    const output = new Uint8Array(length);
    let j = 0;
    // 2. For each byte byte in input:
    for (let i = 0; i < length; ++i) {
      const byte = input[i];

      // 1. If byte is not 0x25 (%), then append byte to output.
      if (byte !== 0x25) {
        output[j++] = byte;

      // 2. Otherwise, if byte is 0x25 (%) and the next two bytes
      // after byte in input are not in the ranges
      // 0x30 (0) to 0x39 (9), 0x41 (A) to 0x46 (F),
      // and 0x61 (a) to 0x66 (f), all inclusive, append byte
      // to output.
      } else if (
        byte === 0x25 &&
        !(isHexCharByte(input[i + 1]) && isHexCharByte(input[i + 2]))
      ) {
        output[j++] = 0x25;

      // 3. Otherwise:
      } else {
        // 1. Let bytePoint be the two bytes after byte in input,
        // decoded, and then interpreted as hexadecimal number.
        // 2. Append a byte whose value is bytePoint to output.
        output[j++] = (hexByteToNumber(input[i + 1]) << 4) | hexByteToNumber(input[i + 2]);

        // 3. Skip the next two bytes in input.
        i += 2;
      }
    }

    // 3. Return output.
    return length === j ? output : output.subarray(0, j);
  }

  function getPathBufferFromURLWin32(url) {
    const { Buffer } = n.load('node:buffer');
    const hostname = url.hostname;
    let pathname = url.pathname;
    // In the getPathFromURLWin32 variant, we scan the input for backslash (\)
    // and forward slash (/) characters, specifically looking for the ASCII/UTF8
    // encoding these and forbidding their use. This is a bit tricky
    // because these may conflict with non-UTF8 encodings. For instance,
    // in shift-jis, %5C identifies the symbol for the Japanese Yen and not the
    // backslash. If we have a url like file:///foo/%5c/bar, then we really have
    // no way of knowing if that %5c is meant to be a backslash \ or a yen sign.
    // Passing in an encoding option does not help since our Buffer encoding only
    // knows about certain specific text encodings and a single file path might
    // actually contain segments that use multiple encodings. It's tricky! So,
    // for this variation where we are producing a buffer, we won't scan for the
    // slashes at all, and instead will decode the bytes literally into the
    // returned Buffer. That said, that can also be tricky because, on windows,
    // the file path separator *is* the ASCII backslash. This is a known issue
    // on windows specific to the Shift-JIS encoding that we're not really going
    // to solve here. Instead, we're going to do the best we can and just
    // interpret the input url as a sequence of bytes.

    // Because we are converting to a Windows file path here, we need to replace
    // the explicit forward slash separators with backslashes. Note that this
    // intentionally disregards any percent-encoded forward slashes in the path.
    pathname = pathname.replaceAll('/', '\\');

    // Now, let's start to build our Buffer. We will initially start with a
    // Buffer allocated to fit in the entire string. Worst case there are no
    // percent encoded characters and we take the string as is. Any invalid
    // percent encodings, e.g. `%ZZ` are ignored and are passed through
    // literally.
    const decodedu8 = percentDecode(Buffer.from(pathname, 'utf8'));
    const decodedPathname = Buffer.from(decodedu8.buffer, decodedu8.byteOffset, decodedu8.byteLength);
    if (hostname !== '') {
      // If hostname is set, then we have a UNC path
      // Pass the hostname through domainToUnicode just in case
      // it is an IDN using punycode encoding. We do not need to worry
      // about percent encoding because the URL parser will have
      // already taken care of that for us. Note that this only
      // causes IDNs with an appropriate `xn--` prefix to be decoded.

      // This is a bit tricky because of the need to convert to a Buffer
      // followed by concatenation of the results.
      const prefix = Buffer.from('\\\\', 'ascii');
      const domain = Buffer.from(domainToUnicode(hostname), 'utf8');

      return Buffer.concat([prefix, domain, decodedPathname]);
    }
    // Otherwise, it's a local path that requires a drive letter
    // In this case we're only going to pay attention to the second and
    // third bytes in the decodedPathname. If first byte is either an ASCII
    // uppercase letter between 'A' and 'Z' or lowercase letter between
    // 'a' and 'z', and the second byte must be an ASCII `:` or the
    // operation will fail.

    const letter = decodedPathname[1] | 0x20;
    const sep = decodedPathname[2];

    if (letter < 97 || letter > 122 ||   // a..z A..Z
        (sep !== CHAR_COLON)) {
      throw withInput(new InvalidFileURLPath('must be absolute'), url);
    }

    // Now, we'll just return everything except the first byte of
    // decodedPathname
    return decodedPathname.subarray(1);
  }

  function getPathBufferFromURLPosix(url) {
    if (url.hostname !== '') {
      throw new ERR_INVALID_FILE_URL_HOST(n.platform);
    }
    const { Buffer } = n.load('node:buffer');
    const pathname = url.pathname;

    // In the getPathFromURLPosix variant, we scan the input for forward slash
    // (/) characters, specifically looking for the ASCII/UTF8 and forbidding
    // its use. This is a bit tricky because these may conflict with non-UTF8
    // encodings. Passing in an encoding option does not help since our Buffer
    // encoding only knows about certain specific text encodings and a single
    // file path might actually contain segments that use multiple encodings.
    // It's tricky! So, for this variation where we are producing a buffer, we
    // won't scan for the slashes at all, and instead will decode the bytes
    // literally into the returned Buffer. We're going to do the best we can and
    // just interpret the input url as a sequence of bytes.
    const u8 = percentDecode(Buffer.from(pathname, 'utf8'));
    return Buffer.from(u8.buffer, u8.byteOffset, u8.byteLength);
  }

  function fileURLToPathBuffer(path, options = {}) {
    const windows = options?.windows;
    if (typeof path === 'string') {
      path = new URL(path);
    } else if (!isURL(path)) {
      throw new ERR_INVALID_ARG_TYPE('path', ['string', 'URL'], path);
    }
    if (path.protocol !== 'file:') {
      throw new ERR_INVALID_URL_SCHEME('file');
    }
    return (windows ?? n.platform === 'win32') ? getPathBufferFromURLWin32(path) : getPathBufferFromURLPosix(path);
  }

  // ---- lib/url.js ----

  // Original url.parse() API

  // Reference: RFC 3986, RFC 1808, RFC 2396

  // define these here so at least they only have to be
  // compiled once on the first module load.
  const protocolPattern = /^[a-z0-9.+-]+:/i;
  const portPattern = /:[0-9]*$/;
  const hostPattern = /^\/\/[^@/]+@[^@/]+/;

  // Special case for a simple path URL
  const simplePathPattern = /^(\/\/?(?!\/)[^?\s]*)(\?[^\s]*)?$/;

  const hostnameMaxLen = 255;
  // lib/internal/constants.js
  const CHAR_SPACE = 32; // space
  const CHAR_TAB = 9; // \t
  const CHAR_CARRIAGE_RETURN = 13; // \r
  const CHAR_LINE_FEED = 10; // \n
  const CHAR_NO_BREAK_SPACE = 160; // \u00A0
  const CHAR_ZERO_WIDTH_NOBREAK_SPACE = 65279; // \uFEFF
  const CHAR_HASH = 35; // #
  const CHAR_FORWARD_SLASH = 47; // /
  const CHAR_LEFT_SQUARE_BRACKET = 91; // [
  const CHAR_RIGHT_SQUARE_BRACKET = 93; // ]
  const CHAR_LEFT_ANGLE_BRACKET = 60; // <
  const CHAR_RIGHT_ANGLE_BRACKET = 62; // >
  const CHAR_LEFT_CURLY_BRACKET = 123; // {
  const CHAR_RIGHT_CURLY_BRACKET = 125; // }
  const CHAR_QUESTION_MARK = 63; // ?
  const CHAR_DOUBLE_QUOTE = 34; // "
  const CHAR_SINGLE_QUOTE = 39; // '
  const CHAR_PERCENT = 37; // %
  const CHAR_SEMICOLON = 59; // ;
  const CHAR_BACKWARD_SLASH = 92; // \
  const CHAR_CIRCUMFLEX_ACCENT = 94; // ^
  const CHAR_GRAVE_ACCENT = 96; // `
  const CHAR_VERTICAL_LINE = 124; // |
  const CHAR_AT = 64; // @
  const CHAR_COLON = 58; // :

  function Url() {
    this.protocol = null;
    this.slashes = null;
    this.auth = null;
    this.host = null;
    this.port = null;
    this.hostname = null;
    this.hash = null;
    this.search = null;
    this.query = null;
    this.pathname = null;
    this.path = null;
    this.href = null;
  }
  Url.prototype = n.Url.prototype;

  let urlParseWarned = false;

  function urlParse(url, parseQueryString, slashesDenoteHost) {
    if (!urlParseWarned && !n.isInsideNodeModules()) {
      urlParseWarned = true;
      n.load('node:process').emitWarning(
        '`url.parse()` behavior is not standardized and prone to ' +
        'errors that have security implications. Use the WHATWG URL API ' +
        'instead. CVEs are not issued for `url.parse()` vulnerabilities.',
        'DeprecationWarning',
        'DEP0169',
      );
    }

    if (url instanceof Url) return url;

    const urlObject = new Url();
    urlObject.parse(url, parseQueryString, slashesDenoteHost);
    return urlObject;
  }

  function isIpv6Hostname(hostname) {
    return (
      charCodeAt.call(hostname, 0) === CHAR_LEFT_SQUARE_BRACKET &&
      charCodeAt.call(hostname, hostname.length - 1) ===
      CHAR_RIGHT_SQUARE_BRACKET
    );
  }

  // This prevents some common spoofing bugs due to our use of IDNA toASCII. For
  // compatibility, the set of characters we use here is the *intersection* of
  // "forbidden host code point" in the WHATWG URL Standard [1] and the
  // characters in the host parsing loop in Url.prototype.parse, with the
  // following additions:
  //
  // - ':' since this could cause a "protocol spoofing" bug
  // - '@' since this could cause parts of the hostname to be confused with auth
  // - '[' and ']' since this could cause a non-IPv6 hostname to be interpreted
  //   as IPv6 by isIpv6Hostname above
  //
  // [1]: https://url.spec.whatwg.org/#forbidden-host-code-point
  const forbiddenHostChars = /[\0\t\n\r #%/:<>?@[\\\]^|]/;
  // For IPv6, permit '[', ']', and ':'.
  const forbiddenHostCharsIpv6 = /[\0\t\n\r #%/<>?@\\^|]/;

  function parse(url, parseQueryString, slashesDenoteHost) {
    validateString(url, 'url');

    // Copy chrome, IE, opera backslash-handling behavior.
    // Back slashes before the query string get converted to forward slashes
    // See: https://code.google.com/p/chromium/issues/detail?id=25916
    let hasHash = false;
    let hasAt = false;
    let start = -1;
    let end = -1;
    let rest = '';
    let lastPos = 0;
    for (let i = 0, inWs = false, split = false; i < url.length; ++i) {
      const code = url.charCodeAt(i);

      // Find first and last non-whitespace characters for trimming
      const isWs = code < 33 ||
                   code === CHAR_NO_BREAK_SPACE ||
                   code === CHAR_ZERO_WIDTH_NOBREAK_SPACE;
      if (start === -1) {
        if (isWs)
          continue;
        lastPos = start = i;
      } else if (inWs) {
        if (!isWs) {
          end = -1;
          inWs = false;
        }
      } else if (isWs) {
        end = i;
        inWs = true;
      }

      // Only convert backslashes while we haven't seen a split character
      if (!split) {
        switch (code) {
          case CHAR_AT:
            hasAt = true;
            break;
          case CHAR_HASH:
            hasHash = true;
          // Fall through
          case CHAR_QUESTION_MARK:
            split = true;
            break;
          case CHAR_BACKWARD_SLASH:
            if (i - lastPos > 0)
              rest += url.slice(lastPos, i);
            rest += '/';
            lastPos = i + 1;
            break;
        }
      } else if (!hasHash && code === CHAR_HASH) {
        hasHash = true;
      }
    }

    // Check if string was non-empty (including strings with only whitespace)
    if (start !== -1) {
      if (lastPos === start) {
        // We didn't convert any backslashes

        if (end === -1) {
          if (start === 0)
            rest = url;
          else
            rest = url.slice(start);
        } else {
          rest = url.slice(start, end);
        }
      } else if (end === -1 && lastPos < url.length) {
        // We converted some backslashes and have only part of the entire string
        rest += url.slice(lastPos);
      } else if (end !== -1 && lastPos < end) {
        // We converted some backslashes and have only part of the entire string
        rest += url.slice(lastPos, end);
      }
    }

    if (!slashesDenoteHost && !hasHash && !hasAt) {
      // Try fast path regexp
      const simplePath = simplePathPattern.exec(rest);
      if (simplePath) {
        this.path = rest;
        this.href = rest;
        this.pathname = simplePath[1];
        if (simplePath[2]) {
          this.search = simplePath[2];
          if (parseQueryString) {
            this.query = querystring().exports.parse(this.search.slice(1));
          } else {
            this.query = this.search.slice(1);
          }
        } else if (parseQueryString) {
          this.search = null;
          this.query = { __proto__: null };
        }
        return this;
      }
    }

    let proto = protocolPattern.exec(rest);
    let lowerProto;
    if (proto) {
      proto = proto[0];
      lowerProto = proto.toLowerCase();
      this.protocol = lowerProto;
      rest = rest.slice(proto.length);
    }

    // Figure out if it's got a host
    // user@server is *always* interpreted as a hostname, and url
    // resolution will treat //foo/bar as host=foo,path=bar because that's
    // how the browser resolves relative URLs.
    let slashes;
    if (slashesDenoteHost || proto || hostPattern.test(rest)) {
      slashes = rest.charCodeAt(0) === CHAR_FORWARD_SLASH &&
                rest.charCodeAt(1) === CHAR_FORWARD_SLASH;
      if (slashes && !(proto && hostlessProtocol.has(lowerProto))) {
        rest = rest.slice(2);
        this.slashes = true;
      }
    }

    if (!hostlessProtocol.has(lowerProto) &&
        (slashes || (proto && !slashedProtocol.has(proto)))) {

      // there's a hostname.
      // the first instance of /, ?, ;, or # ends the host.
      //
      // If there is an @ in the hostname, then non-host chars *are* allowed
      // to the left of the last @ sign, unless some host-ending character
      // comes *before* the @-sign.
      // URLs are obnoxious.
      //
      // ex:
      // http://a@b@c/ => user:a@b host:c
      // http://a@b?@c => user:a host:b path:/?@c

      let hostEnd = -1;
      let atSign = -1;
      let nonHost = -1;
      for (let i = 0; i < rest.length; ++i) {
        switch (rest.charCodeAt(i)) {
          case CHAR_TAB:
          case CHAR_LINE_FEED:
          case CHAR_CARRIAGE_RETURN:
            // WHATWG URL removes tabs, newlines, and carriage returns. Let's do that too.
            rest = rest.slice(0, i) + rest.slice(i + 1);
            i -= 1;
            break;
          case CHAR_SPACE:
          case CHAR_DOUBLE_QUOTE:
          case CHAR_PERCENT:
          case CHAR_SINGLE_QUOTE:
          case CHAR_SEMICOLON:
          case CHAR_LEFT_ANGLE_BRACKET:
          case CHAR_RIGHT_ANGLE_BRACKET:
          case CHAR_BACKWARD_SLASH:
          case CHAR_CIRCUMFLEX_ACCENT:
          case CHAR_GRAVE_ACCENT:
          case CHAR_LEFT_CURLY_BRACKET:
          case CHAR_VERTICAL_LINE:
          case CHAR_RIGHT_CURLY_BRACKET:
            // Characters that are never ever allowed in a hostname from RFC 2396
            if (nonHost === -1)
              nonHost = i;
            break;
          case CHAR_HASH:
          case CHAR_FORWARD_SLASH:
          case CHAR_QUESTION_MARK:
            // Find the first instance of any host-ending characters
            if (nonHost === -1)
              nonHost = i;
            hostEnd = i;
            break;
          case CHAR_AT:
            // At this point, either we have an explicit point where the
            // auth portion cannot go past, or the last @ char is the decider.
            atSign = i;
            nonHost = -1;
            break;
        }
        if (hostEnd !== -1)
          break;
      }
      start = 0;
      if (atSign !== -1) {
        this.auth = decodeURIComponent(rest.slice(0, atSign));
        start = atSign + 1;
      }
      if (nonHost === -1) {
        this.host = rest.slice(start);
        rest = '';
      } else {
        this.host = rest.slice(start, nonHost);
        rest = rest.slice(nonHost);
      }

      // pull out port.
      this.parseHost();

      // We've indicated that there is a hostname,
      // so even if it's empty, it has to be present.
      if (typeof this.hostname !== 'string')
        this.hostname = '';

      const hostname = this.hostname;

      // If hostname begins with [ and ends with ]
      // assume that it's an IPv6 address.
      const ipv6Hostname = isIpv6Hostname(hostname);

      // validate a little.
      if (!ipv6Hostname) {
        rest = getHostname(this, rest, hostname, url);
      }

      if (this.hostname.length > hostnameMaxLen) {
        this.hostname = '';
      } else {
        // Hostnames are always lower case.
        this.hostname = this.hostname.toLowerCase();
      }

      if (this.hostname !== '') {
        if (ipv6Hostname) {
          if (forbiddenHostCharsIpv6.test(this.hostname)) {
            throw withInput(new InvalidURL(), url);
          }
        } else {
          // IDNA Support: Returns a punycoded representation of "domain".
          // It only converts parts of the domain name that
          // have non-ASCII characters, i.e. it doesn't matter if
          // you call it with a domain that already is ASCII-only.
          this.hostname = n.toASCII(this.hostname);

          // Prevent two potential routes of hostname spoofing.
          // 1. If this.hostname is empty, it must have become empty due to toASCII
          //    since we checked this.hostname above.
          // 2. If any of forbiddenHostChars appears in this.hostname, it must have
          //    also gotten in due to toASCII. This is since getHostname would have
          //    filtered them out otherwise.
          // Rather than trying to correct this by moving the non-host part into
          // the pathname as we've done in getHostname, throw an exception to
          // convey the severity of this issue.
          if (this.hostname === '' || forbiddenHostChars.test(this.hostname)) {
            throw withInput(new InvalidURL(), url);
          }
        }
      }

      const p = this.port ? ':' + this.port : '';
      const h = this.hostname || '';
      this.host = h + p;

      // strip [ and ] from the hostname
      // the host field still retains them, though
      if (ipv6Hostname) {
        this.hostname = this.hostname.slice(1, -1);
        if (rest[0] !== '/') {
          rest = '/' + rest;
        }
      }
    }

    // Now rest is set to the post-host stuff.
    // Chop off any delim chars.
    if (!unsafeProtocol.has(lowerProto)) {
      // First, make 100% sure that any "autoEscape" chars get
      // escaped, even if encodeURIComponent doesn't think they
      // need to be.
      rest = autoEscapeStr(rest);
    }

    let questionIdx = -1;
    let hashIdx = -1;
    for (let i = 0; i < rest.length; ++i) {
      const code = rest.charCodeAt(i);
      if (code === CHAR_HASH) {
        this.hash = rest.slice(i);
        hashIdx = i;
        break;
      } else if (code === CHAR_QUESTION_MARK && questionIdx === -1) {
        questionIdx = i;
      }
    }

    if (questionIdx !== -1) {
      if (hashIdx === -1) {
        this.search = rest.slice(questionIdx);
        this.query = rest.slice(questionIdx + 1);
      } else {
        this.search = rest.slice(questionIdx, hashIdx);
        this.query = rest.slice(questionIdx + 1, hashIdx);
      }
      if (parseQueryString) {
        this.query = querystring().exports.parse(this.query);
      }
    } else if (parseQueryString) {
      // No query string, but parseQueryString still requested
      this.search = null;
      this.query = { __proto__: null };
    }

    const useQuestionIdx =
      questionIdx !== -1 && (hashIdx === -1 || questionIdx < hashIdx);
    const firstIdx = useQuestionIdx ? questionIdx : hashIdx;
    if (firstIdx === -1) {
      if (rest.length > 0)
        this.pathname = rest;
    } else if (firstIdx > 0) {
      this.pathname = rest.slice(0, firstIdx);
    }
    if (slashedProtocol.has(lowerProto) &&
        this.hostname && !this.pathname) {
      this.pathname = '/';
    }

    // To support http.request
    if (this.pathname || this.search) {
      const p = this.pathname || '';
      const s = this.search || '';
      this.path = p + s;
    }

    // Finally, reconstruct the href based on what has been validated.
    this.href = this.format();
    return this;
  }

  let warnInvalidPort = true;
  function getHostname(self, rest, hostname, url) {
    for (let i = 0; i < hostname.length; ++i) {
      const code = hostname.charCodeAt(i);
      const isValid = (code !== CHAR_FORWARD_SLASH &&
                       code !== CHAR_BACKWARD_SLASH &&
                       code !== CHAR_HASH &&
                       code !== CHAR_QUESTION_MARK &&
                       code !== CHAR_COLON);

      if (!isValid) {
        // If leftover starts with :, then it represents an invalid port.
        // But url.parse() is lenient about it for now.
        // Issue a warning and continue.
        if (warnInvalidPort && code === CHAR_COLON) {
          const detail = `The URL ${url} is invalid. Future versions of Node.js will throw an error.`;
          n.load('node:process').emitWarning(detail, 'DeprecationWarning', 'DEP0170');
          warnInvalidPort = false;
        }
        self.hostname = hostname.slice(0, i);
        return `/${hostname.slice(i)}${rest}`;
      }
    }
    return rest;
  }

  // Escaped characters. Use empty strings to fill up unused entries.
  // Using Array is faster than Object/Map
  const escapedCodes = [
    /* 0 - 9 */ '', '', '', '', '', '', '', '', '', '%09',
    /* 10 - 19 */ '%0A', '', '', '%0D', '', '', '', '', '', '',
    /* 20 - 29 */ '', '', '', '', '', '', '', '', '', '',
    /* 30 - 39 */ '', '', '%20', '', '%22', '', '', '', '', '%27',
    /* 40 - 49 */ '', '', '', '', '', '', '', '', '', '',
    /* 50 - 59 */ '', '', '', '', '', '', '', '', '', '',
    /* 60 - 69 */ '%3C', '', '%3E', '', '', '', '', '', '', '',
    /* 70 - 79 */ '', '', '', '', '', '', '', '', '', '',
    /* 80 - 89 */ '', '', '', '', '', '', '', '', '', '',
    /* 90 - 99 */ '', '', '%5C', '', '%5E', '', '%60', '', '', '',
    /* 100 - 109 */ '', '', '', '', '', '', '', '', '', '',
    /* 110 - 119 */ '', '', '', '', '', '', '', '', '', '',
    /* 120 - 125 */ '', '', '', '%7B', '%7C', '%7D',
  ];

  // Automatically escape all delimiters and unwise characters from RFC 2396.
  // Also escape single quotes in case of an XSS attack.
  // Return the escaped string.
  function autoEscapeStr(rest) {
    let escaped = '';
    let lastEscapedPos = 0;
    for (let i = 0; i < rest.length; ++i) {
      // `escaped` contains substring up to the last escaped character.
      const escapedChar = escapedCodes[rest.charCodeAt(i)];
      if (escapedChar) {
        // Concat if there are ordinary characters in the middle.
        if (i > lastEscapedPos)
          escaped += rest.slice(lastEscapedPos, i);
        escaped += escapedChar;
        lastEscapedPos = i + 1;
      }
    }
    if (lastEscapedPos === 0)  // Nothing has been escaped.
      return rest;

    // There are ordinary characters at the end.
    if (lastEscapedPos < rest.length)
      escaped += rest.slice(lastEscapedPos);

    return escaped;
  }

  // Format a parsed object into a url string
  function urlFormat(urlObject, options) {
    // Ensure it's an object, and not a string url.
    // If it's an object, this is a no-op.
    // this way, you can call urlParse() on strings
    // to clean up potentially wonky urls.
    if (typeof urlObject === 'string') {
      urlObject = urlParse(urlObject);
    } else if (typeof urlObject !== 'object' || urlObject === null) {
      throw new ERR_INVALID_ARG_TYPE('urlObject',
                                     ['Object', 'string'], urlObject);
    } else if (urlObject instanceof URL) {
      let fragment = true;
      let unicode = false;
      let search = true;
      let auth = true;

      if (options) {
        validateObject(options, 'options');

        if (options.fragment != null) {
          fragment = Boolean(options.fragment);
        }

        if (options.unicode != null) {
          unicode = Boolean(options.unicode);
        }

        if (options.search != null) {
          search = Boolean(options.search);
        }

        if (options.auth != null) {
          auth = Boolean(options.auth);
        }
      }

      return formatHref(urlObject.href, fragment, unicode, search, auth);
    }

    return Url.prototype.format.call(urlObject);
  }

  // These characters do not need escaping:
  // ! - . _ ~
  // ' ( ) * :
  // digits
  // alpha (uppercase)
  // alpha (lowercase)
  const noEscapeAuth = new Int8Array([
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x00 - 0x0F
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0x10 - 0x1F
    0, 1, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, // 0x20 - 0x2F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, // 0x30 - 0x3F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x40 - 0x4F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 1, // 0x50 - 0x5F
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, // 0x60 - 0x6F
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 1, 0, // 0x70 - 0x7F
  ]);

  function format() {
    let auth = this.auth || '';
    if (auth) {
      const { encodeStr, hexTable } = querystring();
      auth = encodeStr(auth, noEscapeAuth, hexTable);
      auth += '@';
    }

    let protocol = this.protocol || '';
    if (protocol && charCodeAt.call(protocol, protocol.length - 1) !== 58 /* : */) {
      protocol += ':';
    }

    let pathname = this.pathname || '';
    let hash = this.hash || '';
    let host = '';
    let query = '';

    if (this.host) {
      host = auth + this.host;
    } else if (this.hostname) {
      host = auth + (
        indexOf.call(this.hostname, ':') !== -1 && !isIpv6Hostname(this.hostname) ?
          '[' + this.hostname + ']' :
          this.hostname
      );
      if (this.port) {
        host += ':' + this.port;
      }
    }

    if (this.query !== null && typeof this.query === 'object') {
      query = querystring().exports.stringify(this.query);
    }
    let search = this.search || (query && ('?' + query)) || '';

    if (indexOf.call(pathname, '#') !== -1 || indexOf.call(pathname, '?') !== -1) {
      let newPathname = '';
      let lastPos = 0;
      const len = pathname.length;
      for (let i = 0; i < len; i++) {
        const code = charCodeAt.call(pathname, i);
        if (code === CHAR_HASH || code === CHAR_QUESTION_MARK) {
          if (i > lastPos) {
            newPathname += slice.call(pathname, lastPos, i);
          }
          newPathname += (code === CHAR_HASH ? '%23' : '%3F');
          lastPos = i + 1;
        }
      }
      if (lastPos < len) {
        newPathname += slice.call(pathname, lastPos);
      }
      pathname = newPathname;
    }

    // Only the slashedProtocols get the //.  Not mailto:, xmpp:, etc.
    // unless they had them to begin with.
    if (this.slashes || slashedProtocol.has(protocol)) {
      if (this.slashes || host) {
        if (pathname && charCodeAt.call(pathname, 0) !== CHAR_FORWARD_SLASH)
          pathname = '/' + pathname;
        host = '//' + host;
      } else if (protocol.length >= 4 &&
                 charCodeAt.call(protocol, 0) === 102/* f */ &&
                 charCodeAt.call(protocol, 1) === 105/* i */ &&
                 charCodeAt.call(protocol, 2) === 108/* l */ &&
                 charCodeAt.call(protocol, 3) === 101/* e */) {
        host = '//';
      }
    }

    // Escape '#' in search.
    if (indexOf.call(search, '#') !== -1) {
      search = replaceAll.call(search, '#', '%23');
    }

    if (hash && charCodeAt.call(hash, 0) !== CHAR_HASH) {
      hash = '#' + hash;
    }
    if (search && charCodeAt.call(search, 0) !== CHAR_QUESTION_MARK) {
      search = '?' + search;
    }

    return protocol + host + pathname + search + hash;
  }

  function urlResolve(source, relative) {
    return urlParse(source, false, true).resolve(relative);
  }

  function resolve(relative) {
    return this.resolveObject(urlParse(relative, false, true)).format();
  }

  function urlResolveObject(source, relative) {
    if (!source) return relative;
    return urlParse(source, false, true).resolveObject(relative);
  }

  function resolveObject(relative) {
    if (typeof relative === 'string') {
      const rel = new Url();
      rel.parse(relative, false, true);
      relative = rel;
    }

    const result = new Url();
    Object.assign(result, this);

    // Hash is always overridden, no matter what.
    // even href="" will remove it.
    result.hash = relative.hash;

    // If the relative url is empty, then there's nothing left to do here.
    if (relative.href === '') {
      result.href = result.format();
      return result;
    }

    // Hrefs like //foo/bar always cut to the protocol.
    if (relative.slashes && !relative.protocol) {
      // Take everything except the protocol from relative
      const relativeWithoutProtocol = Object.keys(relative).reduce((acc, key) => {
        if (key !== 'protocol') {
          acc[key] = relative[key];
        }
        return acc;
      }, {});
      Object.assign(result, relativeWithoutProtocol);

      // urlParse appends trailing / to urls like http://www.example.com
      if (slashedProtocol.has(result.protocol) &&
          result.hostname && !result.pathname) {
        result.path = result.pathname = '/';
      }

      result.href = result.format();
      return result;
    }

    if (relative.protocol && relative.protocol !== result.protocol) {
      // If it's a known url protocol, then changing
      // the protocol does weird things
      // first, if it's not file:, then we MUST have a host,
      // and if there was a path
      // to begin with, then we MUST have a path.
      // if it is file:, then the host is dropped,
      // because that's known to be hostless.
      // anything else is assumed to be absolute.
      if (!slashedProtocol.has(relative.protocol)) {
        Object.assign(result, relative);
        result.href = result.format();
        return result;
      }

      result.protocol = relative.protocol;
      if (!relative.host &&
          !/^file:?$/.test(relative.protocol) &&
          !hostlessProtocol.has(relative.protocol)) {
        const relPath = (relative.pathname || '').split('/');
        while (relPath.length && !(relative.host = relPath.shift()));
        relative.host ||= '';
        relative.hostname ||= '';
        if (relPath[0] !== '') relPath.unshift('');
        if (relPath.length < 2) relPath.unshift('');
        result.pathname = relPath.join('/');
      } else {
        result.pathname = relative.pathname;
      }
      result.search = relative.search;
      result.query = relative.query;
      result.host = relative.host || '';
      result.auth = relative.auth;
      result.hostname = relative.hostname || relative.host;
      result.port = relative.port;
      // To support http.request
      if (result.pathname || result.search) {
        const p = result.pathname || '';
        const s = result.search || '';
        result.path = p + s;
      }
      result.slashes ||= relative.slashes;
      result.href = result.format();
      return result;
    }

    const isSourceAbs = (result.pathname && result.pathname.charAt(0) === '/');
    const isRelAbs = (
      relative.host || (relative.pathname && relative.pathname.charAt(0) === '/')
    );
    let mustEndAbs = (isRelAbs || isSourceAbs ||
                      (result.host && relative.pathname));
    const removeAllDots = mustEndAbs;
    let srcPath = (result.pathname && result.pathname.split('/')) || [];
    const relPath = (relative.pathname && relative.pathname.split('/')) || [];
    const noLeadingSlashes = result.protocol &&
        !slashedProtocol.has(result.protocol);

    // If the url is a non-slashed url, then relative
    // links like ../.. should be able
    // to crawl up to the hostname, as well.  This is strange.
    // result.protocol has already been set by now.
    // Later on, put the first path part into the host field.
    if (noLeadingSlashes) {
      result.hostname = '';
      result.port = null;
      if (result.host) {
        if (srcPath[0] === '') srcPath[0] = result.host;
        else srcPath.unshift(result.host);
      }
      result.host = '';
      if (relative.protocol) {
        relative.hostname = null;
        relative.port = null;
        result.auth = null;
        if (relative.host) {
          if (relPath[0] === '') relPath[0] = relative.host;
          else relPath.unshift(relative.host);
        }
        relative.host = null;
      }
      mustEndAbs &&= (relPath[0] === '' || srcPath[0] === '');
    }

    if (isRelAbs) {
      // it's absolute.
      if (relative.host || relative.host === '') {
        if (result.host !== relative.host) result.auth = null;
        result.host = relative.host;
        result.port = relative.port;
      }
      if (relative.hostname || relative.hostname === '') {
        if (result.hostname !== relative.hostname) result.auth = null;
        result.hostname = relative.hostname;
      }
      result.search = relative.search;
      result.query = relative.query;
      srcPath = relPath;
      // Fall through to the dot-handling below.
    } else if (relPath.length) {
      // it's relative
      // throw away the existing file, and take the new path instead.
      srcPath ||= [];
      srcPath.pop();
      srcPath = srcPath.concat(relPath);
      result.search = relative.search;
      result.query = relative.query;
    } else if (relative.search !== null && relative.search !== undefined) {
      // Just pull out the search.
      // like href='?foo'.
      // Put this after the other two cases because it simplifies the booleans
      if (noLeadingSlashes) {
        result.hostname = result.host = srcPath.shift();
        // Occasionally the auth can get stuck only in host.
        // This especially happens in cases like
        // url.resolveObject('mailto:local1@domain1', 'local2@domain2')
        const authInHost =
          result.host && result.host.indexOf('@') > 0 && result.host.split('@');
        if (authInHost) {
          result.auth = authInHost.shift();
          result.host = result.hostname = authInHost.shift();
        }
      }
      result.search = relative.search;
      result.query = relative.query;
      // To support http.request
      if (result.pathname !== null || result.search !== null) {
        result.path = (result.pathname ? result.pathname : '') +
                      (result.search ? result.search : '');
      }
      result.href = result.format();
      return result;
    }

    if (!srcPath.length) {
      // No path at all. All other things were already handled above.
      result.pathname = null;
      // To support http.request
      if (result.search) {
        result.path = '/' + result.search;
      } else {
        result.path = null;
      }
      result.href = result.format();
      return result;
    }

    // If a url ENDs in . or .., then it must get a trailing slash.
    // however, if it ends in anything else non-slashy,
    // then it must NOT get a trailing slash.
    let last = srcPath[srcPath.length - 1];
    const hasTrailingSlash = (
      ((result.host || relative.host || srcPath.length > 1) &&
      (last === '.' || last === '..')) || last === '');

    // Strip single dots, resolve double dots to parent dir
    // if the path tries to go above the root, `up` ends up > 0
    let up = 0;
    for (let i = srcPath.length - 1; i >= 0; i--) {
      last = srcPath[i];
      if (last === '.') {
        spliceOne(srcPath, i);
      } else if (last === '..') {
        spliceOne(srcPath, i);
        up++;
      } else if (up) {
        spliceOne(srcPath, i);
        up--;
      }
    }

    // If the path is allowed to go above the root, restore leading ..s
    if (!mustEndAbs && !removeAllDots) {
      while (up--) {
        srcPath.unshift('..');
      }
    }

    if (mustEndAbs && srcPath[0] !== '' &&
        (!srcPath[0] || srcPath[0].charAt(0) !== '/')) {
      srcPath.unshift('');
    }

    if (hasTrailingSlash && srcPath.join('/').at(-1) !== '/') {
      srcPath.push('');
    }

    const isAbsolute = srcPath[0] === '' ||
        (srcPath[0] && srcPath[0].charAt(0) === '/');

    // put the host back
    if (noLeadingSlashes) {
      result.hostname =
        result.host = isAbsolute ? '' : srcPath.length ? srcPath.shift() : '';
      // Occasionally the auth can get stuck only in host.
      // This especially happens in cases like
      // url.resolveObject('mailto:local1@domain1', 'local2@domain2')
      const authInHost = result.host && result.host.indexOf('@') > 0 ?
        result.host.split('@') : false;
      if (authInHost) {
        result.auth = authInHost.shift();
        result.host = result.hostname = authInHost.shift();
      }
    }

    mustEndAbs ||= (result.host && srcPath.length);

    if (mustEndAbs && !isAbsolute) {
      srcPath.unshift('');
    }

    if (!srcPath.length) {
      result.pathname = null;
      result.path = null;
    } else {
      result.pathname = srcPath.join('/');
    }

    // To support request.http
    if (result.pathname !== null || result.search !== null) {
      result.path = (result.pathname ? result.pathname : '') +
                    (result.search ? result.search : '');
    }
    result.auth = relative.auth || result.auth;
    result.slashes ||= relative.slashes;
    result.href = result.format();
    return result;
  }

  function parseHost() {
    let host = this.host;
    let port = portPattern.exec(host);
    if (port) {
      port = port[0];
      if (port !== ':') {
        this.port = port.slice(1);
      }
      host = host.slice(0, host.length - port.length);
    }
    if (host) this.hostname = host;
  }

  return {
    Url,
    urlParse,
    urlResolve,
    urlResolveObject,
    urlFormat,
    fileURLToPathBuffer,
    parse,
    format,
    resolve,
    resolveObject,
    parseHost,
  };
})
