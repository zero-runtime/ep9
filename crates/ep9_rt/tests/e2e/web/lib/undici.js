// The undici record of node (MessageEvent, createFastMessageEvent) for the programs that test
// the hooks of piece P3 PORT. node gives it with --expose-internals (the program's
// `// node-flag: --expose-internals` directive); ep9rt keeps its port in
// K.mods['ep9:message_event'] (made at the first read of the global MessageEvent), which also
// has `setMessagePort` (ep9 only: node's MessagePort is its own).
'use strict';
const K = globalThis[Symbol.for('ep9.rt')];
if (K !== undefined) {
  void globalThis.MessageEvent;
  module.exports = K.mods['ep9:message_event'];
} else {
  module.exports = require('internal/deps/undici/undici');
}
