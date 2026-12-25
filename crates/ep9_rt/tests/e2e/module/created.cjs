// stress-every: 10
// The module of `createRequire`: made in one step for a plain path or URL, and no program sees that. Its module
// object comes with the first step that shows it: a file that loads, `resolve.paths`, a changed `Module._load`.
'use strict';
const Module = require('node:module');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { createRequire } = Module;
const clean = (v) => JSON.stringify(v, (key, v) => typeof v === 'string' ?
  v.replaceAll(pathToFileURL(__dirname).href, '<url>').replaceAll(__dirname, '<dir>').replaceAll('\\', '/') : v);
const base = (m) => path.basename(m.filename);
const show = (what, m) => console.log(what, clean({
  keys: Object.keys(m), id: m.id, path: m.path, filename: m.filename, loaded: m.loaded, paths: m.paths.slice(0, 2),
  exports: m.exports, children: m.children.map(base), symbols: Object.getOwnPropertySymbols(m).map((s) => [String(s), m[s]]),
  plain: m instanceof Module && Object.getPrototypeOf(m) === Module.prototype, parent: String(m.parent),
}));
const file = path.join(__dirname, 'none', 'x.js');
const url = pathToFileURL(file).href;
const names = {
  path: file, url, object: new URL(url), folder: path.join(__dirname, 'none') + path.sep, folderURL: new URL('./', url).href,
  query: `${url}?a#b`, escaped: url.replace('x.js', '%78.js'), dots: path.join(__dirname, 'none') + path.sep + 'a' + path.sep + '..' + path.sep + 'x.js',
  localhost: url.replace('file://', 'file://localhost'), double: `${path.join(__dirname, 'none')}${path.sep}${path.sep}x.js`,
};
const count = path.join(__dirname, 'lib', 'created.cjs');
for (const [what, name] of Object.entries(names)) {
  const require = createRequire(name);
  console.log(what, Object.keys(require).join(), Object.keys(require.resolve).join(), require.main === module, require.cache === Module._cache,
    require.length, require.resolve.length, require.name);
  require('../lib/value.js');
  delete require.cache[count];
  require('../lib/created.cjs');
  show(what, require.cache[count].parent);
}
// Files that are in the cache are children too, each once, in the order of the calls.
const twice = ['../lib/value.js', '../lib/created.cjs', '../lib/value.js', '../lib/child.cjs'];
for (let i = 0; i < 3; i++) for (const name of twice) createRequire(file)(name);
let require2 = createRequire(file);
for (const name of twice) require2(name);
console.log(require2('node:fs') === require('fs'), require2('fs') === require('fs'));
delete require.cache[count];
require2('../lib/created.cjs');
show('children', require.cache[count].parent);
// A step that a program changes gets the module object.
require2 = createRequire(url);
for (const name of twice) require2(name);
const load = Module._load;
Module._load = function (request, parent, isMain) {
  console.log('_load', request, parent.children.map(base).join());
  return load.apply(this, arguments);
};
require2('../lib/value.js');
require2('../lib/note.txt'.replace('note.txt', 'nested.js'));
Module._load = load;
console.log(clean(createRequire(file).resolve.paths('x').slice(0, 2)), clean(createRequire(file).resolve('../lib/value.js')));
Module._nodeModulePaths = (from) => [path.join(from, 'mine')];
console.log(clean(createRequire(file).resolve.paths('x').slice(0, 1)));
for (const name of ['', 'x.js', './x.js', 'https://a.b/c.js', 1, null, undefined, {}]) {
  try {
    createRequire(name);
    console.log('made', name);
  } catch (e) {
    console.log(e.name, e.code, e.message);
  }
}
