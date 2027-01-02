'use strict';
// One way to end for each name: `../ends.js` starts this file once for each.
const { test, describe, it, before, after } = require('node:test');
const assert = require('node:assert');

const mode = process.argv[2];
process.on('exit', (code) => { console.log('exit event', code, process.exitCode); });

const ways = {
  'passes': () => { test('a', () => {}); },
  'fails': () => { test('a', () => { assert.strictEqual(1, 2); }); },
  'exit code of the program': () => { test('a', () => {}); process.exitCode = 5; },
  'exit in a test': () => {
    test('a', (t) => { t.after(() => { console.log('no'); }); process.exit(3); });
    test('b', () => { console.log('no'); });
  },
  'throw at the top': () => { test('a', () => {}); throw new Error('top'); },
  'throw in a timer': () => {
    test('a', async () => {
      setImmediate(() => { throw new Error('in a callback'); });
      await new Promise(() => {});
    });
    test('b', () => {});
  },
  'rejection that nobody has': () => {
    test('a', () => { Promise.reject(new Error('rejected')); return new Promise(() => {}); });
  },
  'throw behind the end': () => {
    test('a', () => { setImmediate(() => { throw new Error('too late'); }); });
    test('b', () => new Promise((resolve) => { setImmediate(() => { setImmediate(resolve); }); }));
  },
  'subtest behind the end': () => {
    let first;
    test('a', (t) => { first = t; });
    test('b', () => { first.test('c', () => { console.log('no'); }).then(() => { console.log('then'); }); });
  },
  'timeout': () => { test('a', { timeout: 1 }, () => new Promise(() => {})); test('b', () => {}); },
  'suite timeout': () => {
    describe('a', { timeout: 1 }, () => { it('b', () => new Promise(() => {})); it('c', () => {}); });
  },
  'abort in the middle': () => {
    const controller = new AbortController();
    test('a', { signal: controller.signal }, async (t) => {
      t.signal.addEventListener('abort', () => { console.log('signal', t.signal.aborted); });
      controller.abort();
      await new Promise(() => {});
    });
  },
  'only hooks': () => { before(() => { console.log('before'); }); after(() => { console.log('after'); }); },
  'after hook throws': () => { after(() => { throw new Error('in after'); }); test('a', () => {}); },
  'listeners are gone': () => {
    const names = ['uncaughtException', 'unhandledRejection', 'beforeExit'];
    const count = () => names.map((name) => process.listenerCount(name)).join();
    test('a', () => { console.log(count()); });
    process.on('exit', () => { console.log(count()); });
  },
  'many at a time': () => {
    let now = 0;
    let most = 0;
    describe('a', { concurrency: 3 }, () => {
      for (let i = 0; i < 40; i++) {
        it(`${i}`, async () => {
          most = Math.max(most, ++now);
          await new Promise((resolve) => { setImmediate(resolve); });
          now--;
        });
      }
      after(() => { console.log('most', most); });
    });
  },
};

if (mode === undefined) module.exports = Object.keys(ways);
else ways[mode]();
