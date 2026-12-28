// node: 24.22.1
// stress-every: 300
// node:vm, wrong and right values of each argument and of each option.
const vm = require('node:vm');
const values = [
  ['undefined', undefined], ['null', null], ['0', 0], ['1', 1], ['1.5', 1.5], ['2**32', 2 ** 32], ['"x"', 'x'], ['true', true],
  ['1n', 1n], ['symbol', Symbol('s')], ['{}', {}], ['[]', []], ['function', () => 0],
];
const row = (name, f) => {
  const seen = new Map();
  for (const [label, v] of values) {
    let r;
    try {
      r = f(v);
      r = typeof r === 'object' && r ? 'object' : String(r);
    } catch (e) {
      r = `${e.name} ${e.code} ${e.message}`;
    }
    seen.set(r, [...(seen.get(r) ?? []), label]);
  }
  print(name);
  for (const [r, labels] of seen) print(`  ${labels.join(', ')}: ${r}`);
};
row('code of compileFunction', (v) => typeof vm.compileFunction(v));
row('params', (v) => typeof vm.compileFunction('', v));
row('a param', (v) => typeof vm.compileFunction('', ['a', v]));
row('options of compileFunction', (v) => typeof vm.compileFunction('', [], v));
for (const k of ['filename', 'columnOffset', 'lineOffset', 'cachedData', 'produceCachedData', 'parsingContext', 'contextExtensions', 'importModuleDynamically']) {
  row(`compileFunction ${k}`, (v) => typeof vm.compileFunction('', [], { [k]: v }));
}
// (null ends the process of node)
row('an extension', (v) => (v === null ? 0 : typeof vm.compileFunction('', [], { contextExtensions: [v] })));
for (const k of ['filename', 'columnOffset', 'lineOffset', 'cachedData', 'produceCachedData', 'importModuleDynamically']) {
  row(`Script ${k}`, (v) => typeof new vm.Script('1', { [k]: v }));
}
for (const k of ['displayErrors', 'breakOnSigint', 'timeout', 'contextName', 'contextOrigin', 'contextCodeGeneration', 'microtaskMode']) {
  // (what ep9 refuses: a timeout and a SIGINT watch)
  const refused = { breakOnSigint: true, timeout: 1 };
  row(`runInNewContext ${k}`, (v) => (refused[k] === v && v !== undefined ? 0 : vm.runInNewContext('1', {}, { [k]: v })));
}
for (const k of ['strings', 'wasm']) {
  row(`contextCodeGeneration.${k}`, (v) => vm.runInNewContext('1', {}, { contextCodeGeneration: { [k]: v } }));
  row(`codeGeneration.${k}`, (v) => typeof vm.createContext({}, { codeGeneration: { [k]: v } }));
}
for (const k of ['name', 'origin', 'codeGeneration', 'microtaskMode', 'importModuleDynamically']) {
  row(`createContext ${k}`, (v) => typeof vm.createContext({}, { [k]: v }));
}
row('createContext', (v) => typeof vm.createContext(v));
row('options of createContext', (v) => typeof vm.createContext({}, v));
row('isContext', (v) => vm.isContext(v));
row('context of runInContext', (v) => vm.runInContext('1', v));
row('context of script.runInContext', (v) => new vm.Script('1').runInContext(v));
row('options of runInThisContext', (v) => vm.runInThisContext('7', v));
row('code of runInThisContext', (v) => (typeof v === 'string' ? 0 : vm.runInThisContext(v)));

// compileFunction
const show = (name, f) => {
  let r;
  try {
    r = f();
    r = typeof r === 'object' && r ? JSON.stringify(r) : String(r);
  } catch (e) {
    r = `${e.name} ${e.code} ${e.message} ${e instanceof Error}`;
  }
  print(name, r);
};
show('sum', () => vm.compileFunction('return a + b', ['a', 'b'])(1, 2));
show('no params', () => vm.compileFunction('return arguments.length')(1, 2));
show('the function', () => {
  const f = vm.compileFunction('return this', ['a', 'b', 'c']);
  return [f.name, f.length, f() === globalThis];
});
show('scopes', () => vm.compileFunction('return x + y + z', ['z'], { contextExtensions: [{ x: 1, y: 5 }, { y: 2 }] })(3));
show('a context', () => {
  const c = vm.createContext({ s: 4 });
  const f = vm.compileFunction('return [s, typeof process, [] instanceof Array]', [], { parsingContext: c });
  return [...f(), f instanceof Function];
});
show('a body that ends early', () => vm.compileFunction('}); globalThis.zz = 1; (function () {'));
show('did not run', () => typeof globalThis.zz);
show('a comment at the end', () => vm.compileFunction('// c')());
show('new.target', () => vm.compileFunction('return new.target')());
show('strict', () => vm.compileFunction('"use strict"; return this')());
show('two of one name', () => vm.compileFunction('return a', ['a', 'a'])(1, 2));
show('let of a param', () => vm.compileFunction('let a', ['a']));
show('names', () => vm.compileFunction('return \u00e9 + \\u0061', ['\u00e9', 'a'])(1, 2));
{
  let reads = 0;
  const params = ['a', 'b'];
  Object.defineProperty(params, 1, { get() { reads++; return 'b'; } });
  show('reads of a param', () => [vm.compileFunction('return b', params)(1, 2), reads]);
}
{
  const { [Symbol.iterator]: iterator, join, filter, forEach } = Array.prototype;
  const fail = () => { throw new Error('a method of the program'); };
  Object.assign(Array.prototype, { [Symbol.iterator]: fail, join: fail, filter: fail, forEach: fail });
  let r;
  try {
    r = vm.compileFunction('return a - b - c', ['a', 'b'], { contextExtensions: [{ c: 1 }] })(5, 2);
  } catch (e) {
    r = e.message;
  }
  Object.assign(Array.prototype, { [Symbol.iterator]: iterator, join, filter, forEach });
  print('replaced methods of Array', r);
}
