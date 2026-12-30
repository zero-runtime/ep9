// The end of the native stack, through each construct that uses it: JS gets a RangeError or the
// result of the construct, and the process goes on. Run at small and large --stack-size, in T0
// and in forced T1, by `ep9` and by `ep9 run` (which adds the rows of node's modules).
//
// The name of a row is printed first, so an abort shows which row it was.
let n = 0;
// The number in a new text: a compile at each level (the eval cache keeps 64 texts).
const id = () => n % 100;
// The same for a recursion that uses no native stack in T0. It has 30,000 levels or more, and a
// compile at each of them would take most of the time: after 40 texts the cache has them all.
const few = () => n % 40;
let left_out = '';
const GE = eval;
const GF = Object.getPrototypeOf(function* () {}).constructor;
const AF = Object.getPrototypeOf(async function () {}).constructor;
const nest = (d, a, b, c) => a.repeat(d) + b + c.repeat(d);
const boxes = (d) => { let a = []; for (let i = 0; i < d; i++) a = [a]; return a; };
const chain = (d) => { let a = {}; for (let i = 0; i < d; i++) a = { a }; return a; };

// 1. Recursion with no end. It must throw the RangeError of the stack.
const endless = {
  'plain calls': () => { function f() { n++; return f() + 1; } f(); },
  'direct eval, one text': () => { function f() { n++; return eval('f()'); } f(); },
  'direct eval, new texts': () => { function f() { n++; return eval('f(); ' + few()); } f(); },
  'indirect eval, one text': () => { globalThis.fg = () => { n++; return GE('fg()'); }; fg(); },
  'indirect eval, new texts': () => { globalThis.fg = () => { n++; return GE('fg(); ' + id()); }; fg(); },
  'indirect eval with lazy functions': () => {
    const texts = Array.from({ length: 100 }, (_, k) => `function g${k}() { return fg(); } ${' '.repeat(1200)} g${k}()`);
    globalThis.fg = () => GE(texts[n++ % 100]);
    fg();
  },
  'new Function, one text': () => { globalThis.fg = () => { n++; return new Function('return fg()')(); }; fg(); },
  'new Function, new texts': () => { globalThis.fg = () => { n++; return new Function('return fg() + ' + few())(); }; fg(); },
  'new GeneratorFunction': () => { globalThis.fg = () => { n++; return new GF('yield fg() + ' + id())().next(); }; fg(); },
  'eval in a getter': () => { const o = { get x() { n++; return eval('o.x + ' + id()); } }; o.x; },
  'eval in a Proxy trap': () => { const o = new Proxy({}, { get() { n++; return eval('o.x + ' + id()); } }); o.x; },
  'eval in a callback': () => { function f() { n++; [0].forEach(() => eval('f(); ' + id())); } f(); },
  'eval in toString': () => { const o = { toString() { n++; return eval('String(o) + ' + id()); } }; String(o); },
  'eval in a class field': () => { class A { x = eval('n++; new A'); } new A(); },
  'JSON.parse, reviver': () => { function f() { n++; JSON.parse('[1]', f); } f(); },
  'JSON.stringify, toJSON': () => { const o = { toJSON() { n++; return JSON.stringify(o); } }; JSON.stringify(o); },
  'JSON.stringify, replacer': () => { function f() { n++; JSON.stringify([1], f); } f(); },
  'Array.prototype.sort': () => { function f() { n++; [2, 1].sort(f); } f(); },
  'TypedArray.prototype.sort': () => { function f() { n++; new Int8Array([2, 1]).sort(f); } f(); },
  'replace with a string': () => { function f() { n++; 'a'.replace('a', f); } f(); },
  'replace with a RegExp': () => { function f() { n++; 'a'.replace(/a/, f); } f(); },
  'replaceAll': () => { function f() { n++; 'aa'.replaceAll(/a/g, f); } f(); },
  'toString': () => { const o = { toString() { n++; return '' + o; } }; '' + o; },
  'Symbol.toPrimitive': () => { const o = { [Symbol.toPrimitive]() { n++; return o * 1; } }; o * 1; },
  'class fields': () => { class A { x = (n++, new A()); } new A(); },
  'static fields': () => { function f() { n++; class A { static x = f(); } } f(); },
  'constructors': () => { class A { constructor() { n++; new B(); } } class B extends A {} new B(); },
  'class heritage': () => { function f() { n++; class A extends f() {} } f(); },
  'Reflect.construct': () => { function F() { n++; Reflect.construct(F, []); } new F(); },
  'generators': () => { function* f() { n++; yield* f(); } f().next(); },
  'spread of a generator': () => { function* f() { n++; yield [...f()]; } f().next(); },
  'an accessor in a host callback': () => { const o = { get x() { n++; return [1].map(() => o.x); } }; o.x; },
  'a setter': () => { const o = { set x(v) { n++; o.x = v; } }; o.x = 1; },
  'Proxy get': () => { const p = new Proxy({}, { get() { n++; return p.x; } }); p.x; },
  'Proxy ownKeys': () => { const p = new Proxy({}, { ownKeys() { n++; return Object.keys(p); } }); Object.keys(p); },
  'Proxy apply': () => { const P = new Proxy(function () {}, { apply() { n++; return P(); } }); P(); },
  'Proxy construct': () => { const P = new Proxy(function () {}, { construct() { n++; return new P(); } }); new P(); },
  'Function.prototype.apply': () => { function f() { n++; f.apply(null, arguments); } f(1, 2); },
  'bound functions': () => { let g; function f() { n++; g(); } g = f.bind(null); g(); },
  'instanceof': () => { const C = { [Symbol.hasInstance]() { n++; return 1 instanceof C; } }; 1 instanceof C; },
  'an iterator': () => { const o = { [Symbol.iterator]() { n++; return [...o]; } }; [...o]; },
  'Array.from': () => { function f() { n++; return Array.from([1], f); } f(); },
  'Map.prototype.forEach': () => { const m = new Map([[1, 1]]); function f() { n++; m.forEach(f); } f(); },
  'RegExp exec': () => {
    class R extends RegExp { exec() { n++; return this[Symbol.match]('a'); } }
    new R('a')[Symbol.match]('a');
  },
  'flat of a cyclic array': () => { const a = []; a[0] = a; a.flat(Infinity); },
};

