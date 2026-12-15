// node:vm under import (map M4 W8): the default export and the named exports.
import vm, { Script, createContext, runInContext, runInNewContext, isContext, compileFunction, constants } from 'node:vm';
import * as ns from 'vm';
print(typeof vm, vm.Script === Script, ns.default === vm, ns.runInThisContext === vm.runInThisContext);
const ctx = createContext({ a: 1 });
print(isContext(ctx), runInContext('a + 1', ctx), runInNewContext('b * 2', { b: 4 }));
print(new Script('6 * 7').runInThisContext(), compileFunction('return 1')(), typeof constants.DONT_CONTEXTIFY);
// measureMemory is not built (lib/vm.js).
print(Object.keys(ns).filter((k) => k !== 'measureMemory').sort().join());
