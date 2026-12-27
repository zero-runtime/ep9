// stress-every: 3
// A function of node's modules makes an error and does not run the program's Error.prepareStackTrace for it: only a
// read of `stack` does.
const assert = require('node:assert');
const os = require('node:os');
const old = require('./files/node_modules/old/index.js');
const thrown = (f) => { try { f(); } catch (e) { return e; } };
const first = (e) => e.stack.split('\n')[0].replace(/: .*/, '');
const warnings = [];
process.on('warning', (w) => warnings.push(w.code));
print('first line', first(thrown(() => os.setPriority(-99999999, 0))));
let calls = 0;
Error.prepareStackTrace = (e) => { calls++; return `P ${e.name}`; };
const e = thrown(() => os.setPriority(-99999999, 0));
print('SystemError', calls, e.stack, calls);
calls = 0;
print('Buffer() in node_modules', old().length, calls);
Error.prepareStackTrace = undefined;
// An accessor there (as the package stack-chain has it): no write runs its setter.
let writes = 0;
let format = (e, sites) => `${e} ${sites.length > 0}`;
const prepare = (e, sites) => format(e, sites);
Object.defineProperty(Error, 'prepareStackTrace', {
  configurable: true,
  get: () => prepare,
  set(f) { writes++; if (f !== prepare) format = f; },
});
print('assert', thrown(() => assert(1 === 2)).code, writes, new Error('b').stack);
delete Error.prepareStackTrace;
// A program that takes Error.captureStackTrace away, or has its own.
const capture = Error.captureStackTrace;
Error.captureStackTrace = undefined;
print('no captureStackTrace', thrown(() => assert(1 === 2)).code, thrown(() => assert.strictEqual(1, 2)).code);
require('node:fs').promises.readFile('no such file').catch((e) => {
  print('fs.promises', e.code);
  Error.captureStackTrace = capture;
  setTimeout(() => print('warnings', warnings.join()), 5);
});