// 2. The error is caught at the deepest level: each level gets a value and goes on.
const caught = {
  'try in a direct eval, one text': () => {
    function dir() { return eval('try { dir() } catch (e) { e.name }'); }
    return dir();
  },
  'try in a direct eval, new texts': () => {
    // In T0 the last 2,000 levels compile a new text. The deepest level gives its number, which can be 0.
    n = 0;
    function dir() { n++; return eval('try { dir() } catch (e) { e.name; ' + (n < 28000 ? few() : n) + ' }'); }
    const r = dir();
    return typeof r === 'number' ? 'RangeError' : r;
  },
  'try around a direct eval': () => {
    function dir(k) { try { return eval('dir(' + (k + 1) % 40 + ')'); } catch (e) { return e.name; } }
    return dir(0);
  },
  'try in an indirect eval': () => {
    globalThis.fg = () => { n++; return GE('try { fg() } catch (e) { e.name; }'); };
    return fg();
  },
  'try in new Function': () => {
    globalThis.fg = () => { n++; return new Function('try { return fg() } catch (e) { return e.name; }')(); };
    return fg();
  },
  'try in a Proxy trap': () => {
    const o = new Proxy({}, { get() { return eval('try { o.x } catch (e) { e.name }'); } });
    return o.x;
  },
  'try in a callback': () => {
    let r;
    function f() { [0].forEach(() => { r = eval('try { f(); r } catch (e) { e.name }'); }); }
    f();
    return r;
  },
};

