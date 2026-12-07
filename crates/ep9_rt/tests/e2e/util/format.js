// util.format and util.formatWithOptions (node's formatWithOptionsInternal rules).
const util = require('util');
const f = util.format;
console.log(f(), f('a'), f(1, 'b'), f('%s', 'x', 'y'), f('%s'));
console.log(f('%s', 42), f('%s', -0), f('%s', 42n), f('%s', null), f('%s', undefined));
console.log(f('%s', Symbol('s')), f('%s', () => 1), f('%s', [1, [2, [3]]]));
console.log(f('%s', { a: { b: { c: 1 } } }), f('%s', new Error('e').message));
class WithToString { toString() { return 'custom!'; } }
class Plain { constructor() { this.x = 1; } }
console.log(f('%s', new WithToString()), f('%s', new Plain()), f('%s', new Date(0)));
console.log(f('%s', Object.create(null)), f('%s', { toString() { return 'own'; } }));
console.log(f('%d', '42'), f('%d', 1.5), f('%d', -0), f('%d', 2n), f('%d', Symbol('x')), f('%d', {}));
console.log(f('%i', '42.9px'), f('%i', 3n), f('%i', Symbol('q')), f('%i', -0.5));
console.log(f('%f', '1.5e2'), f('%f', 'x'), f('%f', Symbol('q')));
console.log(f('%j', { a: [1, 'b'] }), f('%j', undefined), f('%j', 'str'));
const circular = { a: 1 };
circular.self = circular;
console.log(f('%j', circular));
console.log(f('%o', { a: [1, 2], b: () => {} }));
// (A sloppy function has own `arguments` and `caller` in V8, not in ep9: a strict one here.)
console.log(f('%o', function sf() { 'use strict'; }));
console.log(f('%O', { a: { b: { c: { d: 1 } } } }));
console.log(f('%c%s', 'color: red', 'styled'), f('%%'), f('%% %s', 'x'), f('100%'));
console.log(f('%s %s', 'only-one'), f('%x %s', 'a'), f('a', { b: 1 }, ['c']));
console.log(f('%s:%s', 'a', 'b', 'c', { d: 1 }));
console.log(f('%d', 12345678901234567890n));
console.log(util.formatWithOptions({ numericSeparator: true }, '%d %i %s', 1234567, 98765.4, 1e21));
console.log(util.formatWithOptions({ numericSeparator: true }, '%s %d', 123456789n, 1234.5678));
console.log(util.formatWithOptions({ colors: true }, '%O %s', { a: 1 }, 'plain'));
console.log(util.formatWithOptions({ compact: false }, 'x', { a: 1, b: [2] }));
console.log(util.formatWithOptions({ depth: 0 }, { a: { b: 1 } }, '%s', 'tail'));
console.log(util.formatWithOptions([], 'array %s', 'ok'));
for (const bad of [null, undefined, 1, 'str', () => {}]) {
  try {
    util.formatWithOptions(bad, 'x');
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
// The %s of an object with a built-in toString uses depth 0, compact 3 and no colors.
console.log(util.formatWithOptions({ colors: true, depth: 5 }, '%s', { a: { b: 1 } }));
console.log(util.format('%s', [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]));
// %d is node's Number(value): an object that gives a BigInt prints that BigInt as a Number.
console.log(f('%d', Object(1n)), f('%d', { valueOf() { return 2n; } }), f('%d', Object(12345678901234567890n)));
console.log(util.formatWithOptions({ numericSeparator: true }, '%d', Object(1234567n)), f('%d', [7]), f('%d', {}));
// %j after a throw of toJSON: err.name first; the message is read only for a TypeError.
const jsonThrow = (v) => ({ toJSON() { throw v; } });
const plainErr = new Error('plain');
Object.defineProperty(plainErr, 'message', { get() { throw new Error('message read'); } });
try {
  f('%j', jsonThrow(plainErr));
} catch (e) {
  console.log('%j rethrows', e === plainErr);
}
const reads = [];
const named = (name) => ({
  get name() { reads.push('name'); return name; },
  get message() { reads.push('message'); return 'm'; },
});
for (const name of ['RangeError', 'TypeError']) {
  const v = named(name);
  try {
    f('%j', jsonThrow(v));
  } catch (e) {
    console.log(name, e === v, reads.join(','));
  }
  reads.length = 0;
}
for (const v of [null, undefined]) {
  try {
    f('%j', jsonThrow(v));
  } catch (e) {
    console.log(String(v), typeof e, e instanceof TypeError);
  }
}
