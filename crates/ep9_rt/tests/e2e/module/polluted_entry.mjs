// stress-every: 5
// Names on Object.prototype before the loader makes its objects: an entry that is an ES module has none before
// its first import of a CommonJS file.
for (const name of ['loader', 'mainExports', 'mainModule', 'mods', 'cjs', 'json', 'req', 'names']) {
  Object.defineProperty(Object.prototype, name, { value: ['from the prototype'], writable: true, configurable: true });
}
const { default: counted } = await import('./lib/counted.cjs');
const { createRequire } = await import('node:module');
console.log(typeof counted, createRequire(import.meta.url)('./lib/counted.cjs') === counted);
