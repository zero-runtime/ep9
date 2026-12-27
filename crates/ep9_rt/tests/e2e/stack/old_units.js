// stress-every: 30
// Errors of code that is compiled at its first call, read after the code itself is garbage and 3,000 other
// texts went through the caches: each frame still tells the name, the place and the origin.
const vm = require('node:vm');
const kept = [];
const text = (n) => `
  const unused${n} = () => { throw 1; };
  function outer${n}(f) { const o = { method${n}() { return (0, f)(); } }; return o.method${n}(); }
  class C${n} { constructor() { this.e = outer${n}(() => new Error('e${n}')); } }
  new C${n}().e`;
for (let n = 0; n < 4; n++) {
  kept.push((0, eval)(text(n)));
  kept.push(new Function('a', `return (() => { ${text(n).replace('new C', 'return new C')} })()`)());
  kept.push(new vm.Script(text(n), { filename: `script${n}.js` }).runInThisContext());
  kept.push(vm.runInNewContext(text(n), {}, `context${n}.js`));
}
let sum = 0;
for (let n = 0; n < 3000; n++) sum += (0, eval)(`(function f${n}(x) { return x + ${n}; })`)(1);
console.log(sum);
for (const e of kept) {
  const own = e.stack.split('\n').filter((l) => !/node:/.test(l)).slice(0, 5);
  console.log(own.join('\n').replace(/\(?(file:\/\/)?[^\s(]*old_units\.js/g, 'F'));
}
