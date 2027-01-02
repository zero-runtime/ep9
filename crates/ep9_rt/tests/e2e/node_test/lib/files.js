'use strict';
// A file of tests in a process of its own: `../processes.js` gives the way in an argument.
const { test, describe, it, mock } = require('node:test');

const way = process.argv[2];
console.log('out of', way);
if (way === 'plain') {
  console.error('err', process.env.NODE_TEST_CONTEXT, process.env.NODE_TEST_WORKER_ID, process.env.OWN, process.cwd() === __dirname);
  describe('suite', () => {
    it('a', (t) => { t.diagnostic('a note'); console.log('in a'); });
    it('b', { skip: 'no' }, () => {});
  });
  test('value', () => { throw Object.assign(new TypeError('with members'), { code: 'X', list: [1, { a: 2 }] }); });
  test('cause', () => { throw new Error('outer', { cause: new Error('inner') }); });
  test('data', { todo: true }, async (t) => { await t.test('below', () => { mock.fn()(); }); });
}
if (way === 'exit') { test('a', () => {}); test('b', () => { process.exit(4); }); }
if (way === 'throw') throw new Error('at the top');
if (way === 'nothing') console.log('no test');
if (way === 'for ever') { test('a', () => {}); setInterval(() => {}, 1000); }
if (way === 'signal') { test('a', () => { process.kill(process.pid, 'SIGKILL'); return new Promise(() => {}); }); }
// (no test: where its events would begin in the pieces that the other process reads is luck)
if (way === 'bytes') process.stdout.write(Buffer.from([0xff, 0x0f, 0, 0, 0, 2, 0x41, 0x0a]));
