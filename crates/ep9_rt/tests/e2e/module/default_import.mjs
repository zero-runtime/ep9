// stress-every: 5
// A module that takes only the default export of a built-in module gets a module with only this one
// (src/module/facade.rs). Nobody may see it: not import(), not a hook, not syncBuiltinESMExports().
import p from 'node:process';
import m, { registerHooks, syncBuiltinESMExports } from 'node:module';

const names = (ns) => [ns.default === p, typeof ns.argv, typeof ns.nextTick, 'stdout' in ns].join(' ');
print('the static import', p === process, names(await import('node:process')));

p.nextTick = function changed() {};
syncBuiltinESMExports();
print('after a sync', (await import('process')).nextTick.name);

const code = (text) => `data:text/javascript,${encodeURIComponent(text)}`;
const all = "import p from 'process'; const ns = await import('process'); export default [p === ns.default, typeof ns.argv];";
print('a data: module', (await import(code(all))).default.join(' '));

const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'the process') return next('node:process', context);
    return next(specifier, context);
  },
});
print('with a hook', (await import(code(`${all}//hooked`))).default.join(' '));
const other = "import p from 'the process'; const ns = await import('the process'); export default [p === ns.default, typeof ns.argv];";
print('a name of the hook', (await import(code(other))).default.join(' '));
const later = "import p from 'process'; export default async () => typeof (await import('process')).argv + typeof p;";
const { default: ask } = await import(code(later));
hooks.deregister();
print('import() after the hook is gone', await ask());

// The hook gives a program module in the place of the built-in one.
const swapped = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'os') return { url: code("export default 'mine'; export const EOL = 'mine too';"), shortCircuit: true };
    return next(specifier, context);
  },
});
const two = "import os from 'os'; const ns = await import('os'); export default [os, ns.default, ns.EOL];";
print('another module', (await import(code(two))).default.join(' '));
swapped.deregister();
print(m.builtinModules.includes('process'));
