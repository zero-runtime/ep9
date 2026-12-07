// util.deprecate: the wrapper warns once per code (stderr: node's emitWarning text); with
// process.noDeprecation it does not warn. It keeps the prototype chain and length.
// stderr: [DEP_E2E1] DeprecationWarning: old api
// stderr: [DEP0044] DeprecationWarning: The `util.isArray` API is deprecated.
const util = require('util');
function old(a, b) {
  return a + b;
}
const dep = util.deprecate(old, 'old api', 'DEP_E2E1');
console.log(dep(1, 2), dep(3, 4), dep.name, dep.length, Object.getPrototypeOf(dep) === old);
const dep2 = util.deprecate(() => 'second', 'same code, no second warning', 'DEP_E2E1');
console.log(dep2());
class Base {
  constructor(x) {
    this.x = x;
  }
}
const DepClass = util.deprecate(Base, 'class api', 'DEP_E2E2');
const inst = new DepClass(5);
console.log(inst instanceof Base, inst instanceof DepClass, inst.x, DepClass.prototype === Base.prototype);
const noProto = util.deprecate(function np() {}, 'np', 'DEP_E2E3', { modifyPrototype: false });
console.log(Object.getPrototypeOf(noProto) === Function.prototype, noProto.length);
process.noDeprecation = true;
const silent = util.deprecate(() => 'silent', 'never printed', 'DEP_E2E4');
console.log(silent());
process.noDeprecation = false;
for (const bad of [1, {}, null]) {
  try {
    util.deprecate(() => {}, 'm', bad);
  } catch (e) {
    console.log(e.code, e.message);
  }
}
console.log(util.isArray([]), util.isArray({}), util.isArray.name);
console.log(util._extend({ a: 1 }, { b: 2 }), util._extend({ a: 1 }, null));
