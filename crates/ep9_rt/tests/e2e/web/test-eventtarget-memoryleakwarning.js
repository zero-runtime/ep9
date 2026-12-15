// Ported from node v26.14.0 test/parallel/test-eventtarget-memoryleakwarning.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// ep9 changes: no MessageChannel blocks (piece P3 PORT) and no AbortController blocks (map M4
// W7), and their 3 warnings; no block of weak listeners that a GC drops (ep9's GC keeps the
// newest objects of a turn: the weak listeners stay, so the warning comes).
'use strict';
const common = require('./lib/common');
const {
  setMaxListeners,
  EventEmitter,
} = require('events');
const assert = require('./lib/assert');

common.expectWarning({
  MaxListenersExceededWarning: [
    ['Possible EventTarget memory leak detected. 3 foo listeners added to ' +
        'EventTarget. MaxListeners is 2. Use events.setMaxListeners() ' +
     'to increase limit'],
  ],
});


{
  const et = new EventTarget();
  setMaxListeners(2, et);
  et.addEventListener('foo', () => {});
  et.addEventListener('foo', () => {});
  et.addEventListener('foo', () => {});
}

{
  // No warning emitted because prior limit was only for that
  // one EventTarget.
  const et = new EventTarget();
  et.addEventListener('foo', () => {});
  et.addEventListener('foo', () => {});
  et.addEventListener('foo', () => {});
}

{
  // It works for EventEmitters also
  const ee = new EventEmitter();
  setMaxListeners(2, ee);
  assert.strictEqual(ee.getMaxListeners(), 2);
}

