// Ported from node v26.14.0 test/parallel/test-eventtarget-once-twice.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
'use strict';
const common = require('./lib/common');
const { once } = require('events');

const et = new EventTarget();
(async function() {
  await once(et, 'foo');
  await once(et, 'foo');
})().then(common.mustCall());

et.dispatchEvent(new Event('foo'));
setImmediate(() => {
  et.dispatchEvent(new Event('foo'));
});
