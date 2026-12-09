// node:vm SyntaxErrors (map M4 W8): node's arrow lines (file:line, the source line, the marks)
// before the stack, the file name and offsets in them, the realm of the error.
const vm = require('node:vm');
const head = (e, n) => e.stack.split('\n').slice(0, n);
try {
  new vm.Script('let x = ;', { filename: 'a.js' });
} catch (e) {
  print(e.name, e instanceof SyntaxError);
  for (const l of head(e, 4)) print(JSON.stringify(l));
}
try {
  new vm.Script('let x = ;', { filename: 'b.js', lineOffset: 3, columnOffset: 2 });
} catch (e) {
  for (const l of head(e, 3)) print(JSON.stringify(l));
}
try {
  vm.runInThisContext('let ok = 1;\n\tlet y = ;', 'c.js');
} catch (e) {
  for (const l of head(e, 3)) print(JSON.stringify(l));
}
try {
  vm.runInThisContext('var q = 1;\n  q = = 2;');
} catch (e) {
  for (const l of head(e, 3)) print(JSON.stringify(l));
}
const ctx = vm.createContext({});
try {
  vm.runInContext('let x = ;', ctx);
} catch (e) {
  print('context realm', e instanceof SyntaxError, e.constructor === vm.runInContext('SyntaxError', ctx));
}
try {
  vm.runInNewContext('let x = ;');
} catch (e) {
  print('new context realm', e instanceof SyntaxError, e.name);
}
try {
  new vm.Script('let x = ;').runInContext(ctx);
} catch (e) {
  print('script realm', e instanceof SyntaxError);
}
try {
  vm.runInThisContext('let x = ;', { filename: 'd.js', displayErrors: false });
} catch (e) {
  print('displayErrors false still marks a SyntaxError', JSON.stringify(head(e, 1)[0]));
}
