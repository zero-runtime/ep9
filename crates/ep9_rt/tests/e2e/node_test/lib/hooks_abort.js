'use strict';
// Regression cases for abort during hooks and concurrent hooks with timeout / signal (`../hooks_abort.js`).
const { test, describe, it, before, beforeEach, afterEach } = require('node:test');

const log = [];
globalThis.hooksAbortLog = log;

describe('abort in beforeEach', () => {
  const ac = new AbortController();
  beforeEach(() => { log.push('be1'); ac.abort(new Error('ab-be1')); });
  afterEach(() => { log.push('ae1'); });
  it('hangs', { signal: ac.signal }, async (t) => {
    log.push(`body1:${t.signal.aborted}`);
    await new Promise(() => {});
  });
});

describe('abort in beforeEach with timeout', () => {
  const ac = new AbortController();
  beforeEach(() => { log.push('be2'); ac.abort(new Error('ab-be2')); });
  afterEach(() => { log.push('ae2'); });
  it('hangs', { signal: ac.signal, timeout: 5000 }, async (t) => {
    log.push(`body2:${t.signal.aborted}`);
    await new Promise(() => {});
  });
});

test('abort in parent before', async (t) => {
  const ac = new AbortController();
  t.before(async () => {
    await new Promise((r) => setImmediate(r));
    log.push('pbefore');
    ac.abort(new Error('ab-pbefore'));
  });
  await t.test('child', { signal: ac.signal }, async (ct) => {
    log.push(`child:${ct.signal.aborted}`);
    await new Promise(() => {});
  });
});

{
  const ac = new AbortController();
  describe('abort in suite before', { signal: ac.signal }, () => {
    before(() => { log.push('sbefore'); ac.abort(new Error('ab-suite')); });
    it('never', async () => { log.push('sbody'); await new Promise(() => {}); });
  });
}

{
  const ac = new AbortController();
  test('abort beats timeout', { timeout: 5000, signal: ac.signal }, async () => {
    setImmediate(() => ac.abort(new Error('ab-early')));
    await new Promise(() => {});
  });
}

describe('conc beforeEach timeout', { concurrency: 2 }, () => {
  let i = 0;
  beforeEach(async () => {
    if (i++ === 0) return;
    await new Promise(() => {});
  }, { timeout: 80 });
  it('fast', () => { log.push('c1-fast'); });
  it('slow', () => { log.push('c1-slow'); });
});

describe('conc beforeEach timeout reverse', { concurrency: 2 }, () => {
  let i = 0;
  beforeEach(async () => {
    if (i++ === 1) return;
    await new Promise(() => {});
  }, { timeout: 80 });
  it('slow', () => { log.push('c2-slow'); });
  it('fast', () => { log.push('c2-fast'); });
});

describe('conc afterEach timeout', { concurrency: 2 }, () => {
  let i = 0;
  afterEach(async () => {
    if (i++ === 0) return;
    await new Promise(() => {});
  }, { timeout: 80 });
  it('fast', () => {});
  it('slow', () => {});
});

describe('conc beforeEach signal', { concurrency: 2 }, () => {
  const ac = new AbortController();
  let started = 0;
  beforeEach(async () => {
    if (++started === 2) setImmediate(() => ac.abort(new Error('ab-hook')));
    await new Promise(() => {});
  }, { signal: ac.signal, timeout: 5000 });
  it('a', () => {});
  it('b', () => {});
});
