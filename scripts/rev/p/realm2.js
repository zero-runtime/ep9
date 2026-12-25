const vm = require('vm');
globalThis.who = 'main';
const ctx = vm.createContext({ who: 'ctx', cb(x) { const y = x + 1; debugger; return y; } });
const src = 'var inCtx = 1;\nfunction g(a) {\n  let k = a * 2;\n  const r = cb(k);\n  debugger;\n  return r + [k] .length;\n}\ng(5)';
console.log(vm.runInContext(src, ctx, { filename: '/tmp/in-ctx.js' }), ctx.inCtx, typeof inCtx, "main who:", who, "ctx who:", ctx.who, "made", globalThis.made0, globalThis.made1, ctx.made0, ctx.made1);
