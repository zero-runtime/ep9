// import of 2 .js files with no type: one with ES module syntax (an ES module), one with
// CommonJS syntax (its default export is module.exports).
import { where } from './lib/esm_dep.js';
import cjs from './lib/cjs_dep.js';
print(where, cjs.kind);
const again = await import('./lib/cjs_dep.js');
print(again.default === cjs);
