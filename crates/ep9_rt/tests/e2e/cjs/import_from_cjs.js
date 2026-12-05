// import() from CommonJS loads an ES module, and an ES module imports CommonJS (the default
// export is module.exports).
import('./esm/x.mjs')
  .then((m) => {
    print('esm', m.x, m.default);
    return import('./lib/replace.js');
  })
  .then((m) => print('cjs default', typeof m.default, m.default()));
print('sync first');
