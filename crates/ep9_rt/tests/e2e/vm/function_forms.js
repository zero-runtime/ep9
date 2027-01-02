// node: 24.22.1
// stress-every: 100
// vm.compileFunction: its scopes, its text, its errors; results of vm that go between two realms.
const vm = require('vm');
const e1 = (f) => {
  try {
    return f();
  } catch (e) {
    return `${e.name} ${e.code} ${e.message}`;
  }
};
console.log(
  vm.compileFunction('return x + y', ['y'], { contextExtensions: [{ x: 1 }, { x: 5 }] })(2),
  e1(() => vm.compileFunction('}', [])),
  e1(() => vm.compileFunction('', ['a', 'a'])()),
  e1(() => vm.compileFunction('"use strict"; return this')()),
  vm.compileFunction('return this')() === globalThis,
  vm.compileFunction('return new.target')(),
  vm.compileFunction('return arguments.length', ['a', 'b'])(1, 2, 3),
  String(vm.compileFunction('return 1', ['a', 'b'])),
  vm.compileFunction('').name,
  vm.compileFunction('', ['a', 'b']).length,
);
const c = vm.createContext({ q: 7 });
console.log(
  vm.compileFunction('return q', [], { parsingContext: c })(),
  e1(() => vm.compileFunction('return q', [])()),
);
for (const o of [{ filename: 'f.js', lineOffset: 10, columnOffset: 5 }, { filename: 'f.js' }, 'str.js', undefined]) {
  try {
    vm.runInThisContext('\n  throw new Error("x")', o);
  } catch (e) {
    console.log(e.stack.split('\n').slice(0, 2).join(' | '));
  }
  try {
    vm.runInThisContext('a b', o);
  } catch (e) {
    console.log(e.stack.split('\n').slice(0, 5).join(' | '));
  }
}
try {
  vm.compileFunction('\nthrow new Error("cf")', [], { filename: 'cf.js', lineOffset: 3 })();
} catch (e) {
  console.log(e.stack.split('\n').slice(0, 2).join(' | '));
}
console.log(
  e1(() => vm.runInNewContext('eval("1")', {}, { contextCodeGeneration: { strings: false } })),
  e1(() => vm.runInNewContext('new Function("1")', {}, { contextCodeGeneration: { strings: false } })),
);
console.log(
  vm.runInNewContext('[] instanceof Array'),
  vm.runInNewContext('[]') instanceof Array,
  e1(() => vm.runInNewContext('null.x')),
  (() => {
    try {
      vm.runInNewContext('null.x');
    } catch (e) {
      return e instanceof TypeError;
    }
  })(),
);
console.log(vm.isContext(vm.createContext()), vm.isContext({}));
const sb = {};
console.log(vm.createContext(sb) === sb, vm.createContext(sb) === sb);
const scr = new vm.Script('typeof globalVar + (globalVar = 1)');
console.log(scr.runInNewContext(), scr.runInNewContext(), scr.runInThisContext(), globalThis.globalVar);
vm.runInNewContext('setTimeout(() => log("t"), 1)', { setTimeout, log: console.log });
const u = vm.runInNewContext('Promise.resolve(5)');
u.then((v) => console.log('p', v, u instanceof Promise));

console.log(
  vm.compileFunction('return 1', ['a', 'é']).toString(),
  vm.compileFunction('return () => 1', [])().toString(),
  vm.compileFunction('return (function(){ return 3 })', [], { contextExtensions: [{}] }).toString(),
);
try {
  vm.compileFunction('x(\n)', [], { filename: 'q.js' })();
} catch (e) {
  console.log(e.stack.split('\n').slice(0, 2));
}

process.once('beforeExit', async () => {
  const keep = setInterval(() => {}, 1e6);
  const r = await vm.measureMemory({ mode: 'detailed', execution: 'eager' });
  console.log(
    Object.keys(r).filter((k) => k !== 'WebAssembly').sort(),
    Object.keys(r.total),
    r.other.length >= 0,
    Object.keys(r.current),
  );
  console.log('total' in await vm.measureMemory({ execution: 'eager' }));
  clearInterval(keep);
});
