// node:vm thrown errors (map M4 W8): node's arrow lines at the throw (displayErrors), none with
// displayErrors: false; a thrown value that is not an error.
const vm = require('node:vm');
const head = (e, n) => e.stack.split('\n').slice(0, n);
try {
  vm.runInThisContext('if (1) throw new RangeError("r")', 'x.js');
} catch (e) {
  for (const l of head(e, 4)) print(JSON.stringify(l));
}
try {
  vm.runInThisContext('\tthrow new Error("tab")', 'tab.js');
} catch (e) {
  for (const l of head(e, 3)) print(JSON.stringify(l));
}
try {
  vm.runInThisContext('let a = 1;\nthrow new Error("two")', { filename: 'two.js', lineOffset: 4 });
} catch (e) {
  for (const l of head(e, 3)) print(JSON.stringify(l));
  print(e.message);
}
try {
  vm.runInThisContext('throw new Error("q")', { filename: 'n.js', displayErrors: false });
} catch (e) {
  print(JSON.stringify(head(e, 1)[0]));
}
try {
  vm.runInThisContext('throw 5', 't.js');
} catch (e) {
  print('thrown', e);
}
try {
  vm.runInThisContext('throw {a: 1}', 't.js');
} catch (e) {
  print('thrown keys', Object.keys(e).join());
}
const made = vm.runInThisContext('new Error("made")', 'm.js');
print(JSON.stringify(head(made, 2)));
const ctx = vm.createContext({});
try {
  vm.runInContext('null.x', ctx, 'ctx.js');
} catch (e) {
  print('context error', e instanceof TypeError, e.constructor === vm.runInContext('TypeError', ctx));
  print(JSON.stringify(head(e, 1)[0]));
}
const s = new vm.Script('throw new Error("again")', { filename: 'again.js' });
for (let i = 0; i < 2; i++) {
  try {
    s.runInThisContext();
  } catch (e) {
    print(i, JSON.stringify(head(e, 1)[0]), e.stack.split('again.js:1').length - 1);
  }
}
// The arrow lines never change what leaves vm: a frozen error, a proxy whose set trap throws.
try {
  vm.runInThisContext('throw Object.freeze(new Error("frozen"))', 'f.js');
} catch (e) {
  print('frozen', Object.isFrozen(e), e.message);
}
globalThis.trapped = new Proxy(new Error('px'), {
  set() {
    throw new Error('trap');
  },
});
try {
  vm.runInThisContext('throw trapped', 'p.js');
} catch (e) {
  print('proxy', e === globalThis.trapped, e.message);
}
// The arrow names the line of the throw. An error made on another line and thrown later, or made
// in a helper, has no arrow in ep9rt (the stack names where it was made): never a wrong line
// (Codex rt-vm finding 8; node marks the line of the throw).
for (const code of ['{ const e = new Error("x");\nthrow e; }', '{ function mk() { return new Error("y"); }\nthrow mk(); }']) {
  try {
    vm.runInThisContext(code, 'w.js');
  } catch (e) {
    print('not line 1', e.message, !e.stack.startsWith('w.js:1\n'));
  }
}
