// stress-every: 20
// What the loader keeps from an earlier time, when hooks come later: a hook is asked for a file that another
// `require` loaded; the format and the type of a file are read again for a URL with another query; a hook that
// loads the module that loads now leaves no answer behind; each scheme of a URL is a scheme;
// a module with a query resolves its imports as the file does.
// node: 24.22.1
import Module, { createRequire, registerHooks } from 'node:module';
import { mkdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
const dir = join(realpathSync.native(tmpdir()), `ep9 late_hooks ${process.pid}`);
rmSync(dir, { recursive: true, force: true });
mkdirSync(dir);
const write = (name, text) => writeFileSync(join(dir, name), text);
const url = (name) => new URL(name, pathToFileURL(join(dir, 'x')).href).href;
const require = createRequire(join(dir, 'main.cjs'));
const show = async (what, f) => {
  try {
    const ns = await f();
    console.log(what, Object.keys(ns).filter((key) => key !== 'module.exports' && key !== 'default')
      .map((key) => `${key}=${ns[key]}`).join(' '));
  } catch (e) {
    console.log(what, e.name, e.code);
  }
};

// 0. A file of which only a URL with a query was loaded (before the first hook).
write('one_query.js', "export const v = 'module';");
await show('one query', () => import(url('one_query.js?1')));
write('one_query.js', "exports.v = 'commonjs';");
await show('then require', () => require('./one_query.js'));

// 1. `require` of a file that this very `require` did not load: a hook and `_resolveFilename` are asked.
write('one.cjs', "exports.v = 'one';");
write('two.cjs', "exports.v = 'two';");
write('own.cjs', "exports.v = 'own';");
require(join(dir, 'one.cjs'));
const ask = (name) => require(`./${name}.cjs`).v;
console.log(ask('one'), ask('one'), ask('one'), ask('own'), ask('own'), ask('own'), require.resolve('./two.cjs') === join(dir, 'two.cjs'));
const { _resolveFilename } = Module;
let asked = [];
Module._resolveFilename = function(request, ...rest) {
  asked.push(request);
  return Reflect.apply(_resolveFilename, this, [request === './own.cjs' ? './one.cjs' : './own.cjs', ...rest]);
};
console.log(ask('one'), ask('own'), ask('two'), asked.join());
Module._resolveFilename = _resolveFilename;
asked = [];
const late = registerHooks({
  resolve(specifier, context, next) {
    asked.push(specifier);
    return next(specifier === './one.cjs' ? './own.cjs' : specifier, context);
  },
});
console.log(ask('one'), ask('own'), asked.join());
late.deregister();

// 2. A TypeScript file with a query or a fragment, and a file whose text changes its format.
const formats = [];
const plain = registerHooks({
  load(from, context, next) {
    const result = next(from, context);
    formats.push(`${context.format}>${result.format}`);
    return result;
  },
});
write('typed.ts', 'export const v: number = 1;');
write('typed.mts', 'export const v: number = 2;');
write('typed.cts', 'const v: number = 3; exports.v = v;');
for (const name of ['typed.ts', 'typed.ts?a', 'typed.ts#a', 'typed.mts?a', 'typed.cts?a']) {
  await show(name, () => import(url(name)));
}
write('turns.js', "export const v = 'module';");
await show('module', () => import(url('turns.js')));
write('turns.js', "exports.v = 'commonjs';");
await show('commonjs', () => import(url('turns.js?1')));
delete require.cache[join(dir, 'turns.js')];
write('turns.js', "export const v = 'module again';");
await show('module again', () => import(url('turns.js?2')));
console.log(formats.join(' '));
plain.deregister();
delete require.cache[join(dir, 'turns.js')];
write('turns.js', "exports.v = 'commonjs again';");
await show('commonjs again', () => import(url('turns.js?3')));
let given = true;
const turned = registerHooks({
  load(from, context, next) {
    if (from.includes('turned.cjs')) { console.log(context.format); }
    return given ? { format: 'module', shortCircuit: true, source: "export const v = 'given';" } : next(from, context);
  },
});
write('turned.cjs', "exports.v = 'own text';");
await show('given', () => import(url('turned.cjs')));
given = false;
await show('own', () => import(url('turned.cjs?1')));
turned.deregister();

// 3. The load hook of a module imports the same module.
write('outer.mjs', "import { v } from './inner.mjs'; export { v }; export const again = () => import('./inner.mjs');");
write('inner.mjs', "export const v = import.meta.url.replace(/^.*[?]/, '');");
let nested;
let loads = 0;
const eager = registerHooks({
  resolve(specifier, context, next) {
    const result = next(specifier, context);
    return specifier === './inner.mjs' ? { ...result, url: `${result.url}?hooked` } : result;
  },
  load(from, context, next) {
    if (from.endsWith('outer.mjs') && loads++ === 0) { nested = import(from); }
    return next(from, context);
  },
});
const outer = await import(url('outer.mjs'));
await nested;
eager.deregister();
console.log(outer.v, (await outer.again()).v.endsWith('/inner.mjs'), (await outer.again()).v.endsWith('/inner.mjs'));

// 4. Schemes with a `-`, `+` or `.`, and one with a single letter.
const windows = process.platform === 'win32';
const schemes = ['my-plugin:a', 'a+b:c', 'x.y:z', 'virtual-module:/a/b.js?q'];
const parents = [];
const virtual = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'the parent') {
      parents.push(context.parentURL);
      return { url: 'node:path', shortCircuit: true };
    }
    return schemes.includes(specifier) || specifier === 'v:a' ? { url: specifier, shortCircuit: true } : next(specifier, context);
  },
  load: (from, context, next) => (schemes.includes(from) || from === 'v:a' ?
    { format: 'module', shortCircuit: true, source: "export const url = import.meta.url, keys = Object.keys(import.meta); await import('the parent');" } :
    next(from, context)),
});
for (const scheme of schemes) { await show(scheme, () => import(scheme)); }
console.log(parents.join() === schemes.join());
// (On Windows this is a path.)
console.log(windows || (await import('v:a')).url === 'v:a');
virtual.deregister();
const absolute = registerHooks({ resolve: (specifier, context, next) => (specifier === 'a path' ? { url: join(dir, 'typed.ts'), shortCircuit: true } : next(specifier, context)) });
console.log('a path is no URL', windows || await import('a path').catch((e) => e.code) === 'ERR_INVALID_URL');
absolute.deregister();

// 5. The imports of a module with a query: each path is a part of a URL, and an error names the file.
write('asks.mjs', 'export const ask = (specifier) => import(specifier);');
write('a b.mjs', "export const v = 'a space';");
mkdirSync(join(dir, 'folder'));
for (const query of ['', '?q', '#h']) {
  const { ask } = await import(url(`asks.mjs${query}`));
  await show(`${query} space`, () => ask('./a%20b.mjs'));
  await show(`${query} letter`, () => ask('./%61%20b.mjs?q'));
  for (const name of ['folder', 'nope.mjs']) {
    await ask(`./${name}`).catch((e) => console.log(query, e.code, e.message.split(dir).join('<dir>').replaceAll('\\', '/')));
  }
}

// 6. A CommonJS file that runs now is the same file with a query.
write('runs.cjs', "exports.a = 1; try { require('./cycle.mjs'); } catch (e) { exports.code = e.code; }");
write('cycle.mjs', "export * as other from './runs.cjs?q';");
console.log(require('./runs.cjs').code);
rmSync(dir, { recursive: true, force: true });
