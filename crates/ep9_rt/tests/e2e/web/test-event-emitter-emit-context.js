// Ported from node v26.14.0 test/parallel/test-event-emitter-emit-context.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
'use strict';
const common = require('./lib/common');
const assert = require('./lib/assert');
const EventEmitter = require('events');

// Test emit called by other context
const EE = new EventEmitter();

// Works as expected if the context has no `constructor.name`
{
  const ctx = { __proto__: null };
  assert.throws(
    () => EE.emit.call(ctx, 'error', new Error('foo')),
    common.expectsError({ name: 'Error', message: 'foo' })
  );
}

assert.strictEqual(EE.emit.call({}, 'foo'), false);
