// stress-every: 10
// node:vm under import (map M4 W8): the default export and every named export.
import vm, {
  Script, createContext, createScript, runInContext, runInNewContext, runInThisContext, isContext, compileFunction, constants,
} from 'node:vm';
import * as ns from 'vm';
const named = { Script, createContext, createScript, runInContext, runInNewContext, runInThisContext, isContext, compileFunction, constants };
print(typeof vm, ns.default === vm, Object.entries(named).every(([k, v]) => v === vm[k] && v === ns[k]));
print(Object.keys(vm).filter((k) => k !== 'measureMemory' && (!(k in ns) || ns[k] !== vm[k])).join() || 'all');
const ctx = createContext({ a: 1 });
print(isContext(ctx), runInContext('a + 1', ctx), runInNewContext('b * 2', { b: 4 }));
print(new Script('6 * 7').runInThisContext(), createScript('2 + 3').runInThisContext(), runInThisContext('9'), compileFunction('return 1')(), typeof constants.DONT_CONTEXTIFY);
// measureMemory is not built (node/vm/mod.rs).
print(Object.keys(ns).filter((k) => k !== 'measureMemory').sort().join());