// 3. Deep data and deep texts: a result, or an error that names a limit.
const deep = {
  'JSON.parse': () => JSON.parse(nest(200000, '[', '', ']')),
  'JSON.parse with a reviver': () => JSON.parse(nest(9000, '[', '', ']'), (k, v) => v),
  'JSON.stringify': () => JSON.stringify(boxes(9000)).length,
  'String of an array': () => String(boxes(20000)).length,
  'toLocaleString of an array': () => boxes(20000).toLocaleString().length,
  'flat': () => boxes(20000).flat(Infinity).length,
  'a chain of proxies': () => { let p = {}; for (let i = 0; i < 100000; i++) p = new Proxy(p, {}); return p.x; },
  'a chain of bound functions': () => { let f = () => 1; for (let i = 0; i < 100000; i++) f = f.bind(null); return f(); },
  'an async function': () => { async function f() { n++; await f(); } f().catch(() => {}); },
  'an async generator': () => { async function* f() { n++; yield* f(); } f().next().catch(() => {}); },
  'RegExp groups': () => new RegExp(nest(1000, '(', 'a', ')')).test('a'),
  'RegExp groups, too many': () => { try { new RegExp(nest(50000, '(', 'a', ')')).test('a'); } catch (e) { return e.name; } },
  'RegExp lookaheads': () => new RegExp(nest(1000, '(?=', 'a', ')')).test('a'),
  'RegExp repeats': () => new RegExp(nest(1000, '(?:', 'a', ')*')).test('b'),
  'RegExp classes': () => new RegExp(nest(1000, '[', 'a', ']'), 'v').test('a'),
  'RegExp over a long text': () => /^(a|b)*$/.test('ab'.repeat(100000)),
  'a deep eval text': () => eval(nest(3000, '[', '', ']')).length,
  'a deep indirect eval text': () => GE(nest(3000, '(', '1', ')')),
  'nested functions in an eval text': () => GE(nest(200, '(function () { return ', '1', '; })()')),
  'a deep new Function': () => new Function('return ' + nest(3000, '[', '', ']'))().length,
  'a deep string': () => { let s = 'a'; for (let i = 0; i < 100000; i++) s = i & 1 ? s + 'b' : 'b' + s; return s.charCodeAt(5); },
};

