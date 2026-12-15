// The nearest package.json decides the format of a .js file (rule R4).
print('commonjs', require('./scoped/c/b.js').where);
import('./scoped/m/a.js')
  .then((m) => {
    print('module', m.where, m.hasRequire);
    return import('typemod');
  })
  .then((m) => print('typemod', m.default));
