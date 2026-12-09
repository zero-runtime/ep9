// node:vm runInThisContext (map M4 W8): the completion value, global declarations, the file
// name in a stack frame, and one Script run more than once.
const vm = require('node:vm');
print(vm.runInThisContext('1 + 1'), vm.runInThisContext(''), vm.runInThisContext('var u = 1'));
print(vm.runInThisContext('if (true) { 3 } else { 4 }'), vm.runInThisContext('"use strict"; this === undefined'));
print(vm.runInThisContext('var zz = 5; zz'), globalThis.zz, typeof zz);
print(vm.runInThisContext('let ll = 6; ll'), vm.runInThisContext('ll + 1'), typeof globalThis.ll);
print(vm.runInThisContext('this === globalThis'), vm.runInThisContext('typeof require'));
function outerFn() {
  return 'outer';
}
globalThis.outerFn = outerFn;
print(vm.runInThisContext('outerFn()'));
try {
  vm.runInThisContext('\n  throw new Error("x")', { filename: 'b.js', displayErrors: false });
} catch (e) {
  print(e instanceof Error, e.message, e.stack.split('\n')[1].trim());
}
try {
  vm.runInThisContext('throw new Error("y")', { filename: 'c.js', lineOffset: 10, displayErrors: false });
} catch (e) {
  print(e.stack.split('\n')[1].trim());
}
const s = new vm.Script('globalThis.k = (globalThis.k || 0) + 1');
s.runInThisContext();
s.runInThisContext();
print('k', k, s instanceof vm.Script, typeof s.runInContext);
const t = vm.createScript('[typeof globalThis.k, k * 10]');
print(JSON.stringify(t.runInThisContext()));
print(vm.runInThisContext('(function () { return arguments.length; })(1, 2, 3)', 'args.js'));
