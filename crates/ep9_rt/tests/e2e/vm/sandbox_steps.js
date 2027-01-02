// node: 24.22.1
// stress-every: 5000
// Each way to reach a global of a context, and what the sandbox has after it.
const vm = require('vm');
const t = (code, mk = () => ({}), after) => {
  const s = mk();
  const c = vm.createContext(s);
  let r;
  try {
    r = vm.runInContext(code, c);
    r = typeof r === 'object' && r ? JSON.stringify(r) : String(r);
  } catch (e) {
    r = e.name + ': ' + e.message;
  }
  let k;
  try {
    k = JSON.stringify(Object.getOwnPropertyDescriptors(s), (_, v) => typeof v === 'function' ? 'fn' : v);
  } catch (e) {
    k = e.name;
  }
  console.log(JSON.stringify(code), '=>', r, k, after ? after(s, c) : '');
};
t('var a = 1; a');
t('var a; typeof a');
t('let b = 2; b');
t('function f() {}; typeof f');
t('const c = 1; class K {}; typeof K');
t('x = 5; x');
t('"use strict"; y = 5');
t('"use strict"; var y = 5; y');
t('this.z = 1; z');
t('globalThis.q = 1; q');
t('delete globalThis.q', () => ({ q: 1 }));
t('delete q', () => ({ q: 1 }));
t('v = 1; delete v; typeof v');
t('Object.defineProperty(this, "d", { value: 1 }); d');
t('Object.defineProperty(this, "d", { get() { return 7; }, configurable: true }); d');
t('Object.defineProperty(this, "d", { value: 1, writable: true, enumerable: true, configurable: true }); d = 3; d');
t('Object.defineProperty(this, "d", { value: 1 }); try { "use strict"; d = 5; } catch (e) { e.message } d');
t('"use strict"; Object.defineProperty(this, "d", { value: 1 }); d = 5');
t('g', () => ({
  get g() {
    return 4;
  },
}));
t('g = 9; g', () => ({
  get g() {
    return 4;
  },
}));
t('"use strict"; g = 9', () => ({
  get g() {
    return 4;
  },
}));
t('g = 9; g', () => ({
  set g(v) {
    this.w = v;
  },
}));
t('ro = 2; ro', () => Object.defineProperty({}, 'ro', { value: 1 }));
t('"use strict"; ro = 2', () => Object.defineProperty({}, 'ro', { value: 1 }));
t('var ro = 2; ro', () => Object.defineProperty({}, 'ro', { value: 1 }));
t('"use strict"; ro = 2', () => Object.defineProperty({}, 'ro', { value: 1, configurable: true }));
t('fz = 1; fz', () => Object.freeze({}));
t('var fz = 1; fz', () => Object.freeze({}));
t('"use strict"; var fz = 1; fz', () => Object.freeze({ a: 1 }));
t('a = 2; a', () => Object.freeze({ a: 1 }));
t('"use strict"; a = 2', () => Object.freeze({ a: 1 }));
t('p', () => Object.create({ p: 1 }));
t('p = 2; p', () => Object.create({ p: 1 }));
t('"p" in this', () => Object.create({ p: 1 }));
t('Object.keys(this)', () => Object.create({ p: 1 }, { o: { value: 1, enumerable: true } }));
t('this.hasOwnProperty("p")', () => Object.create({ p: 1 }));
t('for (var i in this) ;i', () => ({ a: 1, b: 2 }));
t(
  'Object.getOwnPropertyNames(this).filter((n) => /^[a-z]/.test(n) && n.length < 4)',
  () => ({ b: 1, a: 1, 2: 1, 1: 1 }),
);
t('Array = 5; Array', () => ({}));
t('Array === [].constructor', () => ({ Array }));
t('undefined = 1; typeof undefined');
t('"use strict"; undefined = 1');
t('NaN = 2; NaN');
t('var undefined = 1; undefined');
t('Infinity', () => ({ Infinity: 1 }));
t('this === globalThis');
t('this.constructor.name');
t('Object.prototype.toString.call(this)');
t('this.__proto__ = { zap: 1 }; typeof zap');
t('Object.setPrototypeOf(this, null); typeof toString');
t('Object.preventExtensions(this); nn = 1; typeof nn');
t('Object.freeze(this)', () => ({ a: 1 }));
t('Object.isExtensible(this)', () => Object.preventExtensions({}));
t('Object.seal(this); 1', () => ({ a: 1 }));
t('0 in this', () => [1, 2]);
t('this[0] = 5; this[0]', () => [1, 2]);
t('this[5] = 5; this.length', () => [1, 2]);
t('delete this[0]; this[0]', () => [1, 2]);
t('this[1.5] = 1; this["-1"] = 2; 3', () => ({}));
t('s = Symbol("a"); this[s] = 1; this[s]');
t('this[Symbol.toStringTag] = "T"; String(this)');
t('this[Symbol.iterator]', () => ({ [Symbol.iterator]: 4 }));
t('self === this', () => {
  const s = {};
  s.self = s;
  return s;
});
t('me = this; me === this');
t('inner = { a: this }; inner.a === this', () => ({}), (s, c) => s.inner.a === c);
t('x', () => new Proxy({ x: 1 }, {}));
t('y = 1; y', () =>
  new Proxy({}, {
    set() {
      return false;
    },
  }));
