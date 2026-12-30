// Whole builds: Rolldown's JS half drives the library, the library calls the hooks of the plugins. In a
// replay the library's part (its calls of the hooks, their arguments, the output) comes from the tape,
// and every answer of a hook is compared with the one that node gave.
import { build, rolldown, RolldownMagicString, VERSION } from 'rolldown';
import { esmExternalRequirePlugin, replacePlugin } from 'rolldown/plugins';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { step } from './lib.mjs';

const root = join(import.meta.dirname, 'rolldown-files');
mkdirSync(join(root, 'sub'), { recursive: true });
const files = {
  'main.js': 'import { b } from "./b.ts"; import data from "./data.json"; import text from "./t.txt"; import v from "virtual:x"; console.log(b, data.a, text, v); export const lazy = () => import("./sub/lazy.js"); export default b;',
  'b.ts': 'import { c } from "./sub/c.js"; export enum E { A = 1, B } export const b: number = E.B + c; export type T = string;',
  'data.json': '{ "a": [1, { "b": null }] }',
  't.txt': 'text \u{1F600}\n',
  'sub/c.js': 'export const c = 1; export const unused = 2;',
  'sub/lazy.js': 'import { c } from "./c.js"; export default c;',
  'view.jsx': 'import styled from "@emotion/styled"; const B = styled.b`color: red;`; export const V = (p) => <B data-testid="x" {...p}>{p.children}</B>;',
  'icons.js': 'import { Home, ArrowLeft as L } from "icons"; import path from "node:path"; export const x = [Home, L, path.join("a", "b"), process.env.NODE_ENV];',
  'App.vue': '<script setup lang="ts">\nimport { ref } from "vue"; const a = ref<number>(1);\n</script>\n<template><p :class="a">{{ a }}</p></template>',
  'bad.js': 'let a = ;',
  'cycle.js': 'import { d } from "./cycle2.js"; export const e = 1; export { d };',
  'cycle2.js': 'import { e } from "./cycle.js"; export const d = () => e;',
};
for (const [f, code] of Object.entries(files)) writeFileSync(join(root, f), code);

const show = (o) => (o.type === 'chunk' ?
  { ...Object.fromEntries(['type', 'fileName', 'name', 'isEntry', 'isDynamicEntry', 'facadeModuleId', 'imports', 'dynamicImports', 'exports', 'moduleIds', 'code'].map((k) => [k, o[k]])), map: o.map && JSON.parse(o.map.toString()), modules: Object.entries(o.modules).map(([k, m]) => [k, m.renderedLength, m.renderedExports, m.removedExports]) } :
  { type: o.type, fileName: o.fileName, names: o.names, source: typeof o.source === 'string' ? o.source : Buffer.from(o.source).toString('base64') });
