// Wrong calls after which node itself is lost (it reads freed memory or stops): ep9 gives a status.
'use strict';
const assert = require('assert');
const { Worker, isMainThread } = require('worker_threads');
const m = require('./build/Release/misuse.node');
const [OK, INVALID_ARG, GENERIC_FAILURE, SCOPE_MISMATCH] = [0, 1, 9, 13];
if (!process.versions.ep9) return;
if (!isMainThread) return m.saveEnv();

assert.deepStrictEqual(m.oldHandles(), [INVALID_ARG, SCOPE_MISMATCH, SCOPE_MISMATCH, INVALID_ARG, INVALID_ARG, INVALID_ARG,
  OK, 12 /* escape called twice */, INVALID_ARG, OK]);
// (the info that it keeps had the address of the call that runs next, on the same stack)
m.keepInfo();
assert.deepStrictEqual(m.oldIds(), [OK, 1, 1, 1, 1, 1, /* deferred */ OK, 1, 1, /* info */ 1, /* context */ OK, 1,
  /* scopes */ 14, 1, OK, /* work */ 1, OK, 1, 1, 1, /* hooks */ 1, 1, /* thread-safe functions */ 1, 1, 1, 1]);
// (the version of node and of the API need no env in ep9 either, but they ask for one, as in node)
assert.deepStrictEqual(new Set(m.otherThread({})), new Set([INVALID_ARG]));
assert.deepStrictEqual(m.tooManyHandles(), [GENERIC_FAILURE]);
assert.deepStrictEqual(m.longNames(), [...Array(6).fill(GENERIC_FAILURE), OK, OK]);
new Worker(__filename).on('exit', () => {
  assert.deepStrictEqual(new Set(m.useSavedEnv({})), new Set([INVALID_ARG]));
});
