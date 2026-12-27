// stress-every: 1000
// CallSite objects: what Error.prepareStackTrace gets. V8 gives the receiver and the function of sloppy code only.
const path = require('node:path');
const NAMES = [
  'getTypeName', 'getFunctionName', 'getMethodName', 'getFileName', 'getLineNumber', 'getColumnNumber', 'getEvalOrigin',
  'isToplevel', 'isEval', 'isNative', 'isConstructor', 'isAsync', 'isPromiseAll', 'getPromiseIndex',
  'getScriptNameOrSourceURL', 'getScriptHash', 'getEnclosingLineNumber', 'getEnclosingColumnNumber', 'getPosition',
  'toString',
];
const clean = (v) => (typeof v === 'string' ? v.replaceAll(__dirname + path.sep, '') : v);
function sites(until) {
  const old = Error.prepareStackTrace;
  Error.prepareStackTrace = (e, s) => s;
  const o = {};
  Error.captureStackTrace(o, until);
  const s = o.stack;
  Error.prepareStackTrace = old;
  return s;
}
const describe = (v) => {
  if (v === undefined) return 'undefined';
  if (v === globalThis) return 'global';
  if (typeof v === 'function') return `function ${v.name}`;
  return typeof v === 'object' ? `object ${v?.constructor?.name}` : typeof v;
};
const show = (label, n = 1) => {
  for (const c of sites(show).slice(0, n)) {
    print(label);
    for (const name of NAMES) print(`  ${name}: ${clean(c[name]())}`);
    print(`  getThis: ${describe(c.getThis())}, getFunction: ${describe(c.getFunction())}`);
  }
};

{
  const [c] = sites();
  const proto = Object.getPrototypeOf(c);
  print(Reflect.ownKeys(proto).filter((k) => typeof k === 'string').join());
  print(Object.getPrototypeOf(proto) === Object.prototype, Reflect.ownKeys(c).length, JSON.stringify(c));
  print(Object.prototype.toString.call(c), c.constructor === Object);
  const d = Object.getOwnPropertyDescriptor(proto, 'getThis');
  print(d.writable, d.enumerable, d.configurable);
  for (const bad of [{}, 5, undefined]) {
    try {
      c.getFileName.call(bad);
    } catch (e) {
      print(`${e.name}: ${e.message}`);
    }
  }
}
function sloppy() {
  show('sloppy', 2);
}
sloppy();
function strict() {
  'use strict';
  show('strict');
}
strict();
class K {
  m() {
    show('method');
  }
  static s() {
    show('static');
  }
  get g() {
    show('getter');
  }
}
new K().m();
K.s();
new K().g;
const o = {
  a() {
    show('method of an object');
  },
  arrow: () => show('arrow'),
  sloppy,
};
o.a();
o.zz = o.a;
o.zz();
o.arrow();
o.other = sloppy;
o.other();
[1].forEach(function each() {
  show('forEach', 2);
});
eval('show("eval", 2)');
new Function('show', 'show("Function")')(show);
function Ctor() {
  show('sloppy constructor');
}
new Ctor();
sloppy.call(5);
sloppy.call(null);
(function* gen() {
  show('generator', 2);
})().next();
(async function as() {
  show('async, before the first await');
  await null;
  show('async, after it');
  await Promise.all([
    1,
    (async () => {
      await null;
      const last = sites().at(-1);
      print(last.isAsync(), last.getFunctionName());
      for (const c of sites()) print(`${c.isAsync()} ${c.isPromiseAll()} ${c.getPromiseIndex()} ${clean(String(c))}`);
    })(),
  ]);
})();
