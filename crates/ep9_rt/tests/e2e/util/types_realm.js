// util.types and util.isDeepStrictEqual on values of another realm (node:vm). The exact checks
// read the kind of the object, not its prototype, so each value gives the same true checks as
// its local twin. isDeepStrictEqual compares prototypes, so a value and its local twin are not
// equal, but 2 values of the same other realm are.
// Not here: the near forms (isArgumentsObject, isGeneratorObject) on other-realm arguments and
// generator objects (route W6-HOOKS).
const util = require('util');
const vm = require('vm');
const { types } = util;
const names = Object.keys(types).filter((k) => typeof types[k] === 'function');
const ctx = vm.createContext({});
const src = [
  ['Date', 'new Date(0)'],
  ['Map', 'new Map([[1, 2]])'],
  ['Set', 'new Set([1])'],
  ['RegExp', '/a/g'],
  ['TypeError', 'new TypeError("t")'],
  ['ArrayBuffer', 'new ArrayBuffer(4)'],
  ['SharedArrayBuffer', 'new SharedArrayBuffer(4)'],
  ['Uint8Array', 'new Uint8Array(2)'],
  ['Float64Array', 'new Float64Array(1)'],
  ['DataView', 'new DataView(new ArrayBuffer(2))'],
  ['Promise', 'Promise.resolve(1)'],
  ['Number object', 'new Number(1)'],
  ['String object', 'new String("s")'],
  ['Symbol object', 'Object(Symbol("s"))'],
  ['BigInt object', 'Object(1n)'],
  ['WeakMap', 'new WeakMap()'],
  ['WeakSet', 'new WeakSet()'],
  ['Map iterator', 'new Map().entries()'],
  ['Set iterator', 'new Set().values()'],
  ['Proxy', 'new Proxy({}, {})'],
  ['async function', '(async function () {})'],
  ['generator function', '(function* () {})'],
  ['plain object', '({ a: 1 })'],
];
// One script per realm (each compile is slow under --gc-stress).
const list = `[${src.map((s) => s[1]).join(', ')}]`;
const farValues = vm.runInContext(list, ctx);
const nearValues = (0, eval)(list);
const on = (v) => names.filter((k) => types[k](v)).join(' ') || '(none)';
src.forEach(([label], i) => {
  const a = on(farValues[i]);
  const b = on(nearValues[i]);
  console.log(`${label}: ${a}${a === b ? '' : ` (local: ${b})`}`);
});
const farDate = vm.runInContext('new Date(0)', ctx);
const farArr = vm.runInContext('[1]', ctx);
const farObj = vm.runInContext('({ a: [1, { b: 2 }] })', ctx);
console.log(util.isDeepStrictEqual(farDate, new Date(0)), util.isDeepStrictEqual(farArr, [1]),
  util.isDeepStrictEqual(farObj, { a: [1, { b: 2 }] }));
console.log(util.isDeepStrictEqual(farDate, vm.runInContext('new Date(0)', ctx)),
  util.isDeepStrictEqual(farArr, vm.runInContext('[1]', ctx)),
  util.isDeepStrictEqual(farObj, vm.runInContext('({ a: [1, { b: 2 }] })', ctx)));
console.log(util.isDeepStrictEqual(farDate, vm.runInContext('new Date(1)', ctx)),
  util.isDeepStrictEqual(vm.runInContext('new Map([[1, {}]])', ctx),
    vm.runInContext('new Map([[1, {}]])', ctx)));
