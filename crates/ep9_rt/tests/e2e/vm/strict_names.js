// node: 24.22.1
// stress-every: 1000
// Names of a context from strict code and from eval: which object gets them, and the texts of V8 for a store that it
// refuses.
const vm = require('vm');
const t = (code, mk = () => ({})) => {
  const c = vm.createContext(mk());
  try {
    console.log(code, '=>', String(vm.runInContext(code, c)));
  } catch (e) {
    console.log(code, '=>', e.name + ': ' + e.message);
  }
};
const ro = () => Object.defineProperty({}, 'ro', { value: 1 });
t('"use strict"; this.ro = 2', ro);
t('"use strict"; globalThis["ro"] = 2', ro);
t('"use strict"; Object.defineProperty(this, "d", { value: 1 }); this.d = 5');
t('"use strict"; Object.defineProperty(this, "d", { value: 1 }); d = 5');
t('"use strict"; NaN = 1');
t('"use strict"; this.NaN = 1');
t('"use strict"; undefined = 1');
t('"use strict"; eval("ro = 2")', ro);
t('"use strict"; eval("nn = 2")');
t('"use strict"; eval("p = 2"); p', () => Object.create({ p: 1 }));
t('Object.defineProperty(this, "ro", { value: 3 })', ro);
t('Reflect.defineProperty(this, "ro", { value: 3 })', ro);
t('"use strict"; delete this.ro', ro);
t('"use strict"; delete this.NaN');
t('Reflect.preventExtensions(this)');
t('Reflect.set(this, "ro", 2)', ro);
t('Object.isFrozen(this)');
t('Object.isSealed(this)');
t('Reflect.isExtensible(this)');
t('{ function q() {} } typeof q');
t('eval("{ function q() {} }"); typeof q');
t('eval("{ function q() {} }"); q', () => ({ q: 5 }));
t('eval("function q() {}"); typeof q', () => ({ q: 5 }));
t('eval("var q; q")', () => ({ q: 5 }));
t('eval("var q"); Object.keys(this)');
t('eval("var q"); delete q; typeof q');
t('eval("var ro; ro")', ro);
t('var ro; ro', ro);
t('let ro = 5; ro', ro);
t('let p = 5; p', () => ({ p: 1 }));
t('eval("let p = 5"); p', () => ({ p: 1 }));
t('let Array = 5; Array');
t('(function () { return typeof this.Array })()');
t('(() => this === globalThis)()');
t('(function () { return this === globalThis })()');
t('class A { static x = this; } A.x === A');
t('async function f() {} typeof f');
t('function* g() {} typeof g');
t('var [a, b] = [1, 2]; a + b');
t('for (var i = 0; i < 3; i++); i');
t('try { throw 1 } catch (e) { var e = 5 } typeof e');
t('if (true) function q() { return 1 } typeof q');
t('x = y = 5; x + y');
t('label: for (;;) break label; 5');
t('typeof q; function q() {}');
t('q(); function q() { zz = 1 } zz');
t('Function("return this")() === globalThis');
t('new Function("a", "return a + typeof b")(1)');
t('setTimeout');
t('typeof require + typeof process + typeof console + typeof URL + typeof Buffer + typeof Intl + typeof SharedArrayBuffer');
