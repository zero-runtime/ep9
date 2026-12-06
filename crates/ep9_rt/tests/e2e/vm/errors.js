// node:vm argument checks (map M4 W8): node's codes, error classes and messages.
const vm = require('node:vm');
const show = (label, f) => {
  try {
    print(label, 'ok', f());
  } catch (e) {
    print(label, e.name, e.code, e.message);
  }
};
show('runInContext {}', () => vm.runInContext('1', {}));
show('runInContext 5', () => vm.runInContext('1', 5));
show('runInContext null proto', () => vm.runInContext('1', Object.create(null)));
show('isContext 5', () => vm.isContext(5));
show('isContext null', () => vm.isContext(null));
show('createContext 5', () => vm.createContext(5));
show('name', () => vm.createContext({}, { name: 5 }));
show('origin', () => vm.createContext({}, { origin: true }));
show('codeGeneration', () => vm.createContext({}, { codeGeneration: 1 }));
show('codeGeneration.strings', () => vm.createContext({}, { codeGeneration: { strings: 'no' } }));
show('microtaskMode', () => vm.createContext({}, { microtaskMode: 'x' }));
show('options', () => new vm.Script('1', 5));
show('options null', () => new vm.Script('1', null));
show('filename', () => new vm.Script('1', { filename: 5 }));
show('lineOffset 1.5', () => new vm.Script('1', { lineOffset: 1.5 }));
show('lineOffset 2^40', () => new vm.Script('1', { lineOffset: 2 ** 40 }));
show('lineOffset 2^31', () => new vm.Script('1', { lineOffset: 2 ** 31 }));
show('columnOffset str', () => new vm.Script('1', { columnOffset: '1' }));
show('cachedData', () => new vm.Script('1', { cachedData: 'x' }));
show('produceCachedData', () => new vm.Script('1', { produceCachedData: 1 }));
const s = new vm.Script('7');
show('timeout 0', () => s.runInThisContext({ timeout: 0 }));
show('timeout -1', () => s.runInThisContext({ timeout: -1 }));
show('timeout 1.5', () => s.runInThisContext({ timeout: 1.5 }));
show('timeout 2^32', () => s.runInThisContext({ timeout: 2 ** 32 }));
show('timeout ok', () => s.runInThisContext({ timeout: 1000 }));
show('displayErrors', () => s.runInThisContext({ displayErrors: 'yes' }));
show('breakOnSigint', () => s.runInThisContext({ breakOnSigint: 1 }));
show('run options', () => s.runInThisContext('x'));
show('Script runInContext', () => s.runInContext({}));
show('brand', () => vm.Script.prototype.runInThisContext.call({}));
show('code', () => vm.compileFunction(1));
show('params', () => vm.compileFunction('', 'a'));
show('params[1]', () => vm.compileFunction('', ['a', 1]));
show('cf options', () => vm.compileFunction('', [], 'x'));
show('parsingContext', () => vm.compileFunction('', [], { parsingContext: {} }));
show('contextExtensions', () => vm.compileFunction('', [], { contextExtensions: {} }));
show('contextExtensions[0]', () => vm.compileFunction('', [], { contextExtensions: [1] }));
// importModuleDynamically: undefined, a function or USE_MAIN_CONTEXT_DEFAULT_LOADER; node checks
// it after the other options and before the parse.
const loader = vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER;
show('import Script', () => new vm.Script('1', { importModuleDynamically: 5 }));
show('import null', () => new vm.Script('1', { importModuleDynamically: null }));
show('import fn', () => new vm.Script('2', { importModuleDynamically() {} }).runInThisContext());
show('import loader', () => new vm.Script('3', { importModuleDynamically: loader }).runInThisContext());
show('import createContext', () => vm.createContext({}, { importModuleDynamically: 'x' }));
show('import createContext loader', () => vm.isContext(vm.createContext({}, { importModuleDynamically: loader })));
show('import DONT_CONTEXTIFY', () => vm.createContext(vm.constants.DONT_CONTEXTIFY, { importModuleDynamically: 5 }));
show('import compileFunction', () => vm.compileFunction('', [], { importModuleDynamically: {} }));
show('import compileFunction fn', () => typeof vm.compileFunction('', [], { importModuleDynamically: () => {} }));
show('import runInThisContext', () => vm.runInThisContext('1', { importModuleDynamically: 5 }));
show('import runInContext', () => vm.runInContext('1', vm.createContext(), { importModuleDynamically: 5 }));
show('import runInNewContext', () => vm.runInNewContext('1', {}, { importModuleDynamically: 5 }));
show('import after produceCachedData', () => new vm.Script('1', { produceCachedData: 1, importModuleDynamically: 5 }));
show('import after microtaskMode', () => vm.createContext({}, { microtaskMode: 'x', importModuleDynamically: 5 }));
show('import after contextExtensions', () => vm.compileFunction('', [], { contextExtensions: [1], importModuleDynamically: 5 }));
show('import before parse', () => new vm.Script('(', { importModuleDynamically: 5 }));
show('received fn', () => vm.runInContext('1', function named() {}));
show('received str', () => vm.compileFunction('', [], { filename: ['a'] }));
show('received long', () => new vm.Script('1', { lineOffset: 'abcdefghijklmnopqrstuvwxyz0123' }));
show('received quote', () => new vm.Script('1', { lineOffset: "it's" }));
show('received -0', () => new vm.Script('1', { produceCachedData: -0 }));
show('received bigint', () => new vm.Script('1', { lineOffset: 10n }));
show('received symbol', () => new vm.Script('1', { lineOffset: Symbol('q') }));
show('received NaN', () => new vm.Script('1', { lineOffset: NaN }));
show('received empty null proto', () => vm.runInContext('1', { __proto__: null }));
show('script ok', () => [s.runInThisContext(), vm.createScript('8').runInThisContext()].join());
show('cachedData given', () => new vm.Script('1', { cachedData: new Uint8Array(2) }).cachedDataRejected);
show('createCachedData', () => s.createCachedData() instanceof Uint8Array);
show('Script.length', () => vm.Script.length);
show('proto keys', () => Object.getOwnPropertyNames(vm.Script.prototype).join());
// measureMemory is not built (lib/vm.js).
show('exports', () => Object.keys(vm).filter((k) => k !== 'measureMemory').join());
