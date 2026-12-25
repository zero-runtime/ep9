// stress-every: 10
// Programs that replace a step of `require`, in the forms of pirates, ts-node, proxyquire, module-alias,
// require-from-string and import-fresh.
const Module = require('module');
const fs = require('fs');
const path = require('path');
const lib = (name) => path.join(__dirname, 'lib', name);
const fresh = (name) => {
  delete require.cache[lib(name)];
  return require(lib(name));
};
const attempt = (what, f) => {
  try {
    print(what, f());
  } catch (e) {
    print(what, e.name, e.code, String(e.message).replaceAll(__dirname, '<dir>').replaceAll('\\', '/').split('\n')[0]);
  }
};

// pirates: a hook for `.js` that wraps the old handler and changes `module._compile`.
function addHook(ext, transform) {
  const old = Module._extensions[ext] ?? Module._extensions['.js'];
  const had = ext in Module._extensions;
  Module._extensions[ext] = function newLoader(mod, filename) {
    const compile = mod._compile;
    mod._compile = function _compile(code, name) {
      mod._compile = compile;
      mod._compile(transform(code, name), name);
    };
    old(mod, filename);
  };
  return () => {
    if (had) {
      Module._extensions[ext] = old;
    } else {
      delete Module._extensions[ext];
    }
  };
}

print('plain', require('./lib/value.js').value);
let undo = addHook('.js', (code, name) => code.replace('one', `ONE of ${path.basename(name)}`));
print('cached', require('./lib/value.js').value);
print('hooked', fresh('value.js').value);
print('nested', fresh('nested.js').value);
undo();
print('undone', fresh('value.js').value);

undo = addHook('.foo', () => 'module.exports = "from .foo " + __filename.slice(-5);');
print('.foo', require('./lib/x.foo'), 'no extension', require('./lib/x'));
undo();
attempt('.foo is text again', () => fresh('x.foo'));

undo = addHook('.ts', (code) => code.replace(': string', ''));
print('.ts', fresh('typed.ts').name);
undo();

// require.extensions is the same object; a handler of its own.
require.extensions['.txt'] = (mod, filename) => {
  mod.exports = fs.readFileSync(filename, 'utf8').trim();
};
print('.txt', require('./lib/note.txt'), Object.keys(Module._extensions).join());
delete require.extensions['.txt'];

// proxyquire: _load and _resolveFilename for the time of one require.
const load = Module._load;
const seen = [];
Module._load = function (request, parent, isMain) {
  seen.push(`${request} < ${path.basename(parent?.filename ?? '')} ${isMain}`);
  if (request === './value.js') {
    return { value: 'a stub' };
  }
  return Reflect.apply(load, this, arguments);
};
print('stubbed', fresh('nested.js').value, require('path') === path);
Module._load = load;
print(seen.map((s) => s.replaceAll(path.join(__dirname, 'lib') + path.sep, '<lib>/')).join('; '));
print('restored', fresh('nested.js').value);

const resolveFilename = Module._resolveFilename;
Module._resolveFilename = function (request, parent, isMain, options) {
  return Reflect.apply(resolveFilename, this, [request.replace(/^@lib\//, lib('') + path.sep), parent, isMain, options]);
};
print('alias', require('@lib/value.js').value, path.basename(require.resolve('@lib/value.js')));
Module._resolveFilename = resolveFilename;
attempt('no alias', () => require('@lib/value.js'));

// module-alias: a folder more in module.paths and in _nodeModulePaths.
attempt('before', () => require('extra-package'));
module.paths.push(lib('more'));
print('module.paths', require('extra-package'));
module.paths.pop();
attempt('after', () => require('extra-package-2'));
const { paths } = module;
module.paths = [lib('more')];
print('other paths', require('extra-package-2'));
module.paths = paths;

// require-from-string.
function fromString(code, filename) {
  const m = new Module(filename, module);
  m.filename = filename;
  m.paths = Module._nodeModulePaths(path.dirname(filename));
  m._compile(code, filename);
  const { exports } = m;
  module.children.splice(module.children.indexOf(m), 1);
  return exports;
}
print('from a string', fromString('module.exports = [__filename === module.filename, require("./value.js").value, typeof module.parent]',
                                 lib('virtual.js')).join());
attempt('a bad text', () => fromString('module.exports = 1 +* 2;', lib('virtual.js')));

// Methods of the prototype.
const { require: requireMethod, _compile, load: loadMethod } = Module.prototype;
const calls = [];
Module.prototype.require = function (id) {
  calls.push(`require ${id}`);
  return Reflect.apply(requireMethod, this, [id]);
};
Module.prototype._compile = function (code, filename, format) {
  calls.push(`_compile ${path.basename(filename)} ${format}`);
  return Reflect.apply(_compile, this, [code, filename, format]);
};
Module.prototype.load = function (filename) {
  calls.push(`load ${path.basename(filename)} ${this.loaded}`);
  return Reflect.apply(loadMethod, this, [filename]);
};
fresh('nested.js');
Object.assign(Module.prototype, { require: requireMethod, _compile, load: loadMethod });
print(calls.map((s) => s.replaceAll(path.join(__dirname, 'lib') + path.sep, '<lib>/')).join('; '));

// The cache.
require.cache[lib('made.js')] = { exports: 'made by hand', loaded: true };
attempt('no file', () => require('./lib/made.js'));
const made = new Module(lib('value.js'), module);
made.exports = 'a mock';
made.loaded = true;
require.cache[lib('value.js')] = made;
print('mock', require('./lib/value.js'));
delete require.cache[lib('value.js')];
const os = { exports: 'my os', loaded: true };
require.cache.os = os;
print('os', require('os'), typeof require('node:os'));
delete require.cache.os;
print('os', typeof require('os'));

// The wrapper.
const { wrap } = Module;
Module.wrap = (script) => wrap(`const extra = 'in the wrapper';${script}`);
print('wrap', fresh('wrapped.js'));
Module.wrap = wrap;
Module.wrapper[0] += 'const extra = "in wrapper[0]";';
print('wrapper', fresh('wrapped.js'));
