// stress-every: 1000
// The names in the lines of `stack`: the own `name` of the function, the property that has it (`[as x]`), the
// class of the receiver, and the name that V8 infers from the place of a function with none.
const show = (label, stack) => {
  const lines = String(stack).split('\n').slice(1).map((l) => l.trim());
  // (node has frames of its own files; paths change from machine to machine)
  const mine = lines.filter((l) => !l.includes('node:'));
  print(`${label}: ${mine.join(' | ').replace(/(?:file:\/\/)?(?:[A-Za-z]:[\\/]|\/)[^ )]*[\\/]/g, '')}`);
};
const S = () => new Error('x').stack;
const nameIt = (n) => { function q() { return new Error().stack; } Object.defineProperty(q, 'name', { value: n }); return q; };
for (const n of ['a', 'a.b', 'a-b', '$x', '_y', 'ä', '日本', 'class', '9a', 'a b', '', '#p', 'x\u200d', '[x]', '<anonymous>', 'get a', 'Object', 'Object.x', 'Obj', 'anonymous', 'eval', '\ud83d\ude00', 'a\n']) {
  const o = {}; o.meth = nameIt(n); show('name ' + JSON.stringify(n), o.meth());
}
class Foo { }
for (const n of ['Foo', 'Foo.x', 'FooBar', 'x.meth', 'meth', 'x meth', 'xmeth']) { const o = new Foo(); o.meth = nameIt(n); show('Foo name ' + JSON.stringify(n), o.meth()); }
// The property that has the function.
{
  const f = function ff() { return S1(); }, S1 = () => new Error().stack;
  const o = { a: f, b: f };
  show('two props', o.a());
  class Q { }
  Q.prototype.p1 = f;
  class R extends Q { }
  R.prototype.p2 = f;
  show('two levels', new R().p1());
  const g = Object.create({ zz: f });
  g.other = 1;
  show('proto', g.zz());
  const h = { get x() { return f; } };
  show('getter returning', h.x());
  const sy = { [Symbol('k')]: f };
  show('symbol key', sy[Object.getOwnPropertySymbols(sy)[0]]());
  const ar = [f];
  show('index', ar[0]());
  const nonenum = {};
  Object.defineProperty(nonenum, 'hid', { value: f });
  show('nonenum', nonenum.hid());
  show('name found other fn', ({ ff: 1, other: f }).other());
  show('name shadow', (() => { const p = { ff: f }; const c = Object.create(p); c.ff = 1; return f.call(c); })());
  const acc = {};
  Object.defineProperty(acc, 'pp', { get: f });
  show('getter named ff', acc.pp);
  const big = {};
  for (let i = 0; i < 2000; i++) big['k' + i] = i;
  big.bb = f;
  show('dict', big.bb());
  show('on function', (() => { function host() { } host.m = f; return host.m(); })());
  show('on class static inherit', (() => { class A1 { static t() { return new Error().stack; } } class B1 extends A1 { } return B1.t(); })());
}
// The class of the receiver.
{
  const m = function mm() { return new Error().stack; };
  const mk = (o) => { show('t', m.call(o)); };
  mk(Object.create(new Map()));
  mk(Object.create(Foo.prototype));
  class T1 { get [Symbol.toStringTag]() { return 'Getter'; } }
  mk(new T1());
  class T2 { }
  T2.prototype[Symbol.toStringTag] = 'T2Tag';
  mk({ [Symbol.toStringTag]: '' });
  mk({ [Symbol.toStringTag]: 5 });
  mk(Promise.resolve());
  mk([]);
  mk(/x/);
  mk(new Date());
  mk(new (class extends Array { })());
  mk(new (class Sub extends Array { })());
  mk(new Uint8Array(1));
  mk(Buffer.alloc(1));
  mk(new Error('q'));
  mk(new TypeError('q'));
  mk(new (class MyE extends Error { })());
  mk(Math);
  mk(JSON);
  mk(Reflect);
  mk(process);
  mk((function () { return arguments; })());
  mk(function* gg() { }());
  mk(new Proxy(function f() { }, {}));
  mk(async () => { });
  mk(Object.setPrototypeOf({}, null));
  mk(Object.setPrototypeOf({}, Foo.prototype));
  mk(Foo.prototype);
  mk(Object.prototype);
  mk(Function.prototype);
  mk(new Foo().constructor);
  mk(m.bind());
  mk(class { static name = 'SN'; });
  mk(Reflect.construct(Foo, [], Map));
  mk(Reflect.construct(Map, [], Foo));
  mk(new Number(4));
  mk(new Intl.NumberFormat());
  mk(new WeakRef({}));
  mk(globalThis.console);
  mk(Object(Symbol()));
  mk(require);
  mk(new (function () { })());
  mk(new (function () { this.x = 1; }).constructor());
  const anon = { K: class { } };
  mk(new anon.K());
  const Bl = {};
  Bl.Inner = function () { };
  mk(new Bl.Inner());
  mk(Object.create(Object.create(null)));
  const { runInNewContext } = require('vm');
  mk(runInNewContext('({})'));
  mk(runInNewContext('this'));
  mk(runInNewContext('class Z{}; new Z'));
}
// Names from the place of the function.
{
  const e = {};
  const r = () => new Error().stack;
  e.a = e.b = function () { return new Error().stack; };
  show('chain', e.a());
  show('chain b', e.b());
  e.c = e.c || function () { return new Error().stack; };
  show('or', e.c());
  e.e = (function () { return new Error().stack; });
  show('paren', e.e());
  e.f = async function () { return new Error().stack; };
  e.f().then((s) => show('async', s));
  e.g = () => new Error().stack;
  show('arrow', e.g());
  let k = 'kk';
  e[k] = function () { return new Error().stack; };
  show('computed', e.kk());
  this.tt = function () { return new Error().stack; };
  show('this.', this.tt());
  e['a-b'] = function () { return new Error().stack; };
  show('str literal', e['a-b']());
  e[0] = function () { return new Error().stack; };
  show('num literal', e[0]());
  e.h = class { m() { return new Error().stack; } constructor() { this.s = new Error().stack; } };
  show('class', new e.h().m());
  show('class ctor', new e.h().s);
  e.i = { j: { k() { return new Error().stack; }, l: function () { return new Error().stack; } } };
  show('nested lit', e.i.j.k());
  show('nested lit2', e.i.j.l());
  const z = [function () { return new Error().stack; }];
  show('in array', z[0]());
  const w = wrap(function () { return new Error().stack; });
  show('wrap arg', w());
  function wrap(f) { return f; }
  e.x = wrap(function () { return new Error().stack; });
  show('wrap assigned', e.x());
  e.y = [function () { return new Error().stack; }];
  show('arr assigned', e.y[0]());
  (e.q = function () { return new Error().stack; });
  show('q', e.q());
  e.q.r = function () { return new Error().stack; };
  show('q.r', e.q.r());
  Foo.prototype.pm = function () { return new Error().stack; };
  show('proto', new Foo().pm());
  Foo.prototype.arrow = () => new Error().stack;
  show('proto arrow', new Foo().arrow());
  let v;
  v = function () { return new Error().stack; };
  show('v', v());
  e /* c */ .  com /* d */ = /* e */ function () { return new Error().stack; };
  show('comments', e.com());
  globalThis.gg = function () { return new Error().stack; };
  show('gg', gg());
  e.prototype = {};
  e.prototype.pp = function () { return new Error().stack; };
  show('e.prototype.pp', e.prototype.pp());
  e.un ??= function () { return new Error().stack; };
  show('??=', e.un());
}
