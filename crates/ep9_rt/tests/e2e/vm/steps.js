// node: 24.22.1
// stress-every: 100
// node:vm, the steps of each function: which options it reads, in which order, before and after which check; the methods and
// the parent class that a program replaces.
const vm = require('node:vm');
let log = [];
const watched = (o, name) => new Proxy(o, {
  get(t, k, r) { log.push(`${name}.${String(k)}`); return Reflect.get(t, k, r); },
  has(t, k) { log.push(`${name}?${String(k)}`); return Reflect.has(t, k); },
  ownKeys(t) { log.push(`${name}.keys`); return Reflect.ownKeys(t); },
  getOwnPropertyDescriptor(t, k) { log.push(`${name}.own ${String(k)}`); return Reflect.getOwnPropertyDescriptor(t, k); },
  getPrototypeOf(t) { log.push(`${name}.proto`); return Reflect.getPrototypeOf(t); },
});
const step = (label, f) => {
  log = [];
  let r;
  try {
    r = f();
    r = typeof r === 'object' ? 'object' : String(r);
  } catch (e) {
    r = `${e?.name} ${e?.code} ${e?.message}`;
  }
  print(label, r, '|', log.join('; '));
};
const code = (text) => ({ toString() { log.push('code'); return text; } });

const context = vm.createContext({ a: 3 });
const script = new vm.Script('1+1');
const full = () => ({
  filename: 'f.js', lineOffset: 1, columnOffset: 2, produceCachedData: false, displayErrors: true, breakOnSigint: false,
  contextName: 'n', contextOrigin: 'http://x.y', contextCodeGeneration: watched({ strings: true, wasm: true }, 'cg'),
  name: 'm', origin: 'http://q.r', codeGeneration: watched({ strings: true, wasm: true }, 'CG'),
});
for (const [name, make] of [['empty', () => ({})], ['full', full]]) {
  const o = () => watched(make(), 'o');
  step(`${name} new Script`, () => new vm.Script('1', o()));
  step(`${name} createScript`, () => vm.createScript('1', o()));
  step(`${name} script.runInThisContext`, () => script.runInThisContext(o()));
  step(`${name} script.runInContext`, () => script.runInContext(context, o()));
  step(`${name} script.runInNewContext`, () => script.runInNewContext({}, o()));
  step(`${name} script.runInNewContext(context)`, () => script.runInNewContext(context, o()));
  step(`${name} runInThisContext`, () => vm.runInThisContext('1', o()));
  step(`${name} runInContext`, () => vm.runInContext('a', context, o()));
  step(`${name} runInNewContext`, () => vm.runInNewContext('b', { b: 5 }, o()));
  step(`${name} runInNewContext(context)`, () => vm.runInNewContext('a', context, o()));
  step(`${name} createContext`, () => vm.createContext({}, o()));
  step(`${name} createContext(context)`, () => vm.createContext(context, o()));
  step(`${name} compileFunction`, () => vm.compileFunction('return a', ['a'], o())(9));
}
step('all options of compileFunction', () => vm.compileFunction('return a+b+c', ['a', 'b'], watched({
  filename: 'f', lineOffset: 0, columnOffset: 0, parsingContext: context, contextExtensions: [{ c: 5 }],
  produceCachedData: false, cachedData: undefined,
}, 'o'))(1, 2));
step('isContext of a proxy', () => vm.isContext(watched(context, 'c')));
step('a proxy of a context', () => vm.runInContext('a', watched(context, 'c')));

// The code is converted before the options are read, and the options are checked before the compile.
step('code, options', () => new vm.Script(code('1'), watched({ get filename() { log.push('filename'); return 5; } }, 'o')));
step('a symbol', () => new vm.Script(Symbol('x'), 5));
step('run options after the compile', () => vm.runInThisContext(code('1'), watched({ displayErrors: 5 }, 'o')));
step('the context first', () => vm.runInContext(code('1'), 5, watched({}, 'o')));
step('a copy of the options', () => vm.runInContext(code('a'), context, watched({ displayErrors: 5 }, 'o')));
step('a SyntaxError before the run options', () => vm.runInContext('1+', context, watched({ displayErrors: 5 }, 'o')));
step('the context options first', () => vm.runInNewContext(code('1'), 5, watched({ contextName: 5 }, 'o')));
step('then the object', () => vm.runInNewContext('1+', 5, watched({}, 'o')));
step('then the code', () => vm.runInNewContext('1+', {}, watched({ displayErrors: 4 }, 'o')));

