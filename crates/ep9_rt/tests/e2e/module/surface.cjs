// stress-every: 6
// node: 24.22.1
// The class Module: its members, the prototype, a module object and a require function.
const Module = require('node:module');
const path = require('node:path');
const clean = (s) => String(s).replaceAll('\\\\', '\\').replaceAll(__dirname, '<dir>').replaceAll('\\', '/');
const describe = (o) => Reflect.ownKeys(o).map((key) => {
  const d = Object.getOwnPropertyDescriptor(o, key);
  const flags = (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-');
  const kind = d.get || d.set ? `${d.get?.name}|${d.set?.name}` : typeof d.value === 'function' ?
    `function ${d.value.name}/${d.value.length}` : typeof d.value;
  return `${String(key)} ${flags} ${kind}`;
});

print('typeof', typeof Module, Module.name, Module.length, Module.Module === Module);
print('module instanceof Module', module instanceof Module, module.constructor === Module);
for (const line of describe(Module).sort()) {
  print(' ', line);
}
print('prototype');
for (const line of describe(Module.prototype)) {
  print(' ', line);
}
print('module');
for (const line of describe(module)) {
  print(' ', line);
}
print(module.id, clean(module.path), clean(module.filename), module.loaded, module.children.length);
print('parent', module.parent, 'isPreloading', module.isPreloading);
const above = (list) => list.length === Module._nodeModulePaths(__dirname).length &&
  list.every((p, i) => p === Module._nodeModulePaths(__dirname)[i]);
print('paths', above(module.paths), clean(module.paths[0]));

print('require');
// (The two are built-in functions here: they have no `prototype`.)
const shown = (o) => describe(o).filter((line) => !line.startsWith('prototype'));
for (const line of shown(require)) {
  print(' ', line);
}
for (const line of shown(require.resolve)) {
  print('  resolve:', line);
}
print('main', require.main === module, 'cache', require.cache === Module._cache,
      'extensions', require.extensions === Module._extensions);
print(Object.keys(require.cache).map(clean).filter((name) => !name.endsWith('node_driver.cjs')).join());
print('extensions', Object.keys(Module._extensions).join(), Object.getPrototypeOf(Module._extensions));

const child = require('./lib/child.cjs');
print('child', child.parent === module, child.id === child.filename, child.loaded, child.main === module);
print('children', module.children.length, module.children[0] === child);
require('./lib/child.cjs');
print('children', module.children.length);
print('keys', Reflect.ownKeys(child).map(String).join());
const data = require('./lib/data.json');
print('data', JSON.stringify(data), module.children.length, module.children[1].exports === data);
print('keys', Reflect.ownKeys(module.children[1]).map(String).join());

// A module that throws leaves the cache and the list of children.
try {
  require('./lib/throws.cjs');
} catch (e) {
  print('threw', e.message, module.children.length, require.resolve('./lib/throws.cjs') in require.cache);
}

print(Module.wrap('x'));
print(JSON.stringify(Module.wrapper));
print('builtinModules', Object.isFrozen(Module.builtinModules), Module.builtinModules.includes('fs'),
      Module.builtinModules.includes('node:test'), Module.builtinModules.includes('test'));
print(Module.builtinModules.join());
for (const id of ['fs', 'node:fs', 'test', 'node:test', 'fs/promises', 'nope', 'node:nope', '', 1, undefined]) {
  print('isBuiltin', JSON.stringify(id), Module.isBuiltin(id));
}
print('constants', JSON.stringify(Module.constants), Object.isFrozen(Module.constants),
      Object.isFrozen(Module.constants.compileCacheStatus));
print('getSourceMapsSupport', JSON.stringify(Module.getSourceMapsSupport()));
print('globalPaths', Array.isArray(Module.globalPaths), path.isAbsolute(Module.globalPaths[0]));

const m = new Module('/a/b.js', module);
print(m.id, m.path, m.filename, m.loaded, m.children.length, m.paths, m.parent === module, module.children.length);
print(Object.keys(m).join());
print(new Module().id === '', new Module().path);
print(Module._resolveLookupPaths('./x', module).map(clean).join(), Module._resolveLookupPaths('fs', module));
print(clean(Module._resolveFilename('./lib/child.cjs', module)) , Module._resolveFilename('fs', module));
