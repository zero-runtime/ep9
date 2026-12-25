// stress-every: 20
// module.registerHooks() for `import()`, static imports, import.meta.resolve and require() of an ES module.
import { registerHooks, createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
const dir = new URL('.', import.meta.url).href;
const folder = fileURLToPath(dir);
const clean = (s) => String(s).replaceAll('\\\\', '\\').replaceAll(dir, '<url>/').replaceAll(folder, '<dir>/').replaceAll('\\', '/');
const show = (o) => clean(JSON.stringify(o, (k, v) => (v === undefined ? 'undefined' :
  k === 'conditions' ? v.filter((name) => name !== 'node-addons') : v)));
const keys = (ns) => Object.keys(ns).map((key) => `${key}=${typeof ns[key] === 'object' ? JSON.stringify(ns[key]) : ns[key]}`).join();
const attempt = async (what, f) => {
  try {
    print(what, clean(await f()));
  } catch (e) {
    print(what, e.name, e.code, clean(e.message).split('\n')[0]);
  }
};

// What the 2 hooks see, and in which order.
const log = [];
let hook = registerHooks({
  resolve(specifier, context, nextResolve) {
    const result = nextResolve(specifier, context);
    log.push(`resolve ${clean(specifier)} ${show(context)} -> ${show(result)}`);
    return result;
  },
  load(url, context, nextLoad) {
    const result = nextLoad(url, context);
    const source = result.source == null ? result.source : `${result.source.constructor.name} ${result.source.length}`;
    log.push(`load ${clean(url)} ${show(context)} -> ${result.format} ${source}`);
    return result;
  },
});
await attempt('graph', async () => keys(await import('./lib/graph.mjs')));
print(log.join('\n'));
log.length = 0;
await attempt('again', async () => keys(await import('./lib/graph.mjs')));
print(log.length);
hook.deregister();
log.length = 0;
await attempt('no hook', async () => keys(await import('./lib/graph.mjs?2')));
print(log.length);

// Modules with no file: a scheme of the program, all formats.
const texts = {
  'virtual:main': ['module', `import { b } from 'virtual:b'; import data from 'virtual:json' with { type: 'json' };
    import cjs, { named } from 'virtual:cjs'; import fs, { readFileSync } from 'virtual:fs';
    export const all = [b, data.x, cjs.named, named, typeof fs.readFileSync, readFileSync === fs.readFileSync].join();
    export const url = import.meta.url; export const members = Object.keys(import.meta).join();`],
  'virtual:b': ['module', "export const b = 'b'; export { b as c } from 'virtual:main2';"],
  'virtual:main2': ['module', "export let b = 'main2'; import('virtual:late').then((ns) => { b = ns.default; });"],
  'virtual:late': ['module', "export default 'late';"],
  'virtual:json': ['json', '{"x": 1}'],
  'virtual:cjs': ['commonjs', "exports.named = 'named of ' + module.id; exports.path = typeof require('node:path');"],
};
hook = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'virtual:fs') {
      return next('node:fs');
    }
    return specifier in texts ? { url: specifier, shortCircuit: true } : next(specifier);
  },
  load(url, context, next) {
    if (url in texts) {
      const [format, source] = texts[url];
      return { format, source: format === 'json' ? new TextEncoder().encode(source) : source, shortCircuit: true };
    }
    return next(url);
  },
});
await attempt('virtual', async () => keys(await import('virtual:main')));
await new Promise((resolve) => { setTimeout(resolve, 1); });
await attempt('live', async () => keys(await import('virtual:b')));
await attempt('cjs', async () => keys(await import('virtual:cjs')));
await attempt('no attribute', async () => keys(await import('virtual:json2')));
hook.deregister();
await attempt('kept', async () => (await import('virtual:b')).b);
await attempt('not kept', async () => (await import('virtual:other')).b);

