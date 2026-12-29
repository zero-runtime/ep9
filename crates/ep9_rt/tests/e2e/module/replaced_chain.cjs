// stress-every: 10
// node: 24.22.1
// Replaced members, call-without-new, subclassing, proxy wrapper, getter traps, and monkey-patched
// `fs.readFileSync` / `path.dirname` / `Module._extensions['.node']` / `Module._stat` / `_readPackage`.
'use strict';
const Module = require('node:module');
const fs = require('node:fs');
const path = require('node:path');
const clean = (s) => String(s).replaceAll(__dirname, '<dir>').replaceAll('\\', '/');
const attempt = (what, f) => {
  try {
    print(what, clean(f()));
  } catch (e) {
    print(what, e.name, e.code, clean(e.message).split('\n')[0]);
  }
};

const attemptName = (what, f) => {
  try {
    print(what, clean(f()));
  } catch (e) {
    print(what, e.name, e.code);
  }
};

// 1. Call without `new` (strict mode throws on undefined `this`; `.call(obj, ...)` initializes `obj`),
//    subclassing, `Reflect.construct`.
attemptName('call-no-this', () => Module('/x/y.js', module));
const plainObj = {};
const callRet = Module.call(plainObj, '/x/y.js', module);
print('call-on-obj', callRet, plainObj.id, plainObj.path, Object.keys(plainObj).join(), module.children[module.children.length - 1] === plainObj);
module.children.pop();

class SubModule extends Module {
  constructor(id, parent) {
    super(id, parent);
    this.tag = 'sub';
  }
}
const sub = new SubModule('/sub/a.js');
print('subclass', sub instanceof Module, sub instanceof SubModule, sub.id, sub.path, sub.tag);
const rc = Reflect.construct(Module, ['/rc/b.js'], SubModule);
print('reflect', rc instanceof SubModule, rc.id, rc.path);

// 2. `Module.prototype.parent` & `isPreloading` & `constructor` edge cases.
print('prim-parent', Object.getOwnPropertyDescriptor(Module.prototype, 'parent').get.call(1));
attemptName('prim-parent-set', () => Object.getOwnPropertyDescriptor(Module.prototype, 'parent').set.call(1, null));
print('isPreloading', module.isPreloading, sub.isPreloading);
print('proto-ctor', Module.prototype.constructor === Module);
print('proto-req-main', Module.prototype.require.main === require.main);

// 3. `path.dirname` patch is observed by `new Module()`.
const origDirname = path.dirname;
const dirCalls = [];
path.dirname = (p) => {
  dirCalls.push(p);
  return origDirname(p);
};
const dm = new Module('/patched/dir/file.js');
path.dirname = origDirname;
print('path.dirname', dm.path, dirCalls.join());

// 4. `fs.readFileSync` patch is observed by `Module._extensions['.js']` when uncached.
const valPath = path.join(__dirname, 'lib', 'value.js');
delete require.cache[valPath];
const origRead = fs.readFileSync;
let readSeen = 0;
fs.readFileSync = function (p, enc) {
  if (p === valPath) {
    readSeen++;
    return 'module.exports = { value: "from-fs-patch" };';
  }
  return origRead.apply(this, arguments);
};
// Trigger patched mode first via a no-op `_load` wrap so the CJS JS-visible chain runs.
const origLoad = Module._load;
Module._load = function () { return Reflect.apply(origLoad, this, arguments); };
print('fs-patch', require('./lib/value.js').value, readSeen);
fs.readFileSync = origRead;
Module._load = origLoad;
delete require.cache[valPath];

// 5. `Module._pathCache` direct injection.
const fakeTarget = path.join(__dirname, 'lib', 'child.cjs');
const cacheKey = './injected-via-path-cache\0' + __dirname;
Module._pathCache[cacheKey] = fakeTarget;
print('pathCache', clean(require.resolve('./injected-via-path-cache')));
delete Module._pathCache[cacheKey];

// 6. `Module._stat` and `Module._readPackage` replacement + restore.
const origStat = Module._stat;
const statSeen = [];
Module._stat = (p) => {
  if (p.endsWith('value.js')) statSeen.push(path.basename(p));
  return origStat(p);
};
for (const k of Object.keys(Module._pathCache)) delete Module._pathCache[k];
print('_stat', clean(Module._findPath('./lib/value.js', [__dirname])), statSeen.join());
Module._stat = origStat;

const origReadPkg = Module._readPackage;
let rpCalls = 0;
Module._readPackage = (p) => {
  rpCalls++;
  return origReadPkg(p);
};
Module._findPath('./lib/pkg', [__dirname]);
print('_readPackage', rpCalls > 0);
Module._readPackage = origReadPkg;

// 7. `Module._extensions['.node']` replacement.
const origNodeExt = Module._extensions['.node'];
const fakeAddon = path.join(__dirname, 'lib', 'value.js');
Module._extensions['.node'] = (m, filename) => {
  m.exports = { addon: path.basename(filename) };
};
const am = new Module('fake.node');
Module._extensions['.node'](am, fakeAddon);
print('addon-ext', JSON.stringify(am.exports));
Module._extensions['.node'] = origNodeExt;

// 8. `Object.defineProperty` on `Module.wrapper` Proxy triggers patched wrapper mode.
const origW0 = Module.wrapper[0];
Object.defineProperty(Module.wrapper, 0, {
  value: origW0 + 'const extra = "from-defineProp";',
  writable: true,
  enumerable: true,
  configurable: true,
});
const wrapFile = path.join(__dirname, 'lib', 'wrapped.js');
delete require.cache[wrapFile];
print('wrapper-defineProp', require('./lib/wrapped.js'));
Module.wrapper[0] = origW0;

// 9. `Module._debug`, `_preloadModules`, `enableCompileCache`, `flushCompileCache`, `setSourceMapsSupport`.
print('_debug', Module._debug('ignored'));
print('_preload-empty', Module._preloadModules(), Module._preloadModules([]));
attempt('enableCC-bad-type', () => Module.enableCompileCache(123));
attempt('enableCC-bad-dir', () => Module.enableCompileCache({ directory: 123 }));
const ccTraps = [];
attempt('enableCC-traps', () => Module.enableCompileCache({
  get directory() { ccTraps.push('dir'); return 123; },
  get portable() { ccTraps.push('port'); return true; },
}));
print('enableCC-trap-order', ccTraps.join());
attempt('flushCC-bad', () => Module.flushCompileCache(123));
attempt('setSM-bad-bool', () => Module.setSourceMapsSupport(1));
attempt('setSM-bad-opts', () => Module.setSourceMapsSupport(false, 1));
attempt('setSM-bad-nm', () => Module.setSourceMapsSupport(false, { nodeModules: 1 }));
attempt('setSM-bad-gc', () => Module.setSourceMapsSupport(false, { generatedCode: 1 }));
Module.setSourceMapsSupport(false, { nodeModules: true, generatedCode: true });
print('getSM', JSON.stringify(Module.getSourceMapsSupport()), Object.isFrozen(Module.getSourceMapsSupport()));
Module.setSourceMapsSupport(false);
print('getSM-reset', JSON.stringify(Module.getSourceMapsSupport()));

// 10. `Module.runMain` runs a CJS file and updates `Module.prototype.require.main`.
const prevMain = Module.prototype.require.main;
const runFile = path.join(__dirname, 'lib', 'value.js');
delete require.cache[runFile];
Module.runMain(runFile);
print('runMain', Module.prototype.require.main?.filename === runFile, require.cache[runFile]?.id);
Module.prototype.require.main = prevMain;
