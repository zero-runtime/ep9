// The 369 cases of WPT's urlpattern/resources/urlpatterntestdata.json on the URLPattern of the
// runtime that runs this file (research 38 phase U6c; tests/urlpattern.rs runs it in ep9rt and
// node). runTests below is a copy of WPT urlpattern/resources/urlpatterntests.js (BSD-3-Clause;
// THIRD-PARTY-LICENSE, "web-platform-tests"; the copy in node v24.22.1's test/fixtures/wpt, WPT
// commit 4832db47614f5f48cc57374cbf5c1f70937fad48), with no change. The harness is ep9's own
// small stand-in for testharness.js: test(fn, name) runs fn at once and prints "<i> pass" or
// "<i> FAIL <message>" for the i-th case; assert_equals, assert_throws_js and
// assert_object_equals are copies of their testharness.js steps (same_value, the constructor
// and name check of an error, the 2 key walks of check_equal) that throw on the first
// difference. The data file is the first program argument (the copy of the ada-url checkout:
// it is the same file as node's fixture and WPT's); the last line is "cases <n>" (all the cases
// of the file, run or not).
'use strict';
const fs = require('fs');
const out = typeof print === 'function' ? print : console.log;

class AssertionError extends Error {}

function same_value(x, y) {
  if (y !== y) return x !== x;
  if (x === 0 && y === 0) return 1 / x === 1 / y;
  return x === y;
}

function show(v) {
  if (typeof v === 'string') return JSON.stringify(v);
  if (typeof v === 'object' && v !== null) {
    try {
      return JSON.stringify(v);
    } catch {
      return String(v);
    }
  }
  return String(v);
}

function assert_equals(actual, expected, description) {
  if (!same_value(actual, expected)) {
    throw new AssertionError(`${description}: expected ${show(expected)} but got ${show(actual)}`);
  }
}

function assert_throws_js(constructor, func, description) {
  let thrown = false;
  try {
    func();
  } catch (e) {
    thrown = true;
    if (typeof e !== 'object' || e === null || e.constructor !== constructor || e.name !== constructor.name) {
      throw new AssertionError(`${description}: threw ${show(e)}, expected ${constructor.name}`);
    }
  }
  if (!thrown) throw new AssertionError(`${description}: did not throw`);
}

function assert_object_equals(actual, expected, description) {
  if (typeof actual !== 'object' || actual === null) {
    throw new AssertionError(`${description}: value is ${show(actual)}, expected object`);
  }
  function check_equal(actual, expected, stack) {
    stack.push(actual);
    let p;
    for (p in actual) {
      if (!expected.hasOwnProperty(p)) throw new AssertionError(`${description}: unexpected property ${p}`);
      if (typeof actual[p] === 'object' && actual[p] !== null) {
        if (stack.indexOf(actual[p]) === -1) check_equal(actual[p], expected[p], stack);
      } else if (!same_value(actual[p], expected[p])) {
        throw new AssertionError(`${description}: property ${p} expected ${show(expected[p])} got ${show(actual[p])}`);
      }
    }
    for (p in expected) {
      if (!actual.hasOwnProperty(p)) throw new AssertionError(`${description}: expected property ${p} missing`);
    }
    stack.pop();
  }
  check_equal(actual, expected, []);
}

// The second argument n (optional) runs every n-th case only (the --gc-stress leg).
const stride = Number(process.argv[3] || 1);
let index = 0;
function test(fn, name) {
  const i = index++;
  if (i % stride !== 0) return;
  try {
    fn();
    out(`${i} pass`);
  } catch (e) {
    out(`${i} FAIL ${e && e.message} (${name})`);
  }
}

// ---- WPT urlpattern/resources/urlpatterntests.js (runTests) ----
const kComponents = [
  'protocol',
  'username',
  'password',
  'hostname',
  'port',
  'password',
  'pathname',
  'search',
  'hash',
];

