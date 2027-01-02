// node: 24.22.1
// stress-every: 5000
// The checks of the arguments of node:vm, in their order, with their codes and texts.
const vm = require('vm');
const show = (n, f) => {
  try {
    const r = f();
    console.log(n, 'ok', typeof r);
  } catch (e) {
    console.log(n, e?.name, e?.code, String(e?.message).split('\n')[0]);
  }
};
const S = (v) =>
  typeof v === 'symbol'
    ? 'sym'
    : typeof v === 'function'
    ? 'fn'
    : typeof v === 'bigint'
    ? 'big'
    : v instanceof Uint8Array
    ? 'u8'
    : JSON.stringify(v);
const bad = [1, 'x', null, true, () => {}, {}];
for (const o of bad) {
  show('Script opts ' + S(o), () => new vm.Script('1', o));
  show('createContext ' + S(o), () => vm.createContext(o));
  show('cc opts ' + S(o), () => vm.createContext({}, o));
  show('isContext ' + S(o), () => vm.isContext(o));
  show('runInContext ' + S(o), () => vm.runInContext('1', o));
  show('runInContext opts ' + S(o), () => vm.runInContext('1', vm.createContext(), o));
  show('runInNewContext ' + S(o), () => vm.runInNewContext('1', o));
  show('compileFunction ' + S(o), () => vm.compileFunction(o));
  show('cf params ' + S(o), () => vm.compileFunction('', o));
  show('cf opts ' + S(o), () => vm.compileFunction('', [], o));
  show('measure ' + S(o), () => vm.measureMemory(o));
}
for (
  const k of [
    'filename',
    'lineOffset',
    'columnOffset',
    'displayErrors',
    'timeout',
    'breakOnSigint',
    'cachedData',
    'produceCachedData',
    'importModuleDynamically',
    'contextName',
    'contextOrigin',
    'contextCodeGeneration',
    'microtaskMode',
    'name',
    'origin',
    'codeGeneration',
    'parsingContext',
    'contextExtensions',
  ]
) {
  for (const v of bad) {
    const o = { [k]: v };
    // (a run with a limit is no question of the checks)
    const limited = (k === 'timeout' && v === 1) || (k === 'breakOnSigint' && v === true);
    show(`Script ${k} ${S(v)}`, () => new vm.Script('1', o));
    if (!limited) show(`runN ${k} ${S(v)}`, () => vm.runInNewContext('1', {}, o));
    show(`cc ${k} ${S(v)}`, () => vm.createContext({}, o));
    show(`cf ${k} ${S(v)}`, () => vm.compileFunction('return 1', [], o));
    if (!limited) show(`sr ${k} ${S(v)}`, () => new vm.Script('1').runInThisContext(o));
  }
}
for (const v of [{ strings: 1 }, { wasm: 'x' }, { strings: false, wasm: false }]) {
  show('cg ' + S(v), () => vm.createContext({}, { codeGeneration: v }));
  show('ccg ' + S(v), () => vm.runInNewContext('1', {}, { contextCodeGeneration: v }));
}
for (const v of [{ mode: 'x' }, { execution: 1 }, { mode: 'detailed' }]) show('mm ' + S(v), () => vm.measureMemory(v));
for (
  const v of [
    '1;',
    '(',
    'let let',
    'return 1',
    'await 1',
    'import("x")',
    'import x from "y"',
    '#!/a\n1',
    '<!-- x',
    undefined,
    {},
    {
      toString() {
        return '1+1';
      },
    },
  ]
) show('code ' + S(v), () => new vm.Script(v));
show('call', () => vm.Script('1'));
show('recv', () => vm.Script.prototype.runInThisContext.call({}));
show('recv2', () => vm.Script.prototype.createCachedData.call({}));
console.log(
  Object.keys(vm).join(),
  Object.keys(vm.constants),
  Object.getOwnPropertyNames(vm.Script.prototype),
  vm.Script.length,
  vm.createContext.length,
  vm.compileFunction.length,
  vm.runInContext.length,
);
const s = new vm.Script('1', { produceCachedData: true });
console.log(
  Object.keys(s),
  s.cachedDataProduced,
  s.cachedData?.constructor.name,
  s.sourceMapURL,
  new vm.Script('1\n//# sourceMappingURL=abc').sourceMapURL,
);
