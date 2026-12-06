// Ported from node v26.14.0 test/parallel/test-event-emitter-symbols.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
'use strict';

const common = require('./lib/common');
const EventEmitter = require('events');
const assert = require('./lib/assert');

const ee = new EventEmitter();
const foo = Symbol('foo');
const listener = common.mustCall();

ee.on(foo, listener);
assert.deepStrictEqual(ee.listeners(foo), [listener]);

ee.emit(foo);

ee.removeAllListeners();
assert.deepStrictEqual(ee.listeners(foo), []);

ee.on(foo, listener);
assert.deepStrictEqual(ee.listeners(foo), [listener]);

ee.removeListener(foo, listener);
assert.deepStrictEqual(ee.listeners(foo), []);
