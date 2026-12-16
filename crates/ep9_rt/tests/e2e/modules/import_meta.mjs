// import.meta (RT S5, HH-2): node's keys in node's order, each a data property, on an object
// with a null prototype; url, filename and dirname name this file; main is true here and false
// in an imported module; import.meta.resolve gives the URL that import would load, and for a
// missing file or a directory the URL of the specifier. Only facts that are the same on every
// OS (node 24.22.1, test-esm-import-meta.mjs and test-esm-import-meta-resolve.mjs).
const m = import.meta;
print(JSON.stringify(Reflect.ownKeys(m)), Object.getPrototypeOf(m) === null);
const ds = Object.getOwnPropertyDescriptors(m);
for (const k of Reflect.ownKeys(ds)) {
  print(k, ds[k].writable, ds[k].enumerable, ds[k].configurable);
}
print(m.url.startsWith('file:///'), m.url.endsWith('/modules/import_meta.mjs'));
const sep = m.filename[m.dirname.length];
print(sep === '/' || sep === '\\', m.filename.slice(m.dirname.length + 1));
print(m.main, typeof m.resolve, m.resolve.name);
const dep = await import('./lib/meta_dep.mjs');
const href = (s) => new URL(s, m.url).href;
print(dep.main, dep.url === href('./lib/meta_dep.mjs'));
print(m.resolve('./lib/meta_dep.mjs') === href('./lib/meta_dep.mjs'));
print(m.resolve('./lib/nope.mjs') === href('./lib/nope.mjs'));
print(m.resolve('./lib/') === href('./lib/'));
print(m.resolve('fs'), m.resolve('node:fs'), m.resolve('http://some-absolute/url'));
try {
  m.resolve('does-not-exist');
  print('no throw');
} catch (e) {
  print(e instanceof Error, e.code);
}
