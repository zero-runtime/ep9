// import() from a detected CommonJS file of a detected ES module.
import('./lib/esm_dep.js').then((m) => print('dynamic', m.where), (e) => print('error', e.message));
print('cjs first', typeof require);
