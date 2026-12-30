// stress-every: 3
// `import defer` and `import source` are SyntaxErrors, as in node 24: a module that asks for a later run
// or for a source does not run at once in silence. `defer` and `source` are plain names else.
import { createRequire } from 'node:module';
import * as vm from 'node:vm';
const require = createRequire(import.meta.url);
const show = async (name, f) => {
  try {
    print(name, typeof (await f()));
  } catch (e) {
    print(name, e.name, e instanceof SyntaxError);
  }
};
for (const file of ['defer.mjs', 'source.mjs', 'defer-call.mjs', 'defer-call.cjs']) {
  await show(file, () => import(`./phases/${file}`));
}
await show('require', () => require('./phases/defer.mjs'));
await show('require cjs', () => require('./phases/defer-call.cjs'));
await show('eval', () => eval("import.defer('./phases/x.mjs')"));
await show('indirect eval', () => (0, eval)("import.source('./phases/x.mjs')"));
await show('Function', () => new Function("return import.defer('./phases/x.mjs')"));
await show('vm', () => vm.runInThisContext("import.defer('./phases/x.mjs')"));
print((await import('./phases/names.mjs')).default);
