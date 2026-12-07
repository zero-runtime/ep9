// The byte goldens of the clone writer (src/clone/tests.rs, `node_goldens`): node's V8
// serializer bytes, version 15, for one value of each tag. Run with node 24 (the e2e reference
// node), from crates/ep9_rt:
//
//   node src/clone/goldens.cjs > src/clone/goldens.txt
//
// Each line: an expression, a tab, the hex of `writeHeader(); writeValue(value)`. The base
// v8.Serializer writes views with V8's own tags (no node host objects) and, with
// _getSharedArrayBufferId, a SharedArrayBuffer as index 0: the forms ep9 writes. An error's
// stack is set to 'S' (stack text differs between engines).
'use strict';
const v8 = require('v8');

const cases = [
  'undefined',
  'null',
  'true',
  'false',
  '0',
  '1',
  '-1',
  '2 ** 30',
  '2 ** 31 - 1',
  '-(2 ** 31)',
  '2 ** 31',
  '1.5',
  '-0',
  'NaN',
  '-Infinity',
  "''",
  "'ab'",
  "'\\u00e9'",
  "'a\\u20ac'",
  "'\\ud800'",
  "['a\\u20ac']",
  "({ k: 'a\\u20ac' })",
  '0n',
  '1n',
  '-1n',
  '2n ** 64n',
  '-(2n ** 64n) - 5n',
  '10n ** 30n',
  '({})',
  '({ a: 1 })',
  "({ 1: 'a', b: 2, 0: 'z' })",
  "({ 2147483647: 1, 2147483648: 2, 4294967294: 3, 4294967295: 4, '01': 5 })",
  "(() => { const o = { a: 1 }; Object.defineProperty(o, 'h', { value: 2, enumerable: false }); o[Symbol('s')] = 3; return o; })()",
  '(() => { const o = { a: 1 }; o.self = o; return o; })()',
  '(() => { const x = { v: 1 }; return [x, x, { x }]; })()',
  '[]',
  '[1, 2]',
  '[1, , 3]',
  '[1.5, 2]',
  "[1, 'a', 2.5]",
  '(() => { const a = [1]; a.x = 2; return a; })()',
  '(() => { const a = []; a[5] = 1; a.k = 2; return a; })()',
  'Object.freeze([1, 2])',
  "(() => { const a = [1, 2]; Object.defineProperty(a, 0, { get() { return 5; }, enumerable: true }); return a; })()",
  '(() => { const a = [1, 2, 3]; Object.defineProperty(a, 1, { enumerable: false }); return a; })()',
  '(() => { const a = [1, 2]; Object.defineProperty(a, 0, { writable: false }); return a; })()',
  'new Date(0)',
  'new Date(NaN)',
  'new Date(8.64e15)',
  '/a/gimsuy',
  '/x/dv',
  '/a\\/b[/]c/g',
  "new RegExp('a/b\\n')",
  "new RegExp('')",
  'new Number(2)',
  'new Number(-0)',
  "new String('s')",
  "new String('\\u20ac')",
  'new Boolean(true)',
  'new Boolean(false)',
  'Object(5n)',
  'new Map([[1, 2]])',
  "new Map([[{}, 'o'], ['k', [1]]])",
  "new Set(['a'])",
  '(() => { const k = {}; return new Set([k, k, 1]); })()',
  'new ArrayBuffer(2)',
  'new Uint8Array([1, 2, 3, 4, 5]).buffer',
  'new ArrayBuffer(2, { maxByteLength: 4 })',
  'new Uint8Array([1, 2])',
  'new Int8Array([-1])',
  'new Uint8ClampedArray([300])',
  'new Int16Array([-2])',
  'new Uint16Array([2])',
  'new Int32Array([-3])',
  'new Uint32Array([3])',
  'new BigInt64Array([-1n])',
  'new BigUint64Array([1n])',
  'new Float16Array([1.5])',
  'new Float32Array([1.5])',
  'new Float64Array([1.5])',
  'new DataView(new ArrayBuffer(4), 1, 2)',
  'new Uint8Array(new ArrayBuffer(4, { maxByteLength: 8 }))',
  'new Uint8Array(new ArrayBuffer(4, { maxByteLength: 8 }), 0, 2)',
  'new DataView(new ArrayBuffer(4, { maxByteLength: 8 }))',
  '(() => { const b = new ArrayBuffer(8); return { x: new Uint8Array(b, 2), y: new DataView(b) }; })()',
  'new SharedArrayBuffer(2)',
  "(() => { const e = new Error('m'); e.stack = 'S'; return e; })()",
  "(() => { const e = new RangeError('m'); e.stack = 'S'; return e; })()",
  "(() => { const e = new EvalError('m'); e.stack = 'S'; return e; })()",
  "(() => { const e = new ReferenceError('m'); e.stack = 'S'; return e; })()",
  "(() => { const e = new SyntaxError('m'); e.stack = 'S'; return e; })()",
  "(() => { const e = new TypeError('m'); e.stack = 'S'; return e; })()",
  "(() => { const e = new URIError('m'); e.stack = 'S'; return e; })()",
  "(() => { const e = new Error('m', { cause: 1 }); e.stack = 'S'; return e; })()",
  "(() => { const e = new Error('m'); e.cause = e; e.stack = 'S'; return e; })()",
  "(() => { const e = new Error(); e.stack = 5; return e; })()",
  "(() => { const e = new TypeError('m'); e.name = 'Foo'; e.stack = 'S'; return e; })()",
];

function raw(v) {
  const s = new v8.Serializer();
  s._getSharedArrayBufferId = () => 0;
  s.writeHeader();
  s.writeValue(v);
  return s.releaseBuffer().toString('hex');
}

for (const c of cases) {
  const v = (0, eval)(`(${c})`);
  process.stdout.write(`${c}\t${raw(v)}\n`);
}
