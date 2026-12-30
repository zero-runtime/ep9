// stress-every: 16
// require.resolve with paths, require.resolve.paths, createRequire, findPackageJSON, the fields of a module.
const Module = require('module');
const { createRequire, findPackageJSON } = Module;
const { pathToFileURL } = require('url');
const path = require('path');
// (On Windows findPackageJSON of node gives some paths with `\\?\` in front.)
const clean = (s) => String(s).replaceAll('\\\\', '\\').replaceAll('\\?\\', '').replaceAll(pathToFileURL(__dirname).href, '<url>').replaceAll(__dirname, '<dir>').replaceAll(path.dirname(__dirname), '<e2e>').replaceAll('\\', '/');
const attempt = (what, f) => {
  try {
    const value = f();
    print(what, clean(typeof value === 'string' ? value : JSON.stringify(value)));
  } catch (e) {
    print(what, e.name, e.code, clean(e.message).replaceAll('\n', '|'), clean(JSON.stringify(e.requireStack)));
  }
};
const at = (...names) => path.join(__dirname, ...names);

attempt('a file', () => require.resolve('./lib/value'));
attempt('paths', () => require.resolve('./value.js', { paths: [at('lib')] }));
attempt('paths, a package', () => require.resolve('conditional', { paths: [at('conditions', 'deep', 'er')] }));
attempt('two paths', () => require.resolve('conditional', { paths: [at('lib'), at('conditions')] }));
attempt('no such', () => require.resolve('conditional', { paths: [at('lib')] }));
attempt('no paths', () => require.resolve('conditional'));
attempt('empty', () => require.resolve('./lib/value', { paths: [] }));
attempt('paths: undefined', () => require.resolve('./lib/value', {}));
attempt('paths: 1', () => require.resolve('./lib/value', { paths: 1 }));
attempt('paths: [1]', () => require.resolve('conditional', { paths: [1] }));
attempt('number', () => require.resolve(1));
attempt('empty text', () => require.resolve(''));
attempt('builtin', () => [require.resolve('fs'), require.resolve('node:fs'), require.resolve('fs', { paths: [at('lib')] })]);
attempt('node:nope', () => require.resolve('node:nope'));
attempt('.paths', () => require.resolve.paths('./x'));
attempt('.paths', () => require.resolve.paths('fs'));
attempt('.paths', () => require.resolve.paths(1));
const folders = require.resolve.paths('x');
print('.paths', clean(folders[0]), module.paths.every((p, i) => p === folders[i]),
      folders.length === module.paths.length + Module.globalPaths.length);

attempt('require()', () => require());
attempt('require("")', () => require(''));
attempt('module.require', () => module.require('./lib/value.js'));
attempt('module.require(1)', () => module.require(1));
try {
  module.children[0].load(at('lib', 'value.js'));
} catch (e) {
  print('load again', e.name, e.code);
}

// createRequire.
for (const from of [at('lib', 'x.js'), pathToFileURL(at('lib', 'x.js')), pathToFileURL(at('lib', 'x.js')).href, at('lib') + path.sep]) {
  attempt('createRequire', () => createRequire(from)('./value.js'));
}
const own = createRequire(at('lib', 'x.js'));
print(Object.keys(own).join(), own.cache === require.cache, own.main === module, own.resolve.length);
attempt('not there', () => own('./not-there.js'));
attempt('not there', () => own('not-there'));
for (const from of [undefined, 1, {}, './x.js', 'https://a/b.js', new URL('data:text/plain,x')]) {
  attempt('createRequire', () => typeof createRequire(from));
}

// findPackageJSON.
attempt('find', () => findPackageJSON('..', __filename));
attempt('find', () => findPackageJSON('conditional', at('conditions', 'x.js')));
attempt('find', () => findPackageJSON('conditional', pathToFileURL(at('conditions', 'x.js'))));
attempt('find', () => findPackageJSON(pathToFileURL(at('lib', 'value.js'))));
attempt('find', () => findPackageJSON('conditional', __filename));
attempt('find', () => findPackageJSON('./lib/value.js', 'x'));
attempt('find', () => findPackageJSON());
attempt('find', () => findPackageJSON(1));
attempt('find', () => findPackageJSON('x', 1));

// The fields that a program writes.
const { filename } = module;
module.filename = at('lib', 'other.js');
attempt('filename', () => require('./value.js'));
module.filename = filename;
attempt('filename', () => require('./value.js'));
attempt('_findPath', () => Module._findPath('./value', [at('lib')]));
attempt('_findPath', () => Module._findPath('x', []));
attempt('_nodeModulePaths', () => Module._nodeModulePaths(at('conditions', 'node_modules', 'conditional')).slice(0, 2));
attempt('folders', () => require('./lib/same/deep/uses.js'));
attempt('self', () => require('./lib/pkg/main.js'));
