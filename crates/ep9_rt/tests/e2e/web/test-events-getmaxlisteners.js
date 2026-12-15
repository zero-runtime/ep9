// Ported from node v26.14.0 test/parallel/test-events-getmaxlisteners.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no AbortController block (map M4 W7).
'use strict';

require('./lib/common');
const assert = require('./lib/assert');
const { getMaxListeners, EventEmitter, defaultMaxListeners, setMaxListeners } = require('node:events');

{
  const ee = new EventEmitter();
  assert.strictEqual(getMaxListeners(ee), defaultMaxListeners);
  setMaxListeners(101, ee);
  assert.strictEqual(getMaxListeners(ee), 101);
}

{
  const et = new EventTarget();
  assert.strictEqual(getMaxListeners(et), defaultMaxListeners);
  setMaxListeners(101, et);
  assert.strictEqual(getMaxListeners(et), 101);
}

