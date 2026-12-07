// Ported from node v26.14.0 test/parallel/test-events-uncaught-exception-stack.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
'use strict';
const common = require('./lib/common');
const assert = require('./lib/assert');
const EventEmitter = require('events');

// Tests that the error stack where the exception was thrown is *not* appended.

process.on('uncaughtException', common.mustCall((err) => {
  const [firstLine, ...lines] = err.stack.split('\n');
  assert.strictEqual(firstLine, 'Error');
  for (const line of lines) {
    assert.match(line, /^ {4}at/);
  }
}));

new EventEmitter().emit('error', new Error());
