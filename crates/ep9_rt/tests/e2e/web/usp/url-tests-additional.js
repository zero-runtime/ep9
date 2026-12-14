// node v24.22.1 test/fixtures/url-tests-additional.js (MIT; THIRD-PARTY-LICENSE, "Node.js"): the rows of
// the ported test-whatwg-url-custom-parsing.js; the host of their URLs is example.com here.
'use strict';

// This file contains test cases not part of the WPT

module.exports = [
  {
    // surrogate pair
    'url': 'https://example.com/nodejs/\uD83D\uDE00node',
    'protocol': 'https:',
    'pathname': '/nodejs/%F0%9F%98%80node'
  },
  {
    // unpaired low surrogate
    'url': 'https://example.com/nodejs/\uD83D',
    'protocol': 'https:',
    'pathname': '/nodejs/%EF%BF%BD'
  },
  {
    // unpaired low surrogate
    'url': 'https://example.com/nodejs/\uD83Dnode',
    'protocol': 'https:',
    'pathname': '/nodejs/%EF%BF%BDnode'
  },
  {
    // unmatched high surrogate
    'url': 'https://example.com/nodejs/\uDE00',
    'protocol': 'https:',
    'pathname': '/nodejs/%EF%BF%BD'
  },
  {
    // unmatched high surrogate
    'url': 'https://example.com/nodejs/\uDE00node',
    'protocol': 'https:',
    'pathname': '/nodejs/%EF%BF%BDnode'
  }
];
