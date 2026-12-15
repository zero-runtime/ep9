// The WPT urlpattern files that node v24.22.1 runs (its test/wpt/test-urlpattern.js and
// test/wpt/status/urlpattern.json: the 4 files urlpattern-constructor.any.js,
// urlpattern-hasregexpgroups.any.js, urlpattern.any.js and urlpattern.https.any.js; the 3
// .tentative. files are skipped there), with WPT's own testharness.js, on the URLPattern of the
// runtime that runs this file (research 38 phase U6c; tests/urlpattern.rs runs it in ep9rt and
// node). The steps are those of node's test/common/wpt/worker.js (MIT; THIRD-PARTY-LICENSE,
// "Node.js") in one thread: self, GLOBAL and a fetch of the files next to the test, the init
// script of WPTRunner (location, and globalThis.Window: pretendGlobalThisAs('Window')),
// testharness.js by vm.runInThisContext, the result and completion callbacks, then the META
// scripts and the test file. Arguments: the wpt fixture directory (node-test's
// test/fixtures/wpt) and the test file name. It prints "result <status> <name>" per test (0 is
// PASS) and "done <harness status> <tests>".
'use strict';
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const out = typeof print === 'function' ? print : console.log;

const [root, file] = process.argv.slice(2);
const dir = path.join(root, 'urlpattern');
const read = (p) => fs.readFileSync(p, 'utf8');

globalThis.self = globalThis;
globalThis.GLOBAL = {
  isWindow() { return false; },
  isShadowRealm() { return false; },
};
globalThis.require = require;
globalThis.fetch = async function fetch(name) {
  const data = read(path.join(dir, name));
  return {
    ok: true,
    json() { return JSON.parse(data); },
    text() { return data; },
  };
};
vm.runInThisContext(`globalThis.Window = Object.getPrototypeOf(globalThis).constructor;
globalThis.location = new URL(${JSON.stringify(`http://wpt/urlpattern/${file.replace(/\.js$/, '.html')}`)});`);
vm.runInThisContext(read(path.join(root, 'resources/testharness.js')), { filename: 'testharness.js' });

let results = 0;
add_result_callback((result) => {
  results++;
  out(`result ${result.status} ${result.name}${result.status === 0 ? '' : ` | ${result.message}`}`);
});
const timer = setTimeout(() => out('done timeout'), 2 ** 31 - 1);
add_completion_callback((tests, status) => {
  clearTimeout(timer);
  out(`done ${status.status} ${tests.length} ${results}`);
});

const test = read(path.join(dir, file));
const scripts = (test.match(/\/\/ META: script=.+/g) || []).map((m) => m.slice('// META: script='.length).trim());
for (const s of scripts) vm.runInThisContext(read(path.join(dir, s)), { filename: s });
vm.runInThisContext(test, { filename: file });
