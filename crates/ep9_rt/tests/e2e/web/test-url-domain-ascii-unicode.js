// Ported from node v24.22.1 test/parallel/test-url-domain-ascii-unicode.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9: the require paths (tests/e2e/web/usp/; test of usp/test.js for node:test's).
// Rows out: none. The ASCII part of 5 domains of the data is example here (node: real .com,
// .org and .museum domains); each IDN label and its xn-- form are node's.
'use strict';

const { hasIntl } = require('./usp/common');

const assert = require('./usp/assert');
const { domainToASCII, domainToUnicode } = require('node:url');
const { test } = require('./usp/test');

const domainWithASCII = [
  ['ıíd', 'xn--d-iga7r'],
  ['يٴ', 'xn--mhb8f'],
  ['www.ϧƽəʐ.example', 'www.xn--cja62apfr6c.example'],
  ['новини.example', 'xn--b1amarcd.example'],
  ['名がドメイン.example', 'xn--v8jxj3d1dzdz08w.example'],
  ['افغانستا.icom.example', 'xn--mgbaal8b0b9b2b.icom.example'],
  ['الجزائر.icom.fake', 'xn--lgbbat1ad8j.icom.fake'],
  ['भारत.example', 'xn--h2brj9c.example'],
];

test('domainToASCII and domainToUnicode', { skip: !hasIntl }, () => {
  for (const [domain, ascii] of domainWithASCII) {
    const domainConvertedToASCII = domainToASCII(domain);
    assert.strictEqual(domainConvertedToASCII, ascii);
    const asciiConvertedToUnicode = domainToUnicode(ascii);
    assert.strictEqual(asciiConvertedToUnicode, domain);
  }
});
