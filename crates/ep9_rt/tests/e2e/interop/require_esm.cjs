// stress-every: 3
// require() of an ES module (HH-4), as in node 24: the namespace, `module.exports`, `__esModule` for a
// default export, live bindings, the cache, a module that throws, and the graphs that it refuses: a
// top-level await, a module that runs now. (node's text for the first one names a flag that ep9 has not.)
const url = require('node:url').pathToFileURL(__dirname).href;
globalThis.clean = (s) => String(s).replaceAll(url, '<url>').replaceAll(__dirname, '<dir>').replaceAll('\\', '/');
const show = (v) =>
  v !== null && typeof v === 'object'
    ? `${Object.prototype.toString.call(v)} ${Reflect.ownKeys(v).map(String)}`
    : typeof v === 'function' ? `function ${v.name}` : String(v);
const load = (file) => {
  try {
    const v = require(file);
    print(file, show(v));
    return v;
  } catch (e) {
    const text = clean(e.message).replace(/ To see where the .*?-tla\./, '');
    print(file, e.name, e.code, text, Object.keys(e), clean(e.requireStack));
  }
};
const p = load('./esm/plain.mjs');
print(p === require('./esm/plain.mjs'), p.f());
const d = load('./esm/def.mjs');
print(d.__esModule, d.live, d.bump(), d.live, d === require('./esm/def.mjs'), d.default.s);
load('./esm/es.mjs');
print(load('./esm/me.mjs').me);
load('./esm/tla.mjs');
load('./esm/tla2.mjs');
load('./esm/throws.mjs');
load('./esm/throws.mjs');
print(globalThis.n);
const i = load('./esm/imp.mjs');
print(i.y, i.a);
load('./esm/noexp.mjs');
load('./esm/miss.mjs');
load('./esm/detect.js');
load('./esm/syn.mjs');
const c = require.cache[require.resolve('./esm/plain.mjs')];
print(c.id === require.resolve('./esm/plain.mjs'), c.loaded, c.exports === p);
for (const file of ['cyc1.mjs', 'cyc2.cjs', 'cyc3.cjs', 'cyc4.mjs', 'lazy.mjs']) load(`./esm/${file}`);
delete require.cache[require.resolve('./esm/plain.mjs')];
print('again', require('./esm/plain.mjs') === p);
// The condition module-sync: one ES module for both.
print(require('both').kind, require('both/old').kind);
(async () => {
  print('both', require('both') === (await import('both')), (await import('both/old')).kind);
  print('import', (await import('./esm/plain.mjs')) === p);
  const ns = await import('./esm/def.mjs');
  print(ns.live, ns.default === d.default, '__esModule' in ns);
  print('await', (await import('./esm/tla.mjs')).t);
  load('./esm/tla.mjs');
  await import('./esm/throws.mjs').catch((e) => print('throws', e.message, globalThis.n));
})();
