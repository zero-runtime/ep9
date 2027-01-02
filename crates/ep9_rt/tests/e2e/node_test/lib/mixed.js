'use strict';
// A file of tests for `../events.js` and `../reporters.js`: each way in which a test can end that needs no time.
const { test, describe, it, before, after, beforeEach, afterEach } = require('node:test');
const assert = require('node:assert');

const log = [];
globalThis.mixedLog = log;
const fixed = (e) => { e.stack = `${e.name}: ${e.message}\n    at a fixed place`; return e; };
const turn = () => new Promise((resolve) => { setImmediate(resolve); });

before(() => { log.push('before'); });
after(() => { log.push('after'); });
beforeEach((t) => { log.push(`beforeEach ${t.name}`); });
afterEach((t) => { log.push(`afterEach ${t.name}`); });

test('sync', () => {});
test('async', async () => { await turn(); });
test('fails', () => { throw fixed(new Error('boom')); });
test('fails later', async () => { await turn(); throw fixed(new TypeError('late')); });
test('throws a text', () => { throw 'text'; }); // eslint-disable-line no-throw-literal
test('throws undefined', () => { throw undefined; }); // eslint-disable-line no-throw-literal
test('two callbacks', (t, done) => {
  done();
  try { done(); } catch (e) { log.push(e.message); }
});
test('callback error', (t, done) => { setImmediate(done, fixed(new Error('given'))); });
test('callback and promise', async (t, done) => { done(); });
test('subtests', async (t) => {
  t.beforeEach((t) => { log.push(`own beforeEach ${t.name}`); });
  t.after(() => { log.push('own after'); });
  t.diagnostic('a note');
  await t.test('one', () => {});
  await t.test('two', { skip: 'not now' }, () => {});
  await t.test('three', async (t) => { await t.test('deep', () => { throw fixed(new Error('deep')); }); });
});
test('a subtest that nobody waits for', (t) => { t.test('lost', () => turn()); });
test('aborted', { signal: AbortSignal.abort(fixed(new Error('the reason'))) }, () => {});
test('todo fails', { todo: 'later' }, () => { assert.ok(false, fixed(new Error('todo'))); });
test('expected', { expectFailure: /wanted/ }, () => { throw fixed(new Error('wanted')); });
test('expected, but passes', { expectFailure: 'a label' }, () => {});
test('plan', (t) => { t.plan(2); t.assert.ok(true); t.assert.ok(true); });
test('plan is short', (t) => { t.plan(2); t.assert.ok(true); });
test('skips itself', (t) => { t.skip('no'); });
test('<&"\'> # \\ names\nof "two" lines', () => {});
test();
describe('suite', () => {
  before(() => { log.push('suite before'); });
  after(() => { log.push('suite after'); });
  it('a', () => {});
  it.todo('b');
  describe('inner', { concurrency: 2 }, () => {
    it('slow', async () => { await turn(); await turn(); log.push('slow'); });
    it('fast', () => { log.push('fast'); });
  });
});
describe('a suite that throws', () => { it('never', () => {}); throw fixed(new Error('in the suite')); });
describe('hooks that throw', () => {
  beforeEach(() => { throw fixed(new Error('in the hook')); });
  it('a', () => { log.push('no'); });
});
describe.skip('skipped', () => { it('x', () => {}); });
