// node: 24.22.1
// stress-every: 100
// node:vm, the join of the global object of a context and its sandbox, for each kind of sandbox: accessors, fixed properties, a prototype,
// symbols and indexes, a proxy, a sandbox that runs code during the entry or the exit.
const vm = require('node:vm');
const shown = (o, k) => {
  const d = Object.getOwnPropertyDescriptor(o, k);
  if (!d) return 'none';
  const what = 'value' in d ? `v=${typeof d.value === 'function' ? 'function' : String(d.value)}` : `get=${typeof d.get} set=${typeof d.set}`;
  return `${what} ${+!!d.writable}${+d.enumerable}${+d.configurable}`;
};
const all = (o) => Reflect.ownKeys(o).map((k) => `${String(k)}:${shown(o, k)}`).join(', ');
let log = [];
const step = (label, f) => {
  log = [];
  let r;
  try {
    r = f();
    r = typeof r === 'object' && r ? JSON.stringify(r) : String(r);
  } catch (e) {
    r = `${e?.name} ${e?.message} ${e instanceof Error}`;
  }
  print(label, r, '|', log.join('; '));
};
// Each code runs in the context; each function gets the sandbox between two runs.
const run = (name, sandbox, ...steps) => {
  const context = vm.createContext(sandbox);
  for (const [i, one] of steps.entries()) {
    step(`${name} ${i}`, () => {
      const r = typeof one === 'function' ? one(sandbox) : vm.runInContext(one, context);
      return `${typeof r === 'object' && r ? JSON.stringify(r) : String(r)} {${all(sandbox)}}`;
    });
  }
};
run('plain', { a: 1, b: 'x' }, 'a + b', 'a = 5; b', 'var c = a + 1; c', 'c = 9; typeof c', (s) => { s.c = 77; s.d = 5; }, 'c + d', 'delete d',
  'typeof d', 'function f() { return c } f()', 'let q = 1; const w = 2; class K {}; q + w', 'q', 'this.z = 4',
  'delete this.z');
run('builtins', { Array: 5, other: 1 }, 'Array', 'typeof Object', (s) => { delete s.Array; }, 'typeof Array', (s) => { s.JSON = 'mine'; }, 'JSON',
  (s) => { delete s.JSON; }, 'typeof JSON');
run('accessors', {
  get x() { log.push('get x'); return 3; }, set x(v) { log.push(`set x ${v}`); }, get y() { return 1; },
}, 'x', 'x = 5', 'y = 2; y', '"use strict"; x = 6');
run('fixed', Object.defineProperty({}, 'r', { value: 1 }), 'r = 2; r');
run('defined in the context', {}, 'Object.defineProperty(this, "p", { value: 1, configurable: true }); p',
  'Object.defineProperty(this, "q", { get() { return 8; }, configurable: true, enumerable: true }); q', 'q');
run('a prototype', Object.create({ inherited: 1, set s(v) { log.push(`s ${v}`); } }), 'inherited', 's = 3', 'typeof toString', 'constructor === Object');
run('no prototype', Object.assign(Object.create(null), { a: 1 }), 'a', 'typeof toString', 'typeof hasOwnProperty');
run('symbols and indexes', { [Symbol('s')]: 1, 0: 'zero', 5: 'five', '-0': 1, 'a b': 2 }, 'this[0] + this[5]', 'this[0] = 9; this[0]', 'this["a b"]',
  'Object.getOwnPropertySymbols(this).length', '0 in this', '99 in this');
run('an array', [1, 2, 3], 'this[1]', 'length');
run('a string object', new String('abc'), 'this[0] + this[2]', 'length');
run('array prototype', Object.create([10, 20]), 'this[1]', 'length');
run('string prototype', Object.create(new String('xy')), 'this[0] + this[1]', 'length');
run('names', {}, 'typeof nope', 'nope', 'nope = 1', '"use strict"; nope2 = 1', 'nope', '"x" in this', 'x = undefined; "x" in this');
run('values of this realm', { o: {}, f() { return typeof this; } }, 'o instanceof Object', '({}) instanceof Object', 'f()', '(0, f)()', 'this.f()',
  'var g = this; g === globalThis');
run('a throw in the exit', { set v(x) { throw new Error(`setter ${x}`); } }, 'var v = 2; throw new Error("run")');
run('vm in vm', { vm, get deep() { log.push('deep'); return vm.runInNewContext('1+1'); } }, 'deep', 'vm.runInNewContext("this.q = 1; q", { r: 1 })');
{
  const S = { n: 0 };
  S.again = (code) => vm.runInContext(code, S);
  run('again inside', S, 'n = 1; again("n = 5; var m = 2; n"); n', 'm', 'var m = 3; again("m = 4"); m', 'again("var late = 1"); typeof late', 'late');
}
run('60 keys', Object.fromEntries(Array.from({ length: 60 }, (_, i) => [`k${i}`, i])), 'k0 + k59', 'k5 = 1; var n1 = 2; n1',
  (s) => { delete s.k7; s.k61 = 1; return Reflect.ownKeys(s).length; }, 'typeof k7 + k61', 'Object.keys(this).length');
run('a proxy whose traps throw', new Proxy({}, { set() { throw new Error('s'); } }), 'x = 1', 'throw 5');
{
  const S = { get me() { return this === S; } };
  step('the receiver of a getter', () => vm.runInNewContext('me', S));
}
{
  const c = vm.createContext(vm.constants.DONT_CONTEXTIFY);
  step('DONT_CONTEXTIFY', () => [vm.isContext(c), vm.runInContext('this', c) === c, typeof c.Array, vm.createContext(c) === c]);
  step('its names', () => {
    vm.runInContext('var a = 1; b = 2; let l = 3', c);
    c.z = 4;
    return `${shown(c, 'a')} ${shown(c, 'b')} ${shown(c, 'l')} ${vm.runInContext('z + l', c)}`;
  });
}
{
  const c = vm.createContext();
  const G = vm.runInContext('this', c);
  step('the global object', () => [G === c, G instanceof Object, Object.prototype.toString.call(G), typeof G.console, vm.createContext(c) === c]);
  // The realm of what a context can reach: its functions have its Function.prototype, its errors are its own.
  c.k = 1;
  step('realms', () => vm.runInContext(`
    const get = Object.getOwnPropertyDescriptor(globalThis, 'k').get ?? (() => 0);
    let caught = [];
    for (const f of [() => nothing, () => new Function('(')(), () => Error.captureStackTrace(1)]) try { f(); } catch (e) { caught.push(e instanceof Error); }
    [Object.getPrototypeOf(get) === Function.prototype, get.constructor('return this')() === globalThis, ...caught].join()`, c));
  step('a SyntaxError', () => {
    const f = (g) => { try { g(); } catch (e) { return e instanceof SyntaxError; } };
    return [f(() => vm.runInContext('1 +', c)), f(() => vm.runInThisContext('1 +')), f(() => new vm.Script('1 +').runInContext(c)),
      f(() => vm.compileFunction('1 +', [], { parsingContext: c }))];
  });
}
