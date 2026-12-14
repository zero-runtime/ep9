// Ported from node v24.22.1 test/parallel/test-url-fileurltopath.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/; test of usp/test.js for node:test's).
// Rows out: none. The link of node's comment on the UNC row is out (a host of a firm).
'use strict';
const { isWindows } = require('./usp/common');

const { test } = require('./usp/test');
const assert = require('./usp/assert');
const url = require('node:url');

test('invalid arguments', () => {
  for (const arg of [null, undefined, 1, {}, true]) {
    assert.throws(() => url.fileURLToPath(arg), {
      code: 'ERR_INVALID_ARG_TYPE'
    });
  }
});

test('input must be a file URL', () => {
  assert.throws(() => url.fileURLToPath('https://a/b/c'), {
    code: 'ERR_INVALID_URL_SCHEME'
  });
});

test('fileURLToPath with host', () => {
  const withHost = new URL('file://host/a');

  if (isWindows) {
    assert.strictEqual(url.fileURLToPath(withHost), '\\\\host\\a');
  } else {
    assert.throws(() => url.fileURLToPath(withHost), {
      code: 'ERR_INVALID_FILE_URL_HOST'
    });
  }
});

const windowsTestCases = [
  // Lowercase ascii alpha
  { path: 'C:\\foo', fileURL: 'file:///C:/foo' },
  // Uppercase ascii alpha
  { path: 'C:\\FOO', fileURL: 'file:///C:/FOO' },
  // dir
  { path: 'C:\\dir\\foo', fileURL: 'file:///C:/dir/foo' },
  // trailing separator
  { path: 'C:\\dir\\', fileURL: 'file:///C:/dir/' },
  // dot
  { path: 'C:\\foo.mjs', fileURL: 'file:///C:/foo.mjs' },
  // space
  { path: 'C:\\foo bar', fileURL: 'file:///C:/foo%20bar' },
  // question mark
  { path: 'C:\\foo?bar', fileURL: 'file:///C:/foo%3Fbar' },
  // number sign
  { path: 'C:\\foo#bar', fileURL: 'file:///C:/foo%23bar' },
  // ampersand
  { path: 'C:\\foo&bar', fileURL: 'file:///C:/foo&bar' },
  // equals
  { path: 'C:\\foo=bar', fileURL: 'file:///C:/foo=bar' },
  // colon
  { path: 'C:\\foo:bar', fileURL: 'file:///C:/foo:bar' },
  // semicolon
  { path: 'C:\\foo;bar', fileURL: 'file:///C:/foo;bar' },
  // percent
  { path: 'C:\\foo%bar', fileURL: 'file:///C:/foo%25bar' },
  // backslash
  { path: 'C:\\foo\\bar', fileURL: 'file:///C:/foo/bar' },
  // backspace
  { path: 'C:\\foo\bbar', fileURL: 'file:///C:/foo%08bar' },
  // tab
  { path: 'C:\\foo\tbar', fileURL: 'file:///C:/foo%09bar' },
  // newline
  { path: 'C:\\foo\nbar', fileURL: 'file:///C:/foo%0Abar' },
  // carriage return
  { path: 'C:\\foo\rbar', fileURL: 'file:///C:/foo%0Dbar' },
  // latin1
  { path: 'C:\\fóóbàr', fileURL: 'file:///C:/f%C3%B3%C3%B3b%C3%A0r' },
  // Euro sign (BMP code point)
  { path: 'C:\\€', fileURL: 'file:///C:/%E2%82%AC' },
  // Rocket emoji (non-BMP code point)
  { path: 'C:\\🚀', fileURL: 'file:///C:/%F0%9F%9A%80' },
  // UNC path (node's comment links an article on file URIs in Windows here)
  { path: '\\\\nas\\My Docs\\File.doc', fileURL: 'file://nas/My%20Docs/File.doc' },
];

const posixTestCases = [
  // Lowercase ascii alpha
  { path: '/foo', fileURL: 'file:///foo' },
  // Uppercase ascii alpha
  { path: '/FOO', fileURL: 'file:///FOO' },
  // dir
  { path: '/dir/foo', fileURL: 'file:///dir/foo' },
  // trailing separator
  { path: '/dir/', fileURL: 'file:///dir/' },
  // dot
  { path: '/foo.mjs', fileURL: 'file:///foo.mjs' },
  // space
  { path: '/foo bar', fileURL: 'file:///foo%20bar' },
  // question mark
  { path: '/foo?bar', fileURL: 'file:///foo%3Fbar' },
  // number sign
  { path: '/foo#bar', fileURL: 'file:///foo%23bar' },
  // ampersand
  { path: '/foo&bar', fileURL: 'file:///foo&bar' },
  // equals
  { path: '/foo=bar', fileURL: 'file:///foo=bar' },
  // colon
  { path: '/foo:bar', fileURL: 'file:///foo:bar' },
  // semicolon
  { path: '/foo;bar', fileURL: 'file:///foo;bar' },
  // percent
  { path: '/foo%bar', fileURL: 'file:///foo%25bar' },
  // backslash
  { path: '/foo\\bar', fileURL: 'file:///foo%5Cbar' },
  // backspace
  { path: '/foo\bbar', fileURL: 'file:///foo%08bar' },
  // tab
  { path: '/foo\tbar', fileURL: 'file:///foo%09bar' },
  // newline
  { path: '/foo\nbar', fileURL: 'file:///foo%0Abar' },
  // carriage return
  { path: '/foo\rbar', fileURL: 'file:///foo%0Dbar' },
  // latin1
  { path: '/fóóbàr', fileURL: 'file:///f%C3%B3%C3%B3b%C3%A0r' },
  // Euro sign (BMP code point)
  { path: '/€', fileURL: 'file:///%E2%82%AC' },
  // Rocket emoji (non-BMP code point)
  { path: '/🚀', fileURL: 'file:///%F0%9F%9A%80' },
];

test('fileURLToPath with windows path', { skip: !isWindows }, () => {

  for (const { path, fileURL } of windowsTestCases) {
    const fromString = url.fileURLToPath(fileURL, { windows: true });
    assert.strictEqual(fromString, path);
    const fromURL = url.fileURLToPath(new URL(fileURL), { windows: true });
    assert.strictEqual(fromURL, path);
  }
});

test('fileURLToPath with posix path', { skip: isWindows }, () => {
  for (const { path, fileURL } of posixTestCases) {
    const fromString = url.fileURLToPath(fileURL, { windows: false });
    assert.strictEqual(fromString, path);
    const fromURL = url.fileURLToPath(new URL(fileURL), { windows: false });
    assert.strictEqual(fromURL, path);
  }
});

const defaultTestCases = isWindows ? windowsTestCases : posixTestCases;

test('options is null', () => {
  const whenNullActual = url.fileURLToPath(new URL(defaultTestCases[0].fileURL), null);
  assert.strictEqual(whenNullActual, defaultTestCases[0].path);
});

test('defaultTestCases', () => {
  for (const { path, fileURL } of defaultTestCases) {
    const fromString = url.fileURLToPath(fileURL);
    assert.strictEqual(fromString, path);
    const fromURL = url.fileURLToPath(new URL(fileURL));
    assert.strictEqual(fromURL, path);
  }
});
