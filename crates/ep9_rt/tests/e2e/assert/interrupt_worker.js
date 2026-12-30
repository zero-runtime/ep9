// Worker termination interrupts every hostile user-controlled loop in comparisons and AssertionError.
// node: 24.22.1
// stress-every: 100
'use strict';

const { Worker } = require('node:worker_threads');

const cases = [
  [
    'huge_array_proxy',
    `const { parentPort } = require('node:worker_threads');
     const util = require('node:util');
     let sent = false;
     const a = new Proxy([], {
       get(t, k) {
         if (!sent && k === '0') { sent = true; parentPort.postMessage('go'); }
         return k === 'length' ? 1e12 : 1;
       },
     });
     const b = new Proxy([], { get(t, k) { return k === 'length' ? 1e12 : 1; } });
     util.isDeepStrictEqual(a, b);`,
  ],
  [
    'infinite_set_iterator',
    `const { parentPort } = require('node:worker_threads');
     const util = require('node:util');
     let sent = false;
     class InfSet extends Set {
       get size() { return 1e9; }
       values() {
         return {
           [Symbol.iterator]() { return this; },
           next() {
             if (!sent) { sent = true; parentPort.postMessage('go'); }
             return { value: {}, done: false };
           },
         };
       }
     }
     const a = new InfSet();
     const b = new InfSet();
     util.isDeepStrictEqual(a, b);`,
  ],
  [
    'infinite_proto_chain',
    `const { parentPort } = require('node:worker_threads');
     const assert = require('node:assert');
     let sent = false;
     let head = null;
     const p = new Proxy(function () {}, {
       getPrototypeOf() {
         if (!sent) { sent = true; parentPort.postMessage('go'); }
         return head;
       },
     });
     let cur = p;
     for (let i = 0; i < 4000; i++) cur = Object.create(cur);
     head = cur;
     assert.throws(() => { throw new Error('x'); }, p);`,
  ],
  [
    'huge_details_array',
    `const { parentPort } = require('node:worker_threads');
     const assert = require('node:assert');
     let sent = false;
     const details = new Proxy({}, {
       get(_, k) {
         if (!sent && k === '0') { sent = true; parentPort.postMessage('go'); }
         return k === 'length' ? 1e12 : { message: 'm', actual: 1, expected: 2, operator: '==', stack: '' };
       },
     });
     new assert.AssertionError({ message: 'x', details });`,
  ],
  [
    'large_myers_diff',
    `const { parentPort } = require('node:worker_threads');
     process.env.FORCE_COLOR = '1';
     const assert = require('node:assert');
     const a = 'a'.repeat(12000);
     const b = 'b'.repeat(12000);
     parentPort.postMessage('go');
     new assert.AssertionError({ actual: a, expected: b, operator: 'strictEqual' });`,
  ],
];

async function runCase(name, code) {
  const w = new Worker(code, { eval: true });
  await new Promise((resolve, reject) => {
    w.once('message', resolve);
    w.once('error', reject);
  });
  const exitCode = await w.terminate();
  console.log(name, 'terminated', typeof exitCode);
}

(async () => {
  for (const [name, code] of cases) {
    await runCase(name, code);
  }
  console.log('all_terminated');
})();
