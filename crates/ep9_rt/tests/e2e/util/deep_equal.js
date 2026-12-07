// util.isDeepStrictEqual (node's lib/internal/util/comparisons.js, kStrict).
const { isDeepStrictEqual: eq } = require('util');
const cases = [
  [1, 1], [1, '1'], [NaN, NaN], [0, -0], [-0, -0], [null, undefined],
  [{ a: 1 }, { a: 1 }], [{ a: 1 }, { a: 1, b: undefined }], [{ a: [1, { b: 2 }] }, { a: [1, { b: 2 }] }],
  [[1, 2], [2, 1]], [[1, , 3], [1, undefined, 3]], [[1, , 3], [1, , 3]],
  [new Date(0), new Date(0)], [new Date(0), new Date(1)], [new Date(NaN), new Date(NaN)],
  [/a/g, /a/g], [/a/g, /a/i], [Object.assign(/a/, { lastIndex: 1 }), /a/],
  [new Map([[1, { a: 1 }]]), new Map([[1, { a: 1 }]])], [new Map([[{}, 1]]), new Map([[{}, 1]])],
  [new Map([[1, 2]]), new Map([[1, 3]])], [new Set([1, { a: 1 }]), new Set([{ a: 1 }, 1])],
  [new Set([1, 2]), new Set([1, 3])], [new Set([[1], [2]]), new Set([[2], [1]])],
  [new Uint8Array([1, 2]), new Uint8Array([1, 2])], [new Uint8Array([1, 2]), new Int8Array([1, 2])],
  [new Float64Array([NaN]), new Float64Array([NaN])], [new Float32Array([0]), new Float32Array([-0])],
  [new ArrayBuffer(2), new ArrayBuffer(2)], [new ArrayBuffer(2), new ArrayBuffer(3)],
  [new DataView(new ArrayBuffer(2)), new DataView(new ArrayBuffer(2))],
  [new Number(1), new Number(1)], [new Number(1), new Number(2)], [new String('a'), 'a'],
  [Object(1n), Object(1n)], [Object(Symbol.iterator), Object(Symbol.iterator)],
  [new Error('a'), new Error('a')], [new Error('a'), new TypeError('a')], [new Error('a'), new Error('b')],
  [new Error('a', { cause: 1 }), new Error('a', { cause: 1 })], [new Error('a', { cause: 1 }), new Error('a')],
  [Object.create(null), {}], [Object.create(null), Object.create(null)],
  [{ [Symbol.for('s')]: 1 }, { [Symbol.for('s')]: 1 }], [{ [Symbol('s')]: 1 }, { [Symbol('s')]: 1 }],
  [[1, 2], Object.assign([1, 2], { x: 1 })], [function () {}, function () {}],
  [Promise.resolve(), Promise.resolve()], [new WeakMap(), new WeakMap()],
  [{ href: 'a', protocol: 'b' }, { href: 'a', protocol: 'b' }],
  [(function () { return arguments; })(1), [1]], [{ 0: 1, length: 1 }, [1]],
];
for (const [a, b] of cases) {
  console.log(eq(a, b), eq(b, a));
}
class A { constructor() { this.x = 1; } }
class B { constructor() { this.x = 1; } }
console.log(eq(new A(), new A()), eq(new A(), new B()), eq(new A(), new B(), true), eq(new A(), { x: 1 }, true));
const c1 = { a: 1 };
c1.self = c1;
const c2 = { a: 1 };
c2.self = c2;
const c3 = { a: 1, self: { a: 1 } };
console.log(eq(c1, c2), eq(c1, c3));
const l1 = [];
l1.push(l1);
const l2 = [];
l2.push(l2);
console.log(eq(l1, l2));
const shared = { s: 1 };
console.log(eq({ a: shared, b: shared }, { a: { s: 1 }, b: { s: 1 } }));
const m1 = new Map();
m1.set('m', m1);
const m2 = new Map();
m2.set('m', m2);
console.log(eq(m1, m2));
let reads = 0;
const getter = { get g() { reads++; return 1; } };
console.log(eq(getter, { g: 1 }), reads);
console.log(eq(new Set([null]), new Set([null])), eq(new Map([[null, 1]]), new Map([[null, 1]])));
// The view check is the VM's (node's primordial ArrayBufferIsView): a later change of
// ArrayBuffer.isView does not make 2 different DataViews equal.
const realIsView = ArrayBuffer.isView;
ArrayBuffer.isView = () => false;
console.log(eq(new DataView(new Uint8Array([1]).buffer), new DataView(new Uint8Array([2]).buffer)));
ArrayBuffer.isView = realIsView;
// A view of a detached buffer has no bytes (node reads it so): no throw.
const detached = (T, n) => {
  const v = new T(n);
  v.buffer.transfer();
  return v;
};
console.log(eq(detached(Uint8Array, 4), detached(Uint8Array, 4)), eq(detached(Float64Array, 2), detached(Float64Array, 2)));
console.log(eq(detached(Uint8Array, 4), new Uint8Array(0)), eq(detached(Uint8Array, 4), new Uint8Array(1)));
const da = detached(Uint8Array, 2);
da.x = 1;
const db = detached(Uint8Array, 2);
db.x = 2;
console.log(eq(da, db), eq(new Uint8Array(0), new Uint8Array(0)));
