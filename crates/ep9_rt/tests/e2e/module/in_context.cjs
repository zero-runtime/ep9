// stress-every: 10
// `import()` in a node:vm script and in a context, in a program that uses node:module. The hooks run for the
// default loader only: node refuses the others before it asks a hook.
'use strict';
const vm = require('node:vm');
const { createRequire, registerHooks } = require('node:module');
const print = console.log;
const filename = require('node:path').join(__dirname, 'script.js');
createRequire(__filename);
const loader = vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER;
const attempt = async (what, f) => {
  try {
    print(what, await f());
  } catch (e) {
    print(what, e.name, e.code);
  }
};
const code = "import('./lib/meta.mjs').then((ns) => Object.keys(ns).join())";
async function each(what) {
  const context = vm.createContext({});
  await attempt(`${what}, context`, () => vm.runInContext(code, context, { filename }));
  await attempt(`${what}, context, loader`, () =>
    vm.runInContext(code, context, { filename, importModuleDynamically: loader }));
  await attempt(`${what}, script`, () => vm.runInThisContext(code, { filename }));
  await attempt(`${what}, script, loader`, () =>
    vm.runInThisContext(code, { filename, importModuleDynamically: loader }));
  await attempt(`${what}, resolve`, () => vm.runInContext(
    "import('./lib/meta.mjs').then((ns) => typeof ns.default)", context, { filename, importModuleDynamically: loader }));
}
(async () => {
  await each('no hook');
  const log = [];
  const hook = registerHooks({
    resolve(specifier, context, next) {
      log.push(specifier);
      const result = next(specifier, context);
      return specifier.endsWith('value.js') ? { ...result, url: `${result.url}?hooked` } : result;
    },
  });
  const value = "import('./lib/value.js').then((ns) => ns.default)";
  await attempt('refused', () => vm.runInThisContext(value, { filename }));
  await attempt('refused', () => vm.runInNewContext(value, {}, { filename }));
  print('hooks', log.length);
  hook.deregister();
  const ns = await vm.runInThisContext("import('./lib/value.js')", { filename, importModuleDynamically: loader });
  print(ns === await import('./lib/value.js'), log.length);
})();
