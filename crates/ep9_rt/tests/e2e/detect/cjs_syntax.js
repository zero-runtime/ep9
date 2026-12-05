// The same package scope, CommonJS syntax: CommonJS (require, module, a top-level return).
const dep = require('./lib/cjs_dep.js');
print('cjs', typeof require, typeof module, dep.kind, require.main === module);
if (dep.kind) return;
print('never');
