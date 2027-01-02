'use strict';
// What a test can ask of its context: `../context.js` runs this file.
const { test, describe, it, suite, before, getTestContext, assert: registry } = require('node:test');
const path = require('node:path');

const say = globalThis.say;
const fails = async (f) => {
  try { say('no error', await f()); } catch (e) { say(e.name, e.code, e.message, e.cause?.message ?? ''); }
};
registry.register('isOdd', function(n) { say('register', this === undefined || typeof this); if (n % 2 === 0) throw new Error(`${n} is even`); });
for (const args of [[1, () => {}], ['a', 1], []]) fails(() => registry.register(...args));

describe('outer', { tags: ['Slow', 'db'] }, () => {
  say('suite', getTestContext()?.name);
  before((t) => { say('before', t.name, getTestContext().name); });
  test('members', { tags: ['one'] }, async (t) => {
    say(t.name, t.fullName, path.basename(t.filePath), t.signal.aborted, t.passed, t.error, t.attempt, t.tags);
    say(Object.keys(t), Object.getOwnPropertyNames(Object.getPrototypeOf(t)).sort());
    say(getTestContext() === t, getTestContext().name);
    await new Promise((resolve) => { setImmediate(resolve); });
    say(getTestContext().name);
    await t.test('child', (t) => { say(t.fullName, getTestContext().name, t.tags); });
    say(getTestContext().name);
    t.after((t) => { say('after', t.name, t.passed, t.error); });
    t.assert.isOdd(3);
    await fails(() => t.assert.isOdd(2));
    say(Object.keys(t.assert).sort());
    fails(() => t.assert.strictEqual(1, 2));
  });
});
say('top', getTestContext());

test('waitFor', async (t) => {
  let n = 0;
  say(await t.waitFor(() => { if (++n < 3) throw new Error('not yet'); return n; }, { interval: 1 }));
  say(await t.waitFor(async () => 'async'));
  await fails(() => t.waitFor(() => { throw new Error('never'); }, { interval: 1, timeout: 5 }));
  await fails(() => t.waitFor(1));
  await fails(() => t.waitFor(() => {}, 1));
  await fails(() => t.waitFor(() => {}, { interval: 'a' }));
  await fails(() => t.waitFor(() => {}, { timeout: -1 }));
});
test('plan', async (t) => {
  fails(() => t.plan('a'));
  fails(() => t.plan(1, { wait: 'a' }));
  t.plan(2, { wait: true });
  fails(() => t.plan(1));
  setImmediate(() => { t.assert.ok(1); setImmediate(() => { t.assert.ok(1); say('the last of the plan'); }); });
});
test('plan with subtests', (t) => { t.plan(1); t.test('counts', () => {}); });
test('wrong arguments', async (t) => {
  await fails(() => t.test('x', { timeout: 'a' }, () => {}));
  await fails(() => t.test('x', { concurrency: 0 }, () => {}));
  await fails(() => t.test('x', { concurrency: 'a' }, () => {}));
  await fails(() => t.test('x', { signal: 1 }, () => {}));
  await fails(() => t.test('x', { tags: 1 }, () => {}));
  for (const name of ['before', 'after', 'beforeEach', 'afterEach']) await fails(() => t[name](1));
  await fails(() => t.diagnostic(Symbol('s')));
  await fails(() => Object.getPrototypeOf(t).diagnostic.call({}, 'a'));
});
suite('hooks', () => {
  let n = 0;
  const { beforeEach, afterEach, after } = require('node:test');
  beforeEach((t, done) => { say('beforeEach', t.name); setImmediate(done); });
  afterEach(async (t) => { say('afterEach', t.name, t.passed, t.error?.cause?.message); });
  after((s) => { say('after', s.name, n); });
  it('good', () => { n++; });
  it('bad', () => { n++; throw new Error('the reason'); });
  it('not run', { skip: true }, () => { n++; });
});
