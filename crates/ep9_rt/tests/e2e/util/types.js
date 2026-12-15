// util.types: each check against a set of values.
const util = require('util');
const types = require('util/types');
function* gen() {}
async function* agen() {}
const values = {
  args: (function () { return arguments; })(1, 2),
  strictArgs: (function () { 'use strict'; return arguments; })(),
  fakeArgs: { length: 0, callee: () => {} },
  arrayBuffer: new ArrayBuffer(4),
  shared: new SharedArrayBuffer(4),
  asyncFn: async () => {},
  asyncMethod: { async m() {} }.m,
  asyncNamedAsync: { async async() {} }.async,
  methodNamedAsync: { async() {} }.async,
  asyncGenFn: agen,
  genFn: gen,
  genMethod: { *g() {} }.g,
  plainFn: function () {},
  arrow: () => {},
  cls: class {},
  bound: (async () => {}).bind(null),
  native: Math.max,
  bigintObj: Object(1n),
  boolObj: new Boolean(true),
  numObj: new Number(1),
  strObj: new String('s'),
  symObj: Object(Symbol('s')),
  date: new Date(),
  genObj: gen(),
  agenObj: agen(),
  map: new Map(),
  mapIter: new Map().entries(),
  set: new Set(),
  setIter: new Set().values(),
  error: new Error('e'),
  typeErr: new TypeError('t'),
  fakeErr: Object.create(Error.prototype),
  promise: Promise.resolve(),
  thenable: { then() {} },
  proxy: new Proxy({}, {}),
  proxyFn: new Proxy(function () {}, {}),
  regexp: /x/,
  weakMap: new WeakMap(),
  weakSet: new WeakSet(),
  u8: new Uint8Array(1),
  u8c: new Uint8ClampedArray(1),
  i16: new Int16Array(1),
  f16: typeof Float16Array === 'function' ? new Float16Array(1) : new Float32Array(1),
  f64: new Float64Array(1),
  b64: new BigInt64Array(1),
  bu64: new BigUint64Array(1),
  dataView: new DataView(new ArrayBuffer(1)),
  plain: {},
  array: [],
  nul: null,
  num: 1,
  str: 's',
  sym: Symbol('s'),
};
for (const name of Object.keys(types)) {
  const hits = Object.keys(values).filter((k) => types[name](values[k]));
  console.log(name, hits.join(' '));
}
console.log(types.isAsyncFunction(), types.isDate(), types.isProxy(new Proxy(new Date(), {})), types.isDate(new Proxy(new Date(), {})));
class MyDate extends Date {}
class MyPromise extends Promise {}
console.log(types.isDate(new MyDate()), types.isPromise(MyPromise.resolve()), types.isNativeError(new (class extends TypeError {})()));
console.log(util.types.isUint8Array(Object.create(Uint8Array.prototype)), types.isTypedArray(new DataView(new ArrayBuffer(1))));
// A proxy on the prototype chain: the check runs no trap (node runs no user code) and is false.
let traps = 0;
const trapProto = new Proxy({}, { getPrototypeOf() { traps++; return null; } });
console.log(types.isGeneratorObject(Object.create(trapProto)), types.isGeneratorObject(Object.create(Object.create(trapProto))), traps);
console.log(types.isGeneratorObject(Object.create(new Proxy(gen(), {}))), types.isGeneratorObject(gen()), traps);
