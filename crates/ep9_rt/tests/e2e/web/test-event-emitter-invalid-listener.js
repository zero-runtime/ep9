// Ported from node v26.14.0 test/parallel/test-event-emitter-invalid-listener.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
'use strict';

require('./lib/common');
const assert = require('./lib/assert');
const EventEmitter = require('events');

const eventsMethods = ['on', 'once', 'removeListener', 'prependOnceListener'];

// Verify that the listener must be a function for events methods
for (const method of eventsMethods) {
  assert.throws(() => {
    const ee = new EventEmitter();
    ee[method]('foo', null);
  }, {
    code: 'ERR_INVALID_ARG_TYPE',
    name: 'TypeError',
    message: 'The "listener" argument must be of type function. ' +
             'Received null',
  }, `event.${method}('foo', null) should throw the proper error`);
}
