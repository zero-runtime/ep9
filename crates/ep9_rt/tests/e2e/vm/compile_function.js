// node:vm compileFunction (map M4 W8): params, the context extensions (`with` scopes, the last
// one innermost), the parsing context (the realm and the sandbox of a context).
const vm = require('node:vm');
const add = vm.compileFunction('return a + b', ['a', 'b']);
print(add(2, 3), add.name === '', typeof add.prototype, add.length);
print(vm.compileFunction('return typeof require')(), vm.compileFunction('"use strict"; return this')());
const ext = vm.compileFunction('return [x, y, typeof z].join()', [], {
  contextExtensions: [{ x: 1, y: 'outer' }, { y: 'inner' }],
});
print(ext());
const ctx = vm.createContext({ base: 10 });
const inCtx = vm.compileFunction('base += n; made = [n]; return [base, made instanceof Array].join()', ['n'], {
  parsingContext: ctx,
});
print(inCtx(5), ctx.base, Array.isArray(ctx.made), ctx.made instanceof Array);
print(vm.compileFunction('return arguments.length')(1, 2, 3));
try {
  vm.compileFunction('throw new Error("cf")', [], { filename: 'cf.js' })();
} catch (e) {
  print(e.message, e.stack.split('\n')[1].trim().startsWith('at cf.js:1:'));
}
try {
  vm.compileFunction('\n\n  throw new TypeError("third")', [], { filename: 'cf3.js' })();
} catch (e) {
  print(e.name, e.stack.split('\n')[1].trim());
}
try {
  vm.compileFunction('return (', [], { filename: 'bad.js' });
} catch (e) {
  print('syntax', e.name, e instanceof SyntaxError, e.stack.split('\n')[0]);
}
try {
  vm.compileFunction('return (', [], { parsingContext: ctx });
} catch (e) {
  print('syntax in ctx', e instanceof SyntaxError, e.constructor === vm.runInContext('SyntaxError', ctx));
}
