// node: 24.22.1
// stress-every: 1000
// One context in many runs, contexts inside contexts, and what goes between them.
const vm = require('vm');
const log = (...a) => console.log(...a);
const T = (f) => {
  try {
    return f();
  } catch (e) {
    return `${e?.name} ${e?.code} ${e?.message}`;
  }
};
{
  const s = { n: 0 };
  const c = vm.createContext(s);
  for (let i = 0; i < 200; i++) vm.runInContext(`var v${i % 50} = ${i}; n++; function f${i % 7}() { return n }`, c);
  log(s.n, Object.keys(s).length, s.f3());
  for (let i = 0; i < 20; i++) {
    const x = vm.createContext({ i });
    if (vm.runInContext('i + 1', x) !== i + 1) log('bad');
  }
}
{
  const outer = vm.createContext({ vm, log });
  log(
    vm.runInContext(
      'const inner = vm.createContext({ q: 5 }); vm.runInContext("q *= 2; this.r = q; typeof vm", inner) + inner.r',
      outer,
    ),
  );
}
{
  const c = vm.createContext({});
  vm.runInContext(
    'globalThis.keep = []; class A { #p = 1; get p() { return this.#p } static s = 2 } let lex = 3; const k = 4;',
    c,
  );
  log(
    vm.runInContext('new A().p + A.s + lex + k', c),
    T(() => vm.runInContext('let lex = 5', c)),
    T(() => vm.runInContext('k = 1', c)),
    T(() => vm.runInContext('var lex', c)),
    c.lex,
    'A' in c,
    vm.runInContext('typeof A', c),
  );
}
{
  const c = vm.createContext({
    get x() {
      return 1;
    },
    set x(v) {
      this.y = v;
    },
  });
  log(vm.runInContext('x = 5; [x, y, delete x, typeof x]', c));
  const p = vm.createContext(Object.create({
    inherited: 1,
    get g() {
      return this.z;
    },
  }, { z: { value: 9, enumerable: true } }));
  log(
    vm.runInContext(
      '[inherited, g, "inherited" in this, hasOwnProperty.call(this, "inherited"), Object.keys(this)]',
      p,
    ),
  );
  vm.runInContext('inherited = 2', p);
  log(Object.keys(p), p.inherited);
}
{
  const s = vm.createContext();
  const E = vm.runInContext('Error', s);
  log(
    E === Error,
    T(() => vm.runInContext('null.x', s)),
    vm.runInContext('[] instanceof Array', s),
    vm.runInContext('[]', s) instanceof Array,
    require('util').inspect(vm.runInContext('({a:[1,new Map([[1,2]])]})', s)),
    Array.isArray(vm.runInContext('[1]', s)),
  );
  let r;
  try {
    vm.runInContext('throw new TypeError("z")', s);
  } catch (e) {
    r = [e instanceof TypeError, e.name, require('util').types.isNativeError(e)];
  }
  log(r);
}
for (
  const o of [
    { codeGeneration: { strings: false } },
    { codeGeneration: { wasm: false } },
    { name: 'nm', origin: 'http://a' },
    { microtaskMode: 'x' },
    { name: 1 },
    { origin: 1 },
    { codeGeneration: 1 },
    { codeGeneration: { strings: 1 } },
    null,
    1,
  ]
) {
  log(
    JSON.stringify(o),
    T(() => {
      const c = vm.createContext({}, o);
      return [T(() => vm.runInContext('eval("1+1")', c)), T(() => vm.runInContext('new Function("return 2")()', c))];
    }),
  );
}
log(T(() => vm.createContext(1)), T(() => vm.isContext(1)), vm.isContext({}), vm.isContext(vm.createContext({})));
{
  const s = {};
  log(vm.createContext(s) === s, vm.createContext(s) === s);
  const d = vm.createContext(vm.constants.DONT_CONTEXTIFY);
  log(
    vm.isContext(d),
    vm.runInContext('globalThis', d) === d,
    vm.runInContext('var zz = 1; zz', d),
    d.zz,
    T(() => vm.runInContext('Object.freeze(globalThis); "use strict"; globalThis.nn = 1; typeof nn', d)),
  );
}
