// stress-every: 10
// A load that fails once: the next import runs the hooks again, for a JSON text too, and it never reads the
// file in the place of what a hook gives. An import that fails after its hooks leaves nothing for a later one.
import { registerHooks } from 'node:module';
const loads = [];
let bad = true;
const texts = {
  'v:root': ['module', `import x from 'v:json' with { type: 'json' }; import { b } from 'v:b'; import t from 'v:cjs';
    export default [x.ok, b, t].join();`],
  'v:b': ['module', "export const b = 'vb';"],
  'v:cjs': ['commonjs', "module.exports = 'vcjs';"],
};
const hook = registerHooks({
  resolve: (specifier, context, next) => (specifier.startsWith('v:') ?
    { url: specifier, shortCircuit: true } : next(specifier === 'alias' ? './lib/value.js' : specifier, context)),
  load(url, context, next) {
    if (url.endsWith('data.json')) {
      loads.push('data.json');
      return { format: 'json', source: bad ? '{ nope' : '{ "hooked": true }', shortCircuit: true };
    }
    if (!url.startsWith('v:')) { return next(url, context); }
    loads.push(url);
    if (url === 'v:json') {
      return { format: 'json', source: Buffer.from(bad ? '{' : '\uFEFF{"ok":1}'), shortCircuit: true };
    }
    return { format: texts[url][0], source: texts[url][1], shortCircuit: true };
  },
});
const json = { with: { type: 'json' } };
const clean = (s) => s.replace(/file:\S*\/lib\//g, '<lib>/');
const attempt = async (what, f) => {
  try {
    print(what, JSON.stringify(await f()));
  } catch (e) {
    // (The texts of `JSON.parse` are not those of V8.)
    print(what, e.name, e.code, /^(v:json|.*[\\/]lib[\\/]data\.json): /.test(e.message) ? 'names the file' : clean(e.message));
  }
};
for (let i = 0; i < 2; i++, bad = false) {
  await attempt('file', async () => (await import('./lib/data.json', json)).default);
  await attempt('graph', async () => (await import('v:root')).default);
}
await attempt('json alone', async () => (await import('v:json', json)).default);
await attempt('b alone', async () => (await import('v:b')).b);
await attempt('cjs alone', async () => (await import('v:cjs')).default);
print(loads.join());

await attempt('attribute', async () => (await import('alias', { with: { type: 'json' } })).default);
await attempt('unknown attribute', async () => (await import('alias', { with: { other: 'x' } })).default);
hook.deregister();
try {
  await import('alias');
} catch (e) {
  print(e.code);
}
