// The posix row "All of the 16-bit UTF-16 chars" of node v24.22.1
// test/parallel/test-url-pathtofileurl.js (MIT; THIRD-PARTY-LICENSE, "Node.js"): a path of the
// code units 0 to 0x7FFE through node:url pathToFileURL, as node's test runs it (posix). It is
// out of tests/e2e/web/test-url-pathtofileurl.js: under --gc-stress (a collection before each
// allocation) its 0x7FFF strings took minutes in a debug run. Plain mode only (tests/e2e.rs,
// url_path_of_all_16_bit_chars). The Windows form of the same path is checked here too (a
// backslash is a separator there).
'use strict';
const assert = require('../e2e/web/usp/assert');
const url = require('url');

const alphabet = String.fromCharCode(...Array.from({ length: 26 }, (_, i) => 'a'.charCodeAt() + i));
const row = {
  path: `/${Array.from({ length: 0x7FFF }, (_, i) => String.fromCharCode(i)).join('')}`,
  expected: `file:///${
    Array.from({ length: 0x21 }, (_, i) => `%${i.toString(16).toUpperCase().padStart(2, '0')}`).join('')
  }!%22%23$%25&'()*+,-./0123456789:;%3C=%3E%3F@${
    alphabet.toUpperCase()
  }%5B%5C%5D%5E_%60${alphabet}%7B%7C%7D%7E%7F${
    Array.from({ length: 0x800 - 0x80 }, (_, i) => `%${
      (Math.floor((i - 0x80) / 0x40) + 0xC4).toString(16).toUpperCase()
    }%${
      ((i % 0x40) + 0x80).toString(16).toUpperCase()
    }`).join('')
  }${
    Array.from({ length: 0x7FFF - 0x800 }, (_, i) => i + 0x800).map((i) => `%E${
      (i >> 12).toString(16).toUpperCase()
    }%${
      (((i >> 6) % 0x40) + 0x80).toString(16).toUpperCase()
    }%${
      ((i % 0x40) + 0x80).toString(16).toUpperCase()
    }`).join('')
  }`,
};

const posix = url.pathToFileURL(row.path, { windows: false }).href;
assert.strictEqual(posix, row.expected);
print('posix', posix.length);
// Windows: the path starts with a backslash after the root ('/' + 0x5C...); path.win32.resolve
// makes each backslash a separator, so only the length and the ends are printed.
const win = url.pathToFileURL(`C:${row.path}`, { windows: true }).href;
print('windows', win.length, win.slice(0, 20), win.slice(-12));
