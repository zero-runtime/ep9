// node: 24.22.1
// node:punycode and node:constants.
'use strict';
const p = require('punycode');
const show = (o) => Object.entries(Object.getOwnPropertyDescriptors(o)).map(([k, d]) =>
  [k, d.writable, d.enumerable, d.configurable, typeof d.value === 'function' ? `${d.value.name} ${d.value.length} ${typeof d.value.prototype}` : typeof d.value].join(' '));
console.log(show(p), show(p.ucs2), p.version);
const t = (f) => {
  try {
    console.log(JSON.stringify(f()));
  } catch (e) {
    console.log(`${e.name}: ${e.message}`);
  }
};
for (const v of ['mañana', '\uD83D\uDCA9-x\u0080', '\uD83D', '-', '', undefined, null, 12]) t(() => p.encode(v));
for (const v of ['maana-pta', '\x80', 'x-', '99999999', 'a!b-!', 'zzzzzz999', '', undefined]) t(() => p.decode(v));
for (const v of ['mañana.com', 'джумла@джpумлатест.bрфa', 'a。b．c｡d', 'a@b@c.ü', 12]) t(() => p.toASCII(v));
for (const v of ['xn--maana-pta.com', 'джумла@xn--p-8sbkgc5ag7bhce.xn--ba-lmcq', undefined]) t(() => p.toUnicode(v));
t(() => p.ucs2.decode('a\uD800b\uD83D\uDCA9\uDC00'));
for (const v of [[0x61, 0x1F4A9], [0x110000], 5, [1.5]]) t(() => p.ucs2.encode(v));

// The constants of node:constants are those of node:os, node:fs and node:crypto, one after the other.
const c = require('node:constants');
const os = require('os').constants;
const all = { ...os.dlopen, ...os.errno, ...os.priority, ...os.signals, ...require('fs').constants, ...require('crypto').constants };
console.log(Object.keys(c).join() === Object.keys(all).join(), Object.keys(c).every((k) => c[k] === all[k]));
console.log(Object.isFrozen(c), Object.getPrototypeOf(c) === Object.prototype, c.O_RDONLY, c.SIGINT, c.F_OK);
import('node:constants').then((n) => {
  console.log(Object.keys(n).length === Object.keys(c).length + 1, n.default === c);
  return import('punycode');
}).then((n) => console.log(Object.keys(n)));
