// Packages under require: node_modules from the directory up (R5), exports with conditions,
// subpaths and patterns (R6), imports (R7), the package's own name (R8), main then index (R9).
const rel = (p) => p.slice(__dirname.length + 1).split('\\').join('/');
for (const s of ['plain', 'noindex', '@s/p', '@s/p/extra.js', 'exp', 'exp/sub', 'exp/feat/x', 'imp']) {
  print(s, '->', rel(require.resolve(s)));
}
print('values', require('plain').name, require('noindex').from, require('@s/p'), require('exp'));
print('nested', require('plain').nested);
print('imports and self', require('imp').dep, require('imp').self);
print('builtin', require.resolve('fs'), require.resolve('node:path'));
const code = (f) => {
  try {
    f();
    return 'no error';
  } catch (e) {
    return `${e.name} ${e.code}`;
  }
};
print('not exported', code(() => require('exp/private.js')));
print('null target', code(() => require('exp/hidden/y')));
print('no main export', code(() => require('exp/package.json')));