// 4. One step on each of the last levels of a stack of host callbacks.
const steps = {
  'a direct eval': (k) => eval('1 + ' + k),
  'an eval with a class': (k) => eval(`class A { #x = ${k}; static s = 2; get y() { return this.#x; } } new A().y`),
  'an indirect eval': (k) => GE('function g() { return 1; } '.repeat(100) + 'g() + ' + k),
  'an eval with a syntax error': (k) => eval('1 + *' + k),
  'a deep eval': (k) => eval(nest(500, '[', k, ']')),
  'an eval with a RegExp': (k) => eval('/(a(b(c)))' + k + '/v.test("abc")'),
  'new Function': (k) => new Function('a', 'return a + ' + k)(1),
  'new AsyncFunction': (k) => { new AF('a', 'return a + ' + k)(1); },
  'new RegExp': (k) => new RegExp('(a|b' + k + ')+c', 'i').test('aac'),
  'JSON': (k) => JSON.parse(JSON.stringify({ a: [k, { b: 'x' }] }), (_, v) => v),
  'a sort': (k) => [k, 3, 2, 1].sort((a, b) => a - b).toString(),
  'a replace': (k) => ('ab' + k).replace(/(a)(b)/g, (m, a, b) => b + a),
  'Intl and dates': (k) => (1234.5 + k).toLocaleString('de') + new Date(k).toISOString(),
  'normalize and case': (k) => ('\u00c4\u0130' + k).normalize('NFD').toLowerCase().localeCompare('a'),
  'BigInt': (k) => ((3n ** 200n) / BigInt(k + 7)).toString(7),
  'an error with a stack': (k) => { try { null.x; } catch (e) { return e.stack.length + k; } },
  'a class with fields': (k) => { class A { x = k; #y = 1; static { this.z = 1; } } return new A().x; },
  'a generator': (k) => { function* g() { yield k; yield 2; } return [...g()].length; },
  'gc': (k) => { if (k % 8 === 0) gc(); },
};

if (typeof require === 'function') {
  // A module that does not fit on the stack gives no rows: node:util runs a RegExp, which needs
  // 2 MiB, and a context of node:vm needs more than that in a debug build.
  const fits = (f) => {
    try { return f(); } catch (e) {
      if (e.name !== 'RangeError') throw e;
      left_out = ', but not each module fits';
    }
  };
  const vm = fits(() => require('vm'));
  const closed = vm && fits(() => vm.createContext({}, { codeGeneration: { strings: false } }));
  const util = fits(() => require('util'));
  if (closed) Object.assign(endless, {
    'vm.runInThisContext': () => { globalThis.fg = () => { n++; return vm.runInThisContext('fg() + ' + id()); }; fg(); },
    'vm.Script': () => { const s = new vm.Script('fg()'); globalThis.fg = () => { n++; return s.runInThisContext(); }; fg(); },
    'vm.runInContext': () => {
      const c = vm.createContext({ f() { n++; return vm.runInContext('f() + ' + id(), c); } });
      c.f();
    },
    'eval in vm.runInContext': () => {
      const c = vm.createContext({ f() { n++; return vm.runInContext(`eval("f() + ${id()}")`, c); } });
      c.f();
    },
    'vm.compileFunction': () => { globalThis.fg = () => { n++; return vm.compileFunction('return fg() + ' + few())(); }; fg(); },
    'a refused eval': () => {
      const c = vm.createContext(
        { f() { n++; return vm.runInContext('try { eval("1") } catch (e) { f() }', c); } },
        { codeGeneration: { strings: false } },
      );
      c.f();
    },
  });
  if (util) Object.assign(endless, {
    'util.inspect.custom': () => { const o = { [util.inspect.custom]() { n++; return util.inspect(o); } }; util.inspect(o); },
    'structuredClone': () => { const o = { get x() { n++; return structuredClone(o); } }; structuredClone(o); },
  });
  if (util) Object.assign(deep, {
    'util.inspect': () => util.inspect(chain(5000), { depth: Infinity }).length,
    'util.inspect of proxies': () => {
      let p = {};
      for (let i = 0; i < 1000; i++) p = new Proxy(p, {});
      return util.inspect(p, { depth: Infinity, showProxy: true }).length;
    },
    'structuredClone of a chain': () => typeof structuredClone(chain(5000)),
  });
  if (closed) Object.assign(steps, {
    'vm': (k) => vm.runInThisContext('1 + ' + k),
    'a refused eval': (k) => vm.runInContext(`try { eval("${k}"); } catch (e) { if (!/^(EvalError|RangeError)$/.test(e.name)) throw e; }`, closed),
    'a refused new Function': (k) => vm.runInContext(`try { Function("${k}"); } catch (e) { if (!/^(EvalError|RangeError)$/.test(e.name)) throw e; }`, closed),
  });
  if (util) Object.assign(steps, {
    'util.inspect': (k) => util.inspect({ a: [k, new Map([[1, { b: 2 }]])] }, { depth: 5 }),
    'URL': (k) => new URL('../x?y=' + k, 'https://\u00e4.example/a/b').href,
  });
}

const LIMIT = 'RangeError Maximum call stack size exceeded';
// By name: an error can come from the realm of a vm context.
const text = (e) => (typeof e?.name === 'string' ? e.name + ' ' + e.message : 'threw ' + typeof e);
let bad = 0;
function report(name, good, result) {
  if (!good) bad++;
  print(name, good ? 'ok' : 'BAD: ' + result);
}
for (const name in endless) {
  print('endless:', name);
  let r = 'returned';
  try { endless[name](); } catch (e) { r = text(e); }
  report(name, r === LIMIT, r);
}
for (const name in caught) {
  print('caught:', name);
  let r;
  try { r = caught[name](); } catch (e) { r = text(e); }
  report(name, r === 'RangeError', r);
}
for (const name in deep) {
  print('deep:', name);
  let r = 'returned';
  try { deep[name](); } catch (e) { r = text(e); }
  report(name, r === 'returned' || r.startsWith('RangeError') || r.startsWith('SyntaxError'), r);
}
for (const name in steps) {
  print('steps:', name);
  const step = steps[name];
  let left = 40;
  let r = 'ok';
  // Each level catches what the next one throws, does the step and goes back. (A build with no
  // optimization has room for a few levels only, and in T1 on 1 MiB for none.)
  function f() {
    try { [0].forEach(f); } catch (e) { if (text(e) !== LIMIT) r = text(e); }
    if (left > 0) {
      left--;
      try { step(left); } catch (e) {
        if (!/^(RangeError|SyntaxError) /.test(text(e))) r = text(e);
      }
    }
  }
  try { f(); } catch (e) { if (text(e) !== LIMIT) r = text(e); }
  report(name, r === 'ok', r);
}
print(bad === 0 ? 'all ok' + left_out : bad + ' BAD');
