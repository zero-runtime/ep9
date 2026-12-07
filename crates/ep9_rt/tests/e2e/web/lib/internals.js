// The record of node's lib/internal/event_target.js for the programs that test its internal
// parts (NodeEventTarget, defineEventHandler, kWeakHandler, kTrustEvent, ...). node gives it
// with --expose-internals (the program's `// node-flag: --expose-internals` directive); ep9rt
// keeps its port of the same record in K.mods['ep9:event_target'], made at the first read of
// a global of the file.
'use strict';
const K = globalThis[Symbol.for('ep9.rt')];
if (K !== undefined) {
  void globalThis.EventTarget;
  module.exports = K.mods['ep9:event_target'];
} else {
  module.exports = require('internal/event_target');
}
