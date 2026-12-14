// Copied from WPT urlpattern/urlpattern-constructor.any.js (BSD-3-Clause; THIRD-PARTY-LICENSE,
// "web-platform-tests"; node v24.22.1's test/fixtures/wpt copy, WPT commit
// 4832db47614f5f48cc57374cbf5c1f70937fad48), one of the WPT urlpattern files that node runs
// (research 38 phase U6c). ep9: the harness names come from tests/e2e/web/usp/testharness.js.
// No input is in a K7 class (crates/ep9_url/PORT.md, "The K7 lines"). Rows out: none.
'use strict';
const { test, assert_true, assert_false, assert_implements, assert_throws_js } = require('./usp/testharness');

// META: global=window,worker
test(() => {
  assert_throws_js(TypeError, () => { new URLPattern(new URL('https://example.org/%(')); } );
  assert_throws_js(TypeError, () => { new URLPattern(new URL('https://example.org/%((')); } );
  assert_throws_js(TypeError, () => { new URLPattern('(\\'); } );
}, `Test unclosed token`);

test(() => {
  new URLPattern(undefined, undefined);
}, `Test constructor with undefined`);
