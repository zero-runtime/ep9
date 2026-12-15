// node:module: builtinModules, isBuiltin, createRequire.
const m = require('module');
print(m.isBuiltin('fs'), m.isBuiltin('node:fs'), m.isBuiltin('node:test'), m.isBuiltin('test'), m.isBuiltin('nope'));
print(m.builtinModules.includes('path'), m.builtinModules.includes('fs/promises'));
const r = m.createRequire(__filename);
print(r('./lib/value.js'), r === require, typeof r.resolve);
const r2 = m.createRequire(__dirname + '/lib/');
print(r2('./value.js'), r2.resolve('./value.js') === require.resolve('./lib/value.js'));
try {
  m.createRequire('relative/path.js');
} catch (e) {
  print(e.name, e.code);
}
print(require('node:module') === m);
