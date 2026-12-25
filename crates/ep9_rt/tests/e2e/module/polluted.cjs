// stress-every: 7
// Names on Object.prototype that the loader has for itself, before the first use of require.cache, of the class
// and of the hooks.
'use strict';
for (const name of ['loader', 'mainExports', 'mainModule', 'serveMain', 'mods', 'cjs', 'json', 'req', 'names',
                    'needs', 'target', 'key', 'format', 'source', 'type']) {
  Object.defineProperty(Object.prototype, name, { value: ['from the prototype'], writable: true, configurable: true });
}
import('./lib/counted.cjs').then(async (ns) => {
  console.log(typeof ns.default);
  const { registerHooks, createRequire } = require('node:module');
  registerHooks({ resolve: (specifier, context, next) => next(specifier, context) });
  console.log(typeof createRequire(__filename)('./lib/value.js'));
  console.log(typeof (await import('./lib/value.js?polluted')).default);
});
