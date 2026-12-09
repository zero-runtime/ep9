// util.inspect options: depth, showHidden, colors, compact, breakLength, sorted, getters,
// numericSeparator, maxArrayLength, maxStringLength, the legacy arguments and defaultOptions.
const util = require('util');
const insp = util.inspect;
const deep = { a: { b: { c: { d: { e: 1 } } } } };
console.log(insp(deep), insp(deep, { depth: 0 }), insp(deep, { depth: null }));
console.log(insp(deep, { depth: Infinity }), insp(deep, false, 1), insp(deep, undefined, 3));
console.log(insp([[[[1]]]], { depth: -1 }), insp({}, { depth: -1 }), insp([], { depth: -1 }));
const hidden = Object.defineProperty({ v: 1 }, 'h', { value: 2, enumerable: false });
console.log(insp(hidden), insp(hidden, { showHidden: true }), insp(hidden, true));
console.log(insp([1, 2], { showHidden: true }));
console.log(insp({ s: 'str', n: 1, b: true, u: undefined, z: null, sy: Symbol('s'), bi: 1n }, { colors: true }));
// (No RegExp with colors here: node v26 colors the parts of a RegExp, node v24 does not.)
console.log(insp([new Date(0), () => {}, [1]], { colors: true }));
console.log(insp('x', true, 2, true));
const wide = { alpha: 'aaaaaaaaaa', beta: 'bbbbbbbbbb', gamma: 'cccccccccc', delta: { e: 1, f: [1, 2, 3] } };
console.log(insp(wide, { compact: false }));
console.log(insp(wide, { compact: true }));
console.log(insp(wide, { compact: 1 }));
console.log(insp(wide, { breakLength: Infinity }));
console.log(insp(wide, { breakLength: 40 }));
console.log(insp(wide, { compact: true, breakLength: 30 }));
console.log(insp({ c: 3, a: 1, b: 2, [Symbol('z')]: 0 }, { sorted: true }));
console.log(insp({ c: 3, a: 1, b: 2 }, { sorted: (x, y) => (x < y ? 1 : -1) }));
console.log(insp(new Map([['b', 1], ['a', 2]]), { sorted: true }), insp(new Set([3, 1, 2]), { sorted: true }));
const acc = {
  get num() { return 42; },
  get obj() { return { x: [1] }; },
  get nul() { return null; },
  get bad() { throw new Error('boom'); },
  set only(v) {},
  get both() { return 'b'; },
  set both(v) {},
};
console.log(insp(acc));
const accNoThrow = { get num() { return 42; }, get obj() { return { x: [1] }; }, get nul() { return null; }, set only(v) {}, get both() { return 'b'; }, set both(v) {} };
console.log(insp(accNoThrow, { getters: true }));
console.log(insp(accNoThrow, { getters: 'get' }));
console.log(insp(accNoThrow, { getters: 'set' }));
const thrower = { get bad() { const e = new Error('boom'); e.stack = 'Error: boom'; throw e; } };
console.log(insp(thrower, { getters: true }));
console.log(insp([123456789, 0.123456, -1234.5678, 1e21, 12345678901234567890n, -0], { numericSeparator: true }));
console.log(insp(Array.from({ length: 120 }, (_, i) => i)));
console.log(insp([1, 2, 3, 4, 5], { maxArrayLength: 2 }), insp([1, 2], { maxArrayLength: 0 }));
console.log(insp(new Set([1, 2, 3]), { maxArrayLength: 1 }), insp(new Map([[1, 2], [3, 4]]), { maxArrayLength: 1 }));
console.log(insp(new Uint8Array(10), { maxArrayLength: 3 }), insp([1, 2, 3], { maxArrayLength: null }));
console.log(insp('a'.repeat(30), { maxStringLength: 4 }), insp('abc', { maxStringLength: 2 }), insp('ab', { maxStringLength: null }));
console.log(insp(['x'.repeat(20)], { maxStringLength: 1 }));
const lines = 'first line of text\nsecond line of text\nthird line of the text';
console.log(insp(lines), insp({ k: lines }));
console.log(insp(lines, { compact: true }), insp(lines, { breakLength: Infinity }));
console.log(insp('short\nlines'));
console.log(insp(Array.from({ length: 30 }, (_, i) => i * 100)));
console.log(insp(Array.from({ length: 26 }, (_, i) => String.fromCharCode(97 + i).repeat(i % 5 + 1))));
console.log(insp(Array.from({ length: 10 }, (_, i) => ({ i }))));
const saved = { ...util.inspect.defaultOptions };
util.inspect.defaultOptions = { depth: 0, compact: false };
console.log(insp(deep));
console.log(deep);
console.log(util.format('%O', deep));
util.inspect.defaultOptions = saved;
console.log(insp(deep));
try {
  util.inspect.defaultOptions = null;
} catch (e) {
  console.log(e.code, e.message);
}
try {
  util.inspect.defaultOptions = [];
} catch (e) {
  console.log(e.code, e.message);
}
console.log(Object.isSealed(util.inspect.defaultOptions));
const opts = { depth: 1, custom1: 'kept' };
console.log(insp({ a: { b: { c: 1 } } }, opts));
// getters: one try holds the getter call and the format of its value, so a custom inspect
// function of the value that throws gives the `<Inspection threw (...)>` form too.
const throwsOn = (v) => ({ [util.inspect.custom]() { throw v; } });
const frameless = new Error('inner');
frameless.stack = 'Error: inner';
console.log(insp({ a: 1, get g() { return throwsOn(frameless); }, b: 2 }, { getters: true }));
console.log(insp({ get g() { return throwsOn(7); }, set g(v) {} }, { getters: true }));
console.log(insp({ get g() { return throwsOn({ code: 1 }); } }, { getters: 'get' }));
try {
  insp(throwsOn(frameless));
} catch (e) {
  console.log('direct', e === frameless);
}
// sorted: node's ArrayPrototypeSort, not Array.prototype.sort at the call.
const realSort = Array.prototype.sort;
let sortCalls = 0;
Array.prototype.sort = function () { sortCalls++; return this; };
console.log(insp({ b: 1, a: 2, c: 3 }, { sorted: (x, y) => (x < y ? 1 : -1) }), sortCalls);
Array.prototype.sort = realSort;