function runTests(data) {
  for (let entry of data) {
    test(function() {
      if (entry.expected_obj === 'error') {
        assert_throws_js(TypeError, _ => new URLPattern(...entry.pattern),
                         'URLPattern() constructor');
        return;
      }

      const pattern = new URLPattern(...entry.pattern);

      // If the expected_obj property is not present we will automatically
      // fill it with the most likely expected values.
      entry.expected_obj = entry.expected_obj || {};

      // The compiled URLPattern object should have a property for each
      // component exposing the compiled pattern string.
      for (let component of kComponents) {
        // If the test case explicitly provides an expected pattern string,
        // then use that.  This is necessary in cases where the original
        // construction pattern gets canonicalized, etc.
        let expected = entry.expected_obj[component];

        // If there is no explicit expected pattern string, then compute
        // the expected value based on the URLPattern constructor args.
        if (expected == undefined) {
          // First determine if there is a baseURL present in the pattern
          // input.  A baseURL can be the source for many component patterns.
          let baseURL = null;
          if (entry.pattern.length > 0 && entry.pattern[0].baseURL) {
            baseURL = new URL(entry.pattern[0].baseURL);
          } else if (entry.pattern.length > 1 &&
                     typeof entry.pattern[1] === 'string') {
            baseURL = new URL(entry.pattern[1]);
          }

          const EARLIER_COMPONENTS = {
            protocol: [],
            hostname: ["protocol"],
            port: ["protocol", "hostname"],
            username: [],
            password: [],
            pathname: ["protocol", "hostname", "port"],
            search: ["protocol", "hostname", "port", "pathname"],
            hash: ["protocol", "hostname", "port", "pathname", "search"],
          };

          // We automatically populate the expected pattern string using
          // the following options in priority order:
          //
          //  1. If the original input explicitly provided a pattern, then
          //     echo that back as the expected value.
          //  2. If an "earlier" component is specified, then a wildcard
          //     will be used rather than inheriting from the base URL.
          //  3. If the baseURL exists and provides a component value then
          //     use that for the expected pattern.
          //  4. Otherwise fall back on the default pattern of `*` for an
          //     empty component pattern.
          //
          // Note that username and password are never inherited, and will only
          // need to match if explicitly specified.
          if (entry.exactly_empty_components &&
              entry.exactly_empty_components.includes(component)) {
            expected = '';
          } else if (typeof entry.pattern[0] === 'object' &&
              entry.pattern[0][component]) {
            expected = entry.pattern[0][component];
          } else if (typeof entry.pattern[0] === 'object' &&
              EARLIER_COMPONENTS[component].some(c => c in entry.pattern[0])) {
            expected = '*';
          } else if (baseURL && component !== 'username' && component !== 'password') {
            let base_value = baseURL[component];
            // Unfortunately some URL() getters include separator chars; e.g.
            // the trailing `:` for the protocol.  Strip those off if necessary.
            if (component === 'protocol')
              base_value = base_value.substring(0, base_value.length - 1);
            else if (component === 'search' || component === 'hash')
              base_value = base_value.substring(1, base_value.length);
            expected = base_value;
          } else {
            expected = '*';
          }
        }

        // Finally, assert that the compiled object property matches the
        // expected property.
        assert_equals(pattern[component], expected,
                      `compiled pattern property '${component}'`);
      }

      if (entry.expected_match === 'error') {
        assert_throws_js(TypeError, _ => pattern.test(...entry.inputs),
                         'test() result');
        assert_throws_js(TypeError, _ => pattern.exec(...entry.inputs),
                         'exec() result');
        return;
      }

      // First, validate the test() method by converting the expected result to
      // a truthy value.
      assert_equals(pattern.test(...entry.inputs), !!entry.expected_match,
                    'test() result');

      // Next, start validating the exec() method.
      const exec_result = pattern.exec(...entry.inputs);

      // On a failed match exec() returns null.
      if (!entry.expected_match || typeof entry.expected_match !== "object") {
        assert_equals(exec_result, entry.expected_match, 'exec() failed match result');
        return;
      }

      if (!entry.expected_match.inputs)
        entry.expected_match.inputs = entry.inputs;

      // Next verify the result.input is correct.  This may be a structured
      // URLPatternInit dictionary object or a URL string.
      assert_equals(exec_result.inputs.length,
                    entry.expected_match.inputs.length,
                    'exec() result.inputs.length');
      for (let i = 0; i < exec_result.inputs.length; ++i) {
        const input = exec_result.inputs[i];
        const expected_input = entry.expected_match.inputs[i];
        if (typeof input === 'string') {
          assert_equals(input, expected_input, `exec() result.inputs[${i}]`);
          continue;
        }
        for (let component of kComponents) {
          assert_equals(input[component], expected_input[component],
                        `exec() result.inputs[${i}][${component}]`);
        }
      }

      // Next we will compare the URLPatternComponentResult for each of these
      // expected components.
      for (let component of kComponents) {
        let expected_obj = entry.expected_match[component];

        // If the test expectations don't include a component object, then
        // we auto-generate one.  This is convenient for the many cases
        // where the pattern has a default wildcard or empty string pattern
        // for a component and the input is essentially empty.
        if (!expected_obj) {
          expected_obj = { input: '', groups: {} };

          // Next, we must treat default wildcards differently than empty string
          // patterns.  The wildcard results in a capture group, but the empty
          // string pattern does not.  The expectation object must list which
          // components should be empty instead of wildcards in
          // |exactly_empty_components|.
          if (!entry.exactly_empty_components ||
              !entry.exactly_empty_components.includes(component)) {
            expected_obj.groups['0'] = '';
          }
        }
        // JSON does not allow us to use undefined directly, so the data file
        // contains null instead.  Translate to the expected undefined value
        // here.
        for (const key in expected_obj.groups) {
          if (expected_obj.groups[key] === null) {
            expected_obj.groups[key] = undefined;
          }
        }
        assert_object_equals(exec_result[component], expected_obj,
                             `exec() result for ${component}`);
      }
    }, `Pattern: ${JSON.stringify(entry.pattern)} ` +
       `Inputs: ${JSON.stringify(entry.inputs)}`);
  }
}

// ---- end of the copy ----

runTests(JSON.parse(fs.readFileSync(process.argv[2], 'utf8')));
out(`cases ${index}`);
