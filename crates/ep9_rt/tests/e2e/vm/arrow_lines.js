// node: 24.22.1
// stress-every: 300
// node:vm, the arrow lines in front of the stack of an error that leaves vm: which place they mark, with and without offsets, and
// what happens to values that are no plain errors.
const vm = require('node:vm');
const arrow = (e) => {
  if (e === null || typeof e !== 'object') return `no object ${String(e)}`;
  if (typeof e.stack !== 'string') return `a stack of type ${typeof e.stack}`;
  // (up to the head of the stack)
  const end = e.stack.search(/\n\s+at /);
  return JSON.stringify(end < 0 ? e.stack : e.stack.slice(0, end));
};
const attempt = (label, f) => {
  try {
    print(label, 'no error', String(f()));
  } catch (e) {
    print(label, arrow(e), e instanceof Error);
  }
};
const codes = [
  'let x = ;', 'foo bar', 'throw new Error("a")', '  throw new Error("a")', '\n\nthrow new TypeError("b")', 'null.x', 'a.b.c',
  'undefinedName', 'x = {}; x.y.z', 'throw 5', 'throw null', 'throw { stack: 5 }', 'throw {}',
  'throw function () {}', '\tnull.x', 'if (1) {\n  \t throw new RangeError("tab")\n}', '\u00e9\u00e9 = null; \u00e9\u00e9.x',
  '"\u{1F600}"; null.x', 'throw new Error("multi\\nline")', 'break', '\r\n\r\nnull.y', '\u2028null.z',
  'x = 1; x?.y; null . x',
];
for (const [i, code] of codes.entries()) {
  print(JSON.stringify(code));
  attempt(`${i} this`, () => vm.runInThisContext(code, 'f.js'));
  attempt(`${i} new`, () => vm.runInNewContext(code, {}, 'f.js'));
  attempt(`${i} offsets`, () => vm.runInNewContext(code, {}, { filename: 'f.js', lineOffset: 5, columnOffset: 3 }));
  attempt(`${i} no display`, () => vm.runInNewContext(code, {}, { filename: 'f.js', displayErrors: false }));
  attempt(`${i} function`, () => vm.compileFunction(code, ['p1', 'p2'], { filename: 'f.js' })());
  attempt(`${i} Script`, () => new vm.Script(code, { filename: 'x y.js', columnOffset: 4 }).runInThisContext());
}
attempt('a hashbang', () => vm.runInThisContext('#!/bin/x\nnull.x', 'f.js'));
attempt('no name', () => vm.runInThisContext('null.x', ''));

// One error through vm two times has one arrow; a value whose stack cannot be read leaves vm as it is.
const script = new vm.Script('throw E', { filename: 'g.js' });
try {
  vm.runInThisContext('throw new Error("kept")', 'f.js');
} catch (e) {
  globalThis.E = e;
}
attempt('two times', () => script.runInThisContext());
{
  const e = globalThis.E = new Proxy(new Error('px'), { get(o, k) { if (k === 'stack') throw new Error('no'); return o[k]; } });
  try {
    script.runInThisContext();
  } catch (x) {
    print('a trap that throws', x === e);
  }
}
