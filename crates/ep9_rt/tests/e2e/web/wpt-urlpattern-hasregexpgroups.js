// Copied from WPT urlpattern/resources/urlpattern-hasregexpgroups-tests.js, the META script of
// urlpattern-hasregexpgroups.any.js (BSD-3-Clause; THIRD-PARTY-LICENSE, "web-platform-tests";
// node v24.22.1's test/fixtures/wpt copy, WPT commit 4832db47614f5f48cc57374cbf5c1f70937fad48),
// one of the WPT urlpattern files that node runs (research 38 phase U6c). ep9: the harness names come from tests/e2e/web/usp/testharness.js.
// No input is in a K7 class (crates/ep9_url/PORT.md, "The K7 lines"). Rows out: none.
'use strict';
const { test, assert_true, assert_false, assert_implements, assert_throws_js } = require('./usp/testharness');

test(() => {
  assert_implements('hasRegExpGroups' in URLPattern.prototype, "hasRegExpGroups is not implemented");
  assert_false(new URLPattern({}).hasRegExpGroups, "match-everything pattern");
  for (let component of ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash']) {
    assert_false(new URLPattern({[component]: '*'}).hasRegExpGroups, `wildcard in ${component}`);
    assert_false(new URLPattern({[component]: ':foo'}).hasRegExpGroups, `segment wildcard  in ${component}`);
    assert_false(new URLPattern({[component]: ':foo?'}).hasRegExpGroups, `optional segment wildcard  in ${component}`);
    assert_true(new URLPattern({[component]: ':foo(hi)'}).hasRegExpGroups, `named regexp group in ${component}`);
    assert_true(new URLPattern({[component]: '(hi)'}).hasRegExpGroups, `anonymous regexp group in ${component}`);
    if (component !== 'protocol' && component !== 'port') {
      // These components are more narrow in what they accept in any case.
      assert_false(new URLPattern({[component]: 'a-{:hello}-z-*-a'}).hasRegExpGroups, `wildcards mixed in with fixed text and wildcards in ${component}`);
      assert_true(new URLPattern({[component]: 'a-(hi)-z-(lo)-a'}).hasRegExpGroups, `regexp groups mixed in with fixed text and wildcards in ${component}`);
    }
  }
  assert_false(new URLPattern({pathname: '/a/:foo/:baz?/b/*'}).hasRegExpGroups, "complex pathname with no regexp");
  assert_true(new URLPattern({pathname: '/a/:foo/:baz([a-z]+)?/b/*'}).hasRegExpGroups, "complex pathname with regexp");
}, '');
