// stress-every: 10
// TypeScript files and files with a wrong text, first with hooks that change nothing, then with a
// `Module._extensions['.js']` whose `_compile` gets no format: `import` gives it the text without the types.
// node: 24.22.1
'use strict';
const Module = require('node:module');
const path = require('node:path');
const print = (...a) => console.log(...a);
const top = path.dirname(__dirname);
// (On Windows node names a package.json with `\\?\` in front.)
const clean = (s) => String(s).replaceAll('\\', '/').replaceAll('//?/', '').replaceAll(top.replaceAll('\\', '/'), '<top>');
const files = ['types.cts', 'common/lib.ts', 'syntax1.js', 'syntax3.js', 'named.mjs'];

async function each(files, query) {
  for (const file of files) {
    try {
      const ns = await import(`../interop/link/${file}${query}`);
      print(file, Object.keys(ns).join(), ns.port);
    } catch (e) {
      print(file, e.name, clean(e.message).split('\n')[0]);
    }
  }
  try {
    require('../interop/errors/node_modules/badjson');
  } catch (e) {
    print(e.code, Object.keys(e), clean(e.stack).split('\n')[0]);
  }
}

(async () => {
  const hook = Module.registerHooks({
    resolve: (specifier, context, nextResolve) => nextResolve(specifier, context),
    load: (url, context, nextLoad) => nextLoad(url, context),
  });
  await each([...files, 'gives.cjs'], '');
  hook.deregister();
  for (const name of Object.keys(require.cache)) {
    if (name !== __filename) delete require.cache[name];
  }

  const { '.js': js } = Module._extensions;
  Module._extensions['.js'] = (module, filename) => {
    const { _compile } = module;
    module._compile = function(code, name) {
      print('compile', path.basename(name), code.includes(': Port'));
      delete module._compile;
      return Reflect.apply(_compile, this, [code, name]);
    };
    js(module, filename);
  };
  await each(files, '?again');
})();
