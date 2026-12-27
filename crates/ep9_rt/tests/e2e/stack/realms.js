// CallSite.getThis and getFunction of frames of two realms: both give them, whichever realm the function that
// asks has. Only strict code, a built-in function, what is below them and the code of a script or an eval have
// none.
'use strict';
const vm = require('node:vm');
const sloppy = new Function('return { mainMaker: function mainMaker() { return new Error("m"); }, viaMain: function viaMain(f) { return f(); } }')();
const { mainMaker, viaMain } = sloppy;
const context = vm.createContext({});
const get = (s) => vm.runInContext(s, context);
get('function ctxMaker() { return new Error("c"); } function viaCtx(f) { return f(); } const o = { m() { return new Error("o"); }, v(f) { return f(); } };');
const make = {
  'main below context': () => get('viaCtx')(mainMaker),
  'main below a method of the context': () => get('o').v(mainMaker),
  'context below main': () => viaMain(get('ctxMaker')),
  'method of the context': () => get('o').m(),
  'a script': () => get('new Error("s")'),
  'an eval': () => get('eval("new Error(1)")'),
  strict: () => mainMaker(),
};
const mine = new Set(['mainMaker', 'viaMain', 'ctxMaker', 'viaCtx', 'm', 'v', 'eval', null]);
const row = (e, sites) => sites.slice(0, 3).filter((s) => mine.has(s.getFunctionName()))
  .map((s) => `${s.getFunctionName()} ${typeof s.getThis()}/${typeof s.getFunction()}`).join(', ');
const inContext = vm.runInContext('(e, sites) => `${sites[0].getFunctionName()} ${typeof sites[0].getThis()}/${typeof sites[0].getFunction()}`', context);
const show = (title) => {
  for (const [name, f] of Object.entries(make)) {
    const { stack } = f();
    print(title, '|', name, '|', stack.includes('\n') ? 'text' : stack);
  }
};
show('none');
Error.prepareStackTrace = row;
show('main');
get('Error').prepareStackTrace = inContext;
show('both');
Error.prepareStackTrace = undefined;
show('context');

// Below a built-in function and strict code.
const below = new Function('X', `return {
  none() { X(); },
  map() { [1].map(X); },
  sort() { [2, 1].sort(() => X()); },
  valueOf() { +{ valueOf() { X(); return 1; } }; },
  apply() { Reflect.apply(X, null, []); },
  iterator() { for (const q of { *[Symbol.iterator]() { X(); yield 1; } }) ; },
  class() { new (class { constructor() { X(); } })(); },
  eval() { eval('X()'); },
};`)(new Function('let X = () => { X.stack = new Error("x").stack; }; return X;')());
Error.prepareStackTrace = (e, sites) => {
  const end = sites.findIndex((s) => s.getFunctionName() === 'use');
  const of = (s) => `${s.getFunctionName()} ${typeof s.getThis()}/${typeof s.getFunction()}`;
  return text = sites.slice(1, end + 1).map(of).join(', ');
};
let text;
const use = new Function('f', 'o', 'f.call(o);');
Object.defineProperty(use, 'name', { value: 'use' });
for (const [name, f] of Object.entries(below)) {
  use(f, below);
  print(name, '|', text);
}