// Rolldown reads the modules of a build on several threads, so the errors of two modules have no fixed order, in
// node too (about 1 run of 50): here they are in the order of their texts.
function inOrder(e) {
  if (!Array.isArray(e.errors) || e.errors.length < 2) return e;
  const [head, ...parts] = e.message.split(/\n(?=\[plugin )/);
  e.message = [head, ...parts.sort()].join('\n');
  const id = (error) => String(error.id);
  e.errors = [...e.errors].sort((x, y) => (id(x) < id(y) ? -1 : 1));
  return e;
}
async function bundle(input, plugins, more = {}, output = {}) {
  const logs = [];
  const b = await rolldown({ input: join(root, input), cwd: root, plugins, onLog: (level, log) => logs.push([level, log.code, log.message]), ...more });
  try {
    const { output: files } = await b.generate({ sourcemap: true, ...output });
    return [files.map(show), logs];
  } catch (e) {
    throw inOrder(e);
  } finally {
    await b.close();
  }
}

await step('version', () => VERSION);
await step('plain', () => bundle('sub/lazy.js', []));
await step('no plugin, more kinds', () => bundle('main.js', [], { external: ['virtual:x'], moduleTypes: { '.txt': 'text' } }));
const all = [];
const every = {
  name: 'every-hook',
  options(o) { all.push(['options', Object.keys(o).sort()]); return { ...o, treeshake: true }; },
  buildStart(o) { all.push(['buildStart', o.input, this.meta]); this.emitFile({ type: 'asset', fileName: 'emitted.txt', source: 'from buildStart' }); this.addWatchFile(join(root, 't.txt')); },
  resolveId: { order: 'pre', async handler(id, importer, o) {
    all.push(['resolveId', id, importer, o]);
    if (id === 'virtual:x') return { id: '\0virtual', moduleSideEffects: false, meta: { every: { n: 1 } } };
    const r = await this.resolve(id, importer, { ...o, skipSelf: true });
    all.push(['resolved', r]);
    return r;
  } },
  load: { filter: { id: /virtual|\.txt$/ }, handler(id) {
    all.push(['load', id]);
    return id === '\0virtual' ? { code: 'export default "virtual";', map: null, moduleType: 'js' } : undefined;
  } },
  transform: { filter: { id: { exclude: /json$/ } }, handler(code, id, meta) {
    all.push(['transform', id, meta.moduleType, code.length, this.parse && meta.moduleType === 'js' ? this.parse(code).type : '']);
    if (id.endsWith('.txt')) return { code: `export default ${JSON.stringify(code)};`, moduleType: 'js', map: { version: 3, sources: [id], names: [], mappings: 'AAAA' } };
    return null;
  } },
  moduleParsed(m) { all.push(['moduleParsed', m.id, m.importedIds, m.dynamicallyImportedIds, m.exports, m.meta]); },
  buildEnd(e) { all.push(['buildEnd', e, [...this.getModuleIds()].sort(), this.getModuleInfo(join(root, 'b.ts')).importers]); },
  outputOptions(o) { all.push(['outputOptions', Object.keys(o).sort()]); },
  renderStart(o, i) { all.push(['renderStart', o.format, o.dir, i.platform]); },
  banner(c) { return `/* ${c.name} */`; },
  footer: '/* end */',
  renderChunk(code, chunk, o, meta) { all.push(['renderChunk', chunk.fileName, code.length, Object.keys(chunk.modules), Object.keys(meta.chunks).length]); const s = new RolldownMagicString(code); s.append('\n// rendered'); return { code: s.toString(), map: s.generateMap({ hires: true }) }; },
  augmentChunkHash(c) { all.push(['augmentChunkHash', c.name]); return 'x'; },
  generateBundle(o, files, write) {
    all.push(['generateBundle', Object.keys(files).sort(), write]);
    for (const f of Object.values(files)) if (f.type === 'chunk') f.code += '\n// generated';
    delete files['emitted.txt'];
    this.emitFile({ type: 'asset', name: 'last.bin', source: new Uint8Array([0, 255, 128]) });
  },
  closeBundle() { all.push(['closeBundle']); },
};
await step('every hook', async () => [await bundle('main.js', [every], {}, { entryFileNames: '[name]-[hash].js', chunkFileNames: (c) => `c/${c.name}.js`, assetFileNames: 'a/[name][extname]' }), all.sort((a, b) => (JSON.stringify(a) < JSON.stringify(b) ? -1 : 1))]);
await step('formats', async () => Promise.all(['esm', 'cjs', 'iife', 'umd'].map((format) =>
  build({ input: join(root, 'cycle.js'), cwd: root, write: false, logLevel: 'silent', output: { format, name: 'N', exports: 'named', minify: format === 'umd' } }).then((r) => r.output.map(show)))));
await step('options that are functions', () => bundle('main.js', [], { external: (id) => id.startsWith('virtual'), moduleTypes: { '.txt': 'text' }, treeshake: { moduleSideEffects: (id) => !id.includes('sub') } },
  { manualChunks: undefined, codeSplitting: { groups: [{ name: (id) => (id.includes('sub') ? 'subs' : null), test: /\.js$/ }] }, banner: () => '/*!b*/', intro: () => 'let intro;' }));
await step('native plugins', () => bundle('icons.js', [replacePlugin({ 'process.env.NODE_ENV': '"x"' }), esmExternalRequirePlugin({ external: ['icons'] })], { external: ['icons', /^node:/] }));
await step('a syntax error', () => bundle('bad.js', []));
await step('no such file', () => bundle('nope.js', []));
await step('a hook throws', () => bundle('sub/c.js', [{ name: 'thrower', transform() { throw Object.assign(new TypeError('boom'), { extra: 1 }); } }]));
await step('this.error', () => bundle('sub/c.js', [{ name: 'e', async transform(code, id) { await null; this.error({ message: 'told', id, pos: 7 }); } }]));
await step('this.warn', () => bundle('sub/c.js', [{ name: 'w', transform() { this.warn('one'); this.warn({ message: 'two', code: 'X', pos: 3 }); this.info(() => 'three'); } }]));
await step('bad options', () => bundle('sub/c.js', [], { nope: 1, resolve: { alias: 5 } }));

const plugin = async (name, ...options) => (await import(name)).default(...options);
await step('with plugin-emotion', async () => bundle('view.jsx', [await plugin('@rolldown/plugin-emotion', { autoLabel: 'always', sourceMap: true })], { external: [/^react/, /^@emotion/] }));
await step('with plugin-jsx-remove-attributes', async () => bundle('view.jsx', [await plugin('@rolldown/plugin-jsx-remove-attributes')], { external: [/^react/, /^@emotion/] }));
await step('with plugin-jsx-remove-attributes, native string', async () => bundle('view.jsx', [await plugin('@rolldown/plugin-jsx-remove-attributes')], { external: [/^react/, /^@emotion/], experimental: { nativeMagicString: true } }));
await step('with plugin-transform-imports', async () => bundle('icons.js', [await plugin('@rolldown/plugin-transform-imports', { icons: { transform: 'icons/{{kebabCase member}}' } })], { external: [/^icons/, /^node:/] }));
await step('with plugin-node-polyfills', async () => bundle('icons.js', [await plugin('@rolldown/plugin-node-polyfills')], { external: [/^icons/] }));
await step('with plugin-babel', async () => bundle('view.jsx', [await plugin('@rolldown/plugin-babel', { presets: ['@babel/preset-react'] })], { external: [/^react/, /^@emotion/] }));
await step('with plugin-react', async () => bundle('view.jsx', [await plugin('@vitejs/plugin-react', { jsxRuntime: 'automatic' })], { external: [/^react/, /^@emotion/] }));
await step('with plugin-vue', async () => bundle('App.vue', [await plugin('@vitejs/plugin-vue')], { external: ['vue'] }));
