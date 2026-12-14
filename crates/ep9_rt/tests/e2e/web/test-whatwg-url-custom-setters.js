// Ported from node v24.22.1 test/parallel/test-whatwg-url-custom-setters.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/).
// Rows out: none. The host of node's data is example.com in the fixture. The
// TODO comment names no person here.
'use strict';

// Tests below are not from WPT.

const common = require('./usp/common');
if (!common.hasIntl) {
  // A handful of the tests fail when ICU is not included.
  common.skip('missing Intl');
}

const assert = require('./usp/assert');
const { test, assert_equals } = require('./usp/wpt').harness;

// TODO: we should submit these to the upstream
const additionalTestCases =
  require('./usp/url-setter-tests-additional.js');

{
  for (const attributeToBeSet in additionalTestCases) {
    if (attributeToBeSet === 'comment') {
      continue;
    }
    const testCases = additionalTestCases[attributeToBeSet];
    for (const testCase of testCases) {
      let name = `Setting <${testCase.href}>.${attributeToBeSet}` +
                 ` = "${testCase.new_value}"`;
      if ('comment' in testCase) {
        name += ` ${testCase.comment}`;
      }
      test(function() {
        const url = new URL(testCase.href);
        url[attributeToBeSet] = testCase.new_value;
        for (const attribute in testCase.expected) {
          assert_equals(url[attribute], testCase.expected[attribute]);
        }
      }, `URL: ${name}`);
    }
  }
}

// The parser can produce a serialization it rejects when parsing it back: a
// Unicode host encodes to an `xn--xn--` label that the punycode decoder turns
// down. Setters reparse `href`, so the failure must not take the process down.
// Implementations backed by ICU accept that label, and ada does too as of
// https://github.com/ada-url/idna/pull/72, so this URL round-trips once that
// lands here and the setters below apply as usual.
test(function() {
  const url = new URL('http:\u{1F600}xn-');
  const setters = {
    hostname: 'example.com',
    host: 'example.com:8080',
    protocol: 'https:',
    pathname: '/path',
    search: '?search',
    hash: '#hash',
    port: '8080',
    username: 'username',
    password: 'password',
  };

  for (const [property, value] of Object.entries(setters)) {
    url[property] = value;
    assert_equals(typeof url.href, 'string', `Setting ${property} does not crash`);
  }
}, 'URL: setting properties with an unparsable serialized URL');

{
  const url = new URL('http://example.com/');
  const obj = {
    toString() { throw new Error('toString'); },
    valueOf() { throw new Error('valueOf'); }
  };
  const sym = Symbol();
  const props = Object.getOwnPropertyDescriptors(Object.getPrototypeOf(url));
  for (const [name, { set }] of Object.entries(props)) {
    if (set) {
      assert.throws(() => url[name] = obj,
                    /^Error: toString$/,
                    `url.${name} = { toString() { throw ... } }`);
      assert.throws(() => url[name] = sym,
                    /^TypeError: Cannot convert a Symbol value to a string$/,
                    `url.${name} = ${String(sym)}`);
    }
  }
}