t('zz', () =>
  new Proxy({}, {
    get(t, k) {
      return typeof k === 'string' ? 'got ' + k : undefined;
    },
    has() {
      return true;
    },
  }));
t('var h = 1; h', () =>
  new Proxy({}, {
    defineProperty() {
      return false;
    },
  }));
t('delete this.q', () =>
  new Proxy({ q: 1 }, {
    deleteProperty() {
      return false;
    },
  }));
t('eval("var e1 = 1"); e1');
t('(0, eval)("var e2 = 1; function e3() {}"); typeof e3');
t('new Function("fx = 1")(); fx');
t('with ({ a: 1 }) { a = 2; nw = 3 } nw');
t('typeof nothing');
t('nothing');
t('nothing()');
t('this.nothing');
t('a++; a', () => ({ a: 1 }));
t('a += "x"; a', () => ({ a: 1 }));
t('a ??= 5; b ??= 6; b', () => ({ a: 1, b: null }));
t('[a, b] = [b, a]; a', () => ({ a: 1, b: 2 }));
t('({ a, ...r } = { a: 5, c: 6 }); r', () => ({}));
t('Object.defineProperty(this, "a", { get: undefined }); a', () => ({ a: 1 }));
t('Object.defineProperty(this, "a", { enumerable: false }); Object.keys(this)', () => ({ a: 1 }));
t('Object.defineProperties(this, { a: { value: 1 }, b: { get() { return 2; } } }); [a, b]');
t('Object.assign(this, { a: 1, b: 2 }); a + b');
t('Object.getOwnPropertyDescriptor(this, "a")', () => ({ a: 1 }));
t('Object.getOwnPropertyDescriptor(this, "Array")');
t('Object.getOwnPropertyDescriptor(this, "undefined")');
t('Object.getOwnPropertyDescriptor(globalThis, "globalThis")');
t('Reflect.set(this, "a", 1); a');
t('Reflect.set(this, "a", 1, {}); typeof a');
t('Reflect.get(this, "g", 5)', () => ({
  get g() {
    'use strict';
    return typeof this;
  },
}));
t('Object.create(this).a', () => ({ a: 1 }));
t('o = Object.create(this); o.a = 2; [a, o.a]', () => ({ a: 1 }));
t('o = Object.create(this); o.nn = 2; typeof nn');
t('o = Object.create(this); "a" in o', () => ({ a: 1 }));
{
  const c = vm.createContext({});
  vm.runInContext('var a = 1; let l = 2; const k = 3', c);
  console.log(vm.runInContext('a + l + k', c), c.a, c.l);
  try {
    vm.runInContext('let a = 1', c);
  } catch (e) {
    console.log(e.message);
  }
  try {
    vm.runInContext('var l', c);
  } catch (e) {
    console.log(e.message);
  }
  try {
    vm.runInContext('let l', c);
  } catch (e) {
    console.log(e.message);
  }
  try {
    vm.runInContext('let NaN', c);
  } catch (e) {
    console.log(e.message);
  }
  c.late = 5;
  console.log(vm.runInContext('late', c));
  delete c.late;
  console.log(vm.runInContext('typeof late', c));
  c.a = 9;
  console.log(vm.runInContext('a', c));
  delete c.a;
  console.log(vm.runInContext('typeof a', c));
}
{
  const c = vm.createContext(vm.constants.DONT_CONTEXTIFY);
  console.log(
    vm.runInContext('var a = 1; this === globalThis', c),
    c.a,
    vm.isContext(c),
    Object.keys(c),
    vm.runInContext('this', c) === c,
  );
  c.Array = 1;
  console.log(vm.runInContext('Array', c));
  Object.freeze(c);
  try {
    vm.runInContext('"use strict"; nn = 1', c);
  } catch (e) {
    console.log(e.name, e.message);
  }
}
