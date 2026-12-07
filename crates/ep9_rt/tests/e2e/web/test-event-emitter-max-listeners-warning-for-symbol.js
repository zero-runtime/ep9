// Ported from node v26.14.0 test/parallel/test-event-emitter-max-listeners-warning-for-symbol.js (MIT; THIRD-PARTY-LICENSE, "Node.js").
// The flag suppresses stderr output but the warning event will still emit
'use strict';

const common = require('./lib/common');
const events = require('events');
const assert = require('./lib/assert');

const symbol = Symbol('symbol');

const e = new events.EventEmitter();
e.setMaxListeners(1);

process.on('warning', common.mustCall((warning) => {
  assert.ok(warning instanceof Error);
  assert.strictEqual(warning.name, 'MaxListenersExceededWarning');
  assert.strictEqual(warning.emitter, e);
  assert.strictEqual(warning.count, 2);
  assert.strictEqual(warning.type, symbol);
  assert.ok(warning.message.includes(
    '2 Symbol(symbol) listeners added to [EventEmitter]. MaxListeners is 1.'));
}));

e.on(symbol, () => {});
e.on(symbol, () => {});
