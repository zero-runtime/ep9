// Ported from node v24.22.1 test/parallel/test-url-invalid-file-url-path-input.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/).
// Rows out: none.
'use strict';

// This tests that url.fileURLToPath() throws ERR_INVALID_FILE_URL_PATH
// for invalid file URL paths along with the input property.

const { isWindows } = require('./usp/common');
const assert = require('./usp/assert');
const url = require('url');

const inputs = [];

if (isWindows) {
  inputs.push('file:///C:/a%2F/', 'file:///C:/a%5C/', 'file:///?:/');
} else {
  inputs.push('file:///a%2F/');
}

for (const input of inputs) {
  assert.throws(() => url.fileURLToPath(input), (err) => {
    assert.strictEqual(err.code, 'ERR_INVALID_FILE_URL_PATH');
    assert(err.input instanceof URL);
    assert.strictEqual(err.input.href, input);
    return true;
  });
}
