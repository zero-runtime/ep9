// stress-every: 1000
// The text in front of the lines of a SyntaxError: with `require` and node:vm the file, the source line and the
// marks, with import() none of them. The first line is made at the first read.
import { createRequire } from 'node:module';
import vm from 'node:vm';
const require = createRequire(import.meta.url);
const show = (label, f) => {
  let e;
  try {
    f();
  } catch (x) {
    e = x;
  }
  const text = e.stack.split('\n    at ')[0].replace(/^(?:[A-Z]:\\|\/).*[\\/]/, '');
  print(`${label}\n${text}`);
};
for (const name of ['syntax.cjs', 'name.cjs', 'end.cjs']) show(`require ${name}`, () => require(`./files/${name}`));
show('require syntax.mjs', () => require('./files/syntax.mjs'));
for (const [code, filename] of [['a b', 'q.js'], ['var a = 1;\n  let 5', 'q.js'], ['foo bar', undefined]]) {
  show(`vm ${JSON.stringify(code)}`, () => new vm.Script(code, { filename }));
}
show('eval', () => (0, eval)('a b'));
show('Function', () => new Function('a b'));
for (const change of [(e) => e, (e) => (e.name = 'Other'), (e) => (e.message = 'other')]) {
  const e = await import('./files/syntax.mjs').catch((e) => e);
  change(e);
  print(e.stack.split('\n').filter((l) => !l.includes('node:')).join('\n'));
}
// The body of a CommonJS file can have a `new.target`.
show('require target.cjs', () => require('./files/target.cjs'));
// The error is a SyntaxError, whatever the program does with its stack.
Error.prepareStackTrace = () => { throw new RangeError('inner'); };
let thrown;
try { require('./files/syntax.cjs'); } catch (e) { thrown = e; }
Error.prepareStackTrace = undefined;
print(`a prepareStackTrace that throws: ${thrown.name}: ${thrown.message}`);
// (node takes the types away first, so the place stands in the stack of import() too; its message is another one)
const typed = await import('./files/typed.mts').catch((e) => e);
print(typed.name, typed.stack.split('\n')[0].replace(/^.*\//, ''), typed.stack.includes('\nlet b = ;\n        ^\n'));
