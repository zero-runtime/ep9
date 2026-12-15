// The node side of the ep9_rt e2e programs (tests/e2e.rs, expected_outputs_match_node):
//
//   node --require tests/node_driver.cjs <file.js | file.mjs | file.cjs>
//
// Plain node runs the file as its main entry (RT call R5, stage 3: plain node is the one
// reference; the driver has no rule of its own). This preload adds only the 2 test globals of
// ep9rt that node does not have:
// - print(...args): the arguments as strings, joined by a space, then a newline, to stdout (a
//   symbol prints as Symbol(desc)), as crates/ep9_cli/tests/node_driver.cjs.
// - gc(): nothing; node's own gc() when a program runs node with --expose-gc (the e2e
//   directive `node-flag: --expose-gc`).
'use strict';
const fs = require('fs');

globalThis.print = function print(...args) {
  const text = (a) => (typeof a === 'symbol' ? String(a) : `${a}`);
  fs.writeSync(1, args.map(text).join(' ') + '\n');
};
if (typeof globalThis.gc !== 'function') globalThis.gc = function gc() {};