// The query and the text (the form of a config loader that wants a new module each time).
let id = 0;
hook = registerHooks({
  resolve(specifier, context, next) {
    const result = next(specifier, context);
    if (result.format === 'builtin' || !result.url.startsWith('file:')) {
      return result;
    }
    return { ...result, url: `${result.url}?fresh=${id}` };
  },
  load(url, context, next) {
    const result = next(url, context);
    return url.includes('count.mjs') ? { ...result, source: String(result.source).replace('COUNT', `${id}`) } : result;
  },
});
for (id = 1; id < 4; id++) {
  await attempt('fresh', async () => keys(await import('./lib/uses_count.mjs')));
}
hook.deregister();
await attempt('no hook', async () => keys(await import('./lib/uses_count.mjs')));

// import.meta.resolve and require() of an ES module.
hook = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'mapped') {
      return { url: new URL('lib/value.js', dir).href, shortCircuit: true };
    }
    return next(specifier === 'swapped.mjs' ? './count.mjs?swapped' : specifier, context);
  },
});
await attempt('meta.resolve', () => import.meta.resolve('mapped'));
await attempt('meta.resolve', () => import.meta.resolve('./lib/not-there.mjs'));
await attempt('meta.resolve', () => import.meta.resolve('not-there'));
await attempt('mapped', async () => keys(await import('mapped')));
const require = createRequire(import.meta.url);
await attempt('require', () => keys(require('./lib/swapped.mjs')));
hook.deregister();
await attempt('meta.resolve', () => import.meta.resolve('mapped'));
await attempt('require', () => keys(require('./lib/swapped.mjs')));

// Wrong results; a load that fails runs the hooks again.
const wrong = async (what, hooks, request = `./lib/count.mjs?${what}`, options) => {
  const hook = registerHooks(hooks);
  await attempt(what, async () => keys(await import(request, options)));
  hook.deregister();
};
let runs = 0;
await wrong('a throw', { load() { runs++; throw new RangeError('from the hook'); } });
await wrong('a throw', { load() { runs++; throw new RangeError('from the hook'); } });
print('runs', runs);
await wrong('a throw', {});
await wrong('no shortCircuit', { load: () => ({ format: 'module', source: '' }) });
await wrong('no url', { resolve: () => ({ shortCircuit: true }) });
await wrong('no format', { load: (u, c, next) => ({ ...next(u, c), format: undefined }) });
await wrong('unknown format', { load: (u, c, next) => ({ ...next(u, c), format: 'nope' }) });
await wrong('bad text', { load: (u, c, next) => ({ ...next(u, c), source: 'export const = 1' }) });
await wrong('null text', { load: (u, c, next) => ({ ...next(u, c), source: null }) });
await wrong('not there', { resolve: (s, c, next) => next(s, c) }, './lib/not-there.mjs');
await wrong('missing name', { load: (u, c, next) => next(u, c) }, './lib/missing_name.mjs');
await wrong('json', { load: (u, c, next) => next(u, c) }, './lib/data.json');
await wrong('json', { load: (u, c, next) => next(u, c) }, './lib/data.json', { with: { type: 'json' } });
await wrong('type', { load: (u, c, next) => next(u, c) }, './lib/count.mjs', { with: { type: 'json' } });
await wrong('attribute', { load: (u, c, next) => next(u, c) }, './lib/count.mjs', { with: { some: 'x' } });
await wrong('https', { load: (u, c, next) => next(u, c) }, 'https://example.com/x.mjs');
await wrong('unknown builtin', { load: (u, c, next) => next(u, c) }, 'node:nope');
await wrong('data', { load: (u, c, next) => next(u, c) }, 'data:text/javascript,export const x = "a%20b"');
await wrong('data base64', { load: (u, c, next) => next(u, c) }, `data:text/javascript;base64,${btoa('export default 1')}`);
await wrong('attributes of a hook', { resolve: (s, c, next) => ({ ...next(s, c), importAttributes: { type: 'json' } }) }, './lib/data.json?x');
await wrong('json as a module', { load: (u, c, next) => ({ format: 'module', source: 'export default "was json"', shortCircuit: true }) }, './lib/data.json?y', { with: { type: 'json' } });

// A built-in module with another text, only while the hook is there for a new graph.
await wrong('builtin', {
  load: (u, c, next) => (u === 'node:zlib' ? { format: 'module', source: 'export const mine = true;', shortCircuit: true } : next(u, c)),
}, 'node:zlib');