// The functions of the module call the methods of Script.prototype, and those the method of its parent.
{
  const proto = vm.Script.prototype;
  const kept = {};
  for (const name of ['runInThisContext', 'runInContext', 'runInNewContext']) {
    const own = kept[name] = Object.getOwnPropertyDescriptor(proto, name);
    Object.defineProperty(proto, name, {
      get() {
        log.push(`get ${name}`);
        return function (...args) {
          log.push(`call ${name} ${args.length} ${this instanceof vm.Script} ${typeof args[0]} ${typeof args[1]}`);
          return own.value.apply(this, args);
        };
      },
      configurable: true,
    });
  }
  step('replaced: runInThisContext', () => vm.runInThisContext('1'));
  step('replaced: runInContext', () => vm.runInContext('a', context));
  step('replaced: runInNewContext', () => vm.runInNewContext('b', { b: 5 }));
  step('replaced: script.runInNewContext', () => script.runInNewContext({ b: 5 }));
  for (const name in kept) Object.defineProperty(proto, name, kept[name]);
  proto.runInThisContext = 5;
  step('replaced: no function', () => vm.runInThisContext('1'));
  Object.defineProperty(proto, 'runInThisContext', kept.runInThisContext);
}
{
  const parent = Object.getPrototypeOf(vm.Script);
  const own = Object.getOwnPropertyDescriptor(parent.prototype, 'runInContext');
  Object.defineProperty(parent.prototype, 'runInContext', {
    get() {
      log.push('get super');
      return function (...args) {
        log.push(`call super ${args.map((v) => (v === context ? 'context' : String(v)))}`);
        return own.value.apply(this, args);
      };
    },
    configurable: true,
  });
  step('super: runInThisContext', () => vm.runInThisContext('1'));
  step('super: runInContext', () => vm.runInContext('a', context));
  step('super: script.runInThisContext', () => script.runInThisContext());
  step('super: script.runInContext', () => script.runInContext(context, { displayErrors: false }));
  Object.defineProperty(parent.prototype, 'runInContext', own);

  Object.setPrototypeOf(vm.Script, function (...args) {
    log.push(`parent ${args.map((v) => typeof v)}`);
    return { z: 1 };
  });
  step('another parent', () => Reflect.ownKeys(new vm.Script('1')).join());
  step('another parent, createScript', () => Reflect.ownKeys(vm.createScript('1')).join());
  Object.setPrototypeOf(vm.Script, new Proxy(parent, {
    construct(f, args, target) { log.push(`construct ${args.slice(0, 4)}`); return Reflect.construct(f, args, target); },
  }));
  step('a proxy of the parent', () => new vm.Script('8', { filename: 'p.js', lineOffset: 3 }).runInThisContext());
  step('a proxy of the parent, runInThisContext', () => vm.runInThisContext('9'));
  Object.setPrototypeOf(vm.Script, null);
  step('no parent', () => new vm.Script('1'));
  Object.setPrototypeOf(vm.Script, parent);
  step('the parent again', () => new vm.Script('8').runInThisContext());
}

// Options that a program puts on Object.prototype: node reads them for an object, not for no options.
{
  let reads = 0;
  Object.defineProperty(Object.prototype, 'lineOffset', { get() { reads++; return 7; }, configurable: true });
  const head = (...args) => {
    try {
      return vm.runInThisContext(...args);
    } catch (e) {
      return e.stack.split('\n')[0];
    }
  };
  const lines = [head('null.x', 'pp.js'), head('null.x'), head('null.x', {}), reads];
  delete Object.prototype.lineOffset;
  print(lines.join());
}
{
  Object.prototype.name = 5;
  let r;
  try {
    r = vm.runInNewContext('1', {});
  } catch (e) {
    r = e;
  }
  delete Object.prototype.name;
  print(String(r.message));
}

step('a name for options', () => vm.runInContext('a', context, 'x.js'));
for (const v of [5, null, 0, '', [], () => 0, true]) {
  const shown = JSON.stringify(v) ?? 'function';
  step(`runInThisContext(${shown})`, () => vm.runInThisContext('1', v));
  step(`runInContext(${shown})`, () => vm.runInContext('a', context, v));
  step(`runInNewContext(${shown})`, () => vm.runInNewContext('1', {}, v));
  step(`script.runInNewContext(${shown})`, () => script.runInNewContext({}, v));
}

// Classes on top of Script, and other receivers.
{
  class Named extends vm.Script {
    constructor(...args) { super(...args); this.q = 1; }
    get z() { return 5; }
  }
  const s = new Named('q9 = 4; q9 + 1');
  step('a subclass', () => [s.runInThisContext(), s.z, s.q, s instanceof vm.Script, Object.getPrototypeOf(s) === Named.prototype].join());
  function F() {}
  F.prototype = { mark: 1 };
  const made = Reflect.construct(vm.Script, ['7'], F);
  step('another new.target', () => [made.mark, vm.Script.prototype.runInThisContext.call(made)].join());
  F.prototype = 5;
  step('no prototype', () => Object.getPrototypeOf(Reflect.construct(vm.Script, ['7'], F)) === Object.prototype);
  const thrower = new Proxy(function () {}, { get(t, k) { if (k === 'prototype') throw new Error('prototype'); return t[k]; } });
  step('the prototype before the compile', () => Reflect.construct(vm.Script, ['7+'], thrower));
  step('after the options', () => Reflect.construct(vm.Script, ['7+', 5], thrower));
  const { runInThisContext, runInContext, runInNewContext, createCachedData } = vm.Script.prototype;
  for (const [name, v] of [['{}', {}], ['undefined', undefined], ['prototype', vm.Script.prototype], ['[]', []], ['String', new String('a')], ['a proxy', new Proxy(script, {})], ['an heir', Object.create(script)]]) {
    step(`runInThisContext of ${name}`, () => runInThisContext.call(v));
    step(`runInThisContext of ${name}, options`, () => runInThisContext.call(v, 5));
    step(`runInContext of ${name}`, () => runInContext.call(v, context));
    step(`createCachedData of ${name}`, () => createCachedData.call(v));
  }
  step('runInNewContext of {}', () => runInNewContext.call({}, {}));
  step('runInNewContext of another object', () => runInNewContext.call({ runInContext(c, o) { return `${c === context} ${o}`; } }, context, 0));
  step('a call', () => vm.Script('1'));
  // A getter on options replaces Script.prototype.runInThisContext in the middle of runInThisContext.
  const origRunHere = Object.getOwnPropertyDescriptor(vm.Script.prototype, 'runInThisContext');
  step('replaced mid-call', () => {
    try {
      return vm.runInThisContext('1 + 2', {
        get filename() {
          log.push('replace');
          vm.Script.prototype.runInThisContext = function () { log.push('custom'); return 99; };
          return 'mid.js';
        },
      });
    } finally {
      Object.defineProperty(vm.Script.prototype, 'runInThisContext', origRunHere);
    }
  });
}
