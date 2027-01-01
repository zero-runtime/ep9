// The random bytes with a callback: node's request, its ids, its hooks and the store, also for a callback that throws.
'use strict';
const { AsyncLocalStorage, createHook, executionAsyncId, triggerAsyncId } = require('node:async_hooks');
const crypto = require('node:crypto');
const A = new AsyncLocalStorage();
const seen = new Map();
const events = [];
createHook({
  init(id, type, trigger) {
    if (type !== 'RANDOMBYTESREQUEST') return;
    seen.set(id, seen.size);
    events.push(`init ${seen.get(id)} ${trigger === executionAsyncId()}`);
  },
  before(id) { if (seen.has(id)) events.push(`before ${seen.get(id)}`); },
  after(id) { if (seen.has(id)) events.push(`after ${seen.get(id)}`); },
  destroy(id) { if (seen.has(id)) events.push(`destroy ${seen.get(id)}`); },
}).enable();
const top = executionAsyncId();
const calls = {
  randomBytes: (f) => crypto.randomBytes(4, f),
  pseudoRandomBytes: (f) => crypto.pseudoRandomBytes(4, f),
  randomFill: (f) => crypto.randomFill(Buffer.alloc(4), f),
  'randomFill of a part': (f) => crypto.randomFill(new Uint16Array(4), 1, 2, f),
};
const out = [];
process.on('uncaughtException', (e) => {
  out.push(`uncaught ${e.message} in ${seen.get(executionAsyncId())} ${A.getStore()}`);
});
process.on('exit', () => {
  // (the order of two requests is the one of the threads in node)
  console.log(out.sort().join('\n'));
  console.log(events.sort().join('\n'));
});
for (const [name, call] of Object.entries(calls)) {
  A.run(name, () => call((e, bytes) => {
    out.push(`${name}: ${e} ${bytes.length} in ${seen.get(executionAsyncId())} of ${triggerAsyncId() === top} ${A.getStore()}`);
  }));
}
A.run('thrown', () => crypto.randomBytes(1, () => { throw new Error('of the callback'); }));
A.run('int', () => crypto.randomInt(9, (e, n) => out.push(`int ${e} ${n < 9} ${A.getStore()}`)));
