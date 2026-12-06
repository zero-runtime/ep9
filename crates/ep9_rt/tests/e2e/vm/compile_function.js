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
// A body that closes the function early is a SyntaxError and none of its code runs (node parses
// the body alone; Codex rt-vm finding 1).
globalThis.ran = 0;
for (const body of ['}); globalThis.ran = 1; (function () {', '}) + (globalThis.ran = 2) + (function () {']) {
  try {
    vm.compileFunction(body);
    print('early close', 'compiled', ran);
  } catch (e) {
    print('early close', e.name, e.message, ran);
  }
}
try {
  vm.compileFunction('} }); globalThis.ran = 3; (function () { {', [], { contextExtensions: [{ a: 1 }] });
} catch (e) {
  print('early close ext', e.name, ran);
}
try {
  vm.compileFunction('}); globalThis.ran = 4; (function () {', ['p'], { parsingContext: ctx });
} catch (e) {
  print('early close ctx', e instanceof SyntaxError, e.constructor === vm.runInContext('SyntaxError', ctx), ran, ctx.ran);
}
print('body ok', vm.compileFunction('return "})" + a', ['a'])(1));
