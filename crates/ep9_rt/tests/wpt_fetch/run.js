// One WPT fetch test file (fetch/api/headers, request or response: *.any.js) with WPT's own
// testharness.js, on the Headers, Request and Response of the runtime that runs this file
// (R40 W2-1, an info run: tests/wpt_fetch.rs runs it in ep9rt and node). The steps are those of
// tests/urlpattern/wpt.js (node's test/common/wpt/worker.js steps in one thread; MIT;
// THIRD-PARTY-LICENSE, "Node.js"): self, GLOBAL,
// location, testharness.js by vm.runInThisContext, the result and completion callbacks, then the
// META scripts (a path from the WPT root or from the folder of the test) and the test file.
// Arguments: the WPT checkout (third_party/wpt-fetch) and the test path under it, such as
// fetch/api/headers/headers-basic.any.js. It prints "result <status> <name>" per test (0 is
// PASS) and "done <harness status> <tests> <results>"; "done timeout" after 60 s.
'use strict';
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const out = typeof print === 'function' ? print : console.log;

const [root, file] = process.argv.slice(2);
const dir = path.dirname(path.join(root, file));
const read = (p) => fs.readFileSync(p, 'utf8');

globalThis.self = globalThis;
globalThis.GLOBAL = {
  isWindow() { return false; },
  isShadowRealm() { return false; },
};
globalThis.require = require;
vm.runInThisContext(`globalThis.Window = Object.getPrototypeOf(globalThis).constructor;
globalThis.location = new URL(${JSON.stringify(`http://wpt/${file.replace(/\.js$/, '.html')}`)});`);
vm.runInThisContext(read(path.join(root, 'resources/testharness.js')), { filename: 'testharness.js' });

let results = 0;
add_result_callback((result) => {
  results++;
  out(`result ${result.status} ${result.name}${result.status === 0 ? '' : ` | ${result.message}`}`);
});
const timer = setTimeout(() => {
  out('done timeout');
  process.exit(0);
}, 60000);
add_completion_callback((tests, status) => {
  clearTimeout(timer);
  out(`done ${status.status} ${tests.length} ${results}`);
});

const test = read(path.join(root, file));
const scripts = (test.match(/\/\/ META: script=.+/g) || []).map((m) => m.slice('// META: script='.length).trim());
for (const s of scripts) {
  const p = s.startsWith('/') ? path.join(root, s) : path.join(dir, s);
  vm.runInThisContext(read(p), { filename: s });
}
vm.runInThisContext(test, { filename: file });
