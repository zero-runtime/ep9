// util.debuglog / util.debug with NODE_DEBUG unset: a logger that writes nothing and is not
// enabled; the callback form gets the real function at the first call.
const util = require('util');
const log = util.debuglog('e2etest');
console.log(typeof log, log.enabled, util.debug === util.debuglog);
log('not written %d', 1);
const log2 = util.debuglog('e2etest2', (fn) => {
  console.log('callback', typeof fn, fn.enabled, Object.keys(fn));
});
log2('first call');
log2('second call');
console.log(Object.getOwnPropertyDescriptor(log, 'enabled').enumerable);
