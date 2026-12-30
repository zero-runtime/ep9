// stress-every: 30
// node:vm contexts (map M4 W8): a context is a realm; its global reads and writes the sandbox.
const vm = require('node:vm');
const ctx = { x: 2, o: { a: 1 } };
print('create', vm.createContext(ctx) === ctx, vm.isContext(ctx), vm.isContext({}), vm.isContext([]));
print('this', vm.runInContext('this', ctx) === ctx, vm.runInContext('this === globalThis', ctx));
print('global is not a context', vm.isContext(vm.runInContext('this', ctx)));
vm.runInContext('x += 40; var y = 17; function f() { return x; } z = 3; this.w = 4; let lex = 5;', ctx);
print('keys', Object.keys(ctx).join(), ctx.x, ctx.y, ctx.z, ctx.w, typeof ctx.f, ctx.lex);
ctx.x = 100;
print('live read', ctx.f(), vm.runInContext('lex + 1', ctx));
print('same object', vm.runInContext('o', ctx) === ctx.o);
const arr = vm.runInContext('[1, 2]', ctx);
print('realm', arr instanceof Array, Array.isArray(arr), vm.runInContext('Array', ctx) === Array);
print('builtin not on sandbox', 'Array' in ctx, vm.runInContext('typeof Array', ctx));
vm.runInContext('delete x', ctx);
print('deleted', 'x' in ctx, ctx.x);
print('desc', JSON.stringify(Object.getOwnPropertyDescriptor(ctx, 'y')));
print('redeclared var keeps the value', vm.runInNewContext('var a; a', { a: 1 }));
print('getter', vm.runInNewContext('g', { get g() { return 'G'; } }));
print('new context', vm.runInNewContext('a + b', { a: 1, b: 2 }), vm.runInNewContext('typeof globalThis'));
print('main globals', vm.runInNewContext('[typeof print, typeof process, typeof require, typeof setTimeout, typeof gc].join()'));
const s = { n: 1 };
vm.createContext(s);
const fn = vm.runInContext('(function () { n += 1; m = 7; return n; })', s);
s.n = 10;
print('closure', fn(), s.n, s.m);
s.later = 'L';
print('later', vm.runInContext('(function () { return typeof later; })', s)());
const c2 = vm.createContext({});
vm.runInContext('var A = 1; B = 2;', c2);
print('order', Object.keys(c2).join(), vm.runInContext('delete A', c2));
const inst = Object.create({ greet: 'hi' });
inst.who = 'there';
print('sandbox chain', vm.runInNewContext('greet + " " + who', inst));
const empty = vm.createContext();
print('default sandbox', typeof empty, Object.keys(empty).length, Object.getPrototypeOf(empty) === Object.prototype);
print('instanceof Object', vm.runInContext('globalThis instanceof Object', empty));
const nc = vm.createContext(vm.constants.DONT_CONTEXTIFY);
vm.runInContext('var q = 1', nc);
print('dont contextify', vm.isContext(nc), vm.runInContext('this', nc) === nc, nc.Array === Array, typeof nc.Array, nc.q);
print('constants', Object.keys(vm.constants).join(), Object.isFrozen(vm.constants), String(vm.constants.DONT_CONTEXTIFY));
// The accessors that join a sandbox key to the global are functions of the context's realm
// (Codex rt-vm finding 4): a sandbox of plain data gives the context no function of the main
// realm (node: a data property).
const plain = Object.assign(Object.create(null), { x: 1 });
print('forwarder realm', vm.runInNewContext("const d = Object.getOwnPropertyDescriptor(globalThis, 'x'); [d.get, d.set, d.value].every((f) => typeof f !== 'function' || f instanceof Function)", plain));
print('no main Function', vm.runInNewContext("const d2 = Object.getOwnPropertyDescriptor(globalThis, 'x'); (d2.get ? d2.get.constructor : Function)('return typeof process')()", plain));
// The exit keeps the descriptor of a property that the context defines; a var is a plain data
// property; a getter of the sandbox is not read, so the run's own throw leaves vm (Codex rt-vm
// finding 6).
const dd = {};
vm.runInNewContext("Object.defineProperty(globalThis, 'ro', { value: 2, writable: false, enumerable: false, configurable: false }); Object.defineProperty(globalThis, 'rc', { value: 3, writable: false, enumerable: true, configurable: true }); var vv = 1;", dd);
for (const k of ['ro', 'rc', 'vv']) print('copied', k, JSON.stringify(Object.getOwnPropertyDescriptor(dd, k)));
// An accessor keeps its descriptor too (check C2).
const ga = {};
vm.runInNewContext("Object.defineProperty(globalThis, 'g', { get() { return 1; }, configurable: false })", ga);
const gd = Object.getOwnPropertyDescriptor(ga, 'g');
print('copied g', typeof gd.get, gd.enumerable, gd.configurable, ga.g);
const acc = { get a() { throw new Error('getter'); }, set a(v) {} };
try {
  vm.runInNewContext('function a() {} throw new Error("first")', acc);
} catch (e) {
  print('first throw', e.message, 'get' in Object.getOwnPropertyDescriptor(acc, 'a'));
}
// A frozen Object.prototype in the context (Codex rt-vm finding 7).
print('frozen proto', vm.runInNewContext('Object.freeze(Object.prototype); [globalThis instanceof Object, typeof toString, typeof hasOwnProperty].join()', {}));
