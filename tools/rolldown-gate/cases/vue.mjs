import vue, { parseVueRequest } from '@vitejs/plugin-vue';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { context, hook, output, step } from './lib.mjs';

const setup = (code, template = '<p>{{ a }}</p>', lang = '') => `<script setup${lang}>\n${code}\n</script>\n<template>${template}</template>`;
const ts = (code, template) => setup(code, template, ' lang="ts"');
const files = {
  'setup': setup('import { ref } from "vue"; import Comp from "./Comp.vue"; const a = ref(1); const n = 2; let m = 3;', '<Comp :a="a" @x="a++; m = n" v-model="a"/>'),
  'types': ts('import type { X } from "./x"; import { ref } from "vue"; const p = withDefaults(defineProps<{ a: string; b?: number[]; c: X | null; d?: () => void }>(), { b: () => [1] }); const e = defineEmits<{ (e: "up", v: number): void; (e: "down"): void }>(); const r = ref<number>(1);', '<b @click="e(\'up\', r as number)">{{ p.a! }}</b>'),
  'macros': setup('const props = defineProps({ a: String }); const m = defineModel("title", { required: true }); defineOptions({ inheritAttrs: false, name: "X" }); defineSlots(); defineExpose({ m }); const { a = "x" } = defineProps(["q"]);'),
  'macros ok': setup('const { a = "x", ...rest } = defineProps(["a", "b"]); const [m, mods] = defineModel({ get(v) { return v; } }); defineOptions({ name: "X" }); defineExpose({ m }); console.log(a, rest);', '<input v-model="m">{{ a }}'),
  'await': setup('const a = await fetch("x"); const { b } = await import("./b"); for await (const c of a) console.log(c);'),
  'options': '<script>\nexport default { name: "Old", data() { return { a: 1 } }, methods: { f() {} } }\n</script>\n<template><div @click="f">{{ a }}</div></template>',
  'both': '<script>\nexport const k = 1; export default { inheritAttrs: false }\n</script>\n<script setup>\nimport { k as z } from "./k"; const a = k + z;\n</script>\n<template>{{ a }}{{ k }}</template>',
  'scoped': `${setup('const color = "red"; const s = { w: 1 };', '<div class="a" :class="{ b: 1 }"><slot/></div>')}\n<style scoped>\n.a { color: v-bind(color); width: v-bind('s.w'); }\n.a > .b:hover, .c::before { x: y }\n:deep(.d) .e { x: y } :slotted(i) { x: y } :global(html) { x: y }\n@media print { .f { x: y } } @keyframes k { from { x: y } } .g { animation: k 1s }\n</style>\n<style lang="css" module>\n.m { x: y }\n</style>\n<style module="named" scoped>.n{x:y}</style>`,
  'directives': setup('const a = 1; const list = []; const vFocus = {};', '<ul v-if="a === 1"><li v-for="({ id }, i) in list" :key="id" v-focus:arg.mod="i" v-show="i" v-memo="[id]">{{ id }}</li></ul><p v-else-if="a" v-once v-text="a"/><template v-else><pre v-pre>{{ raw }}</pre></template>'),
  'events': setup('const f = () => {}; const o = {};', '<input @keyup.enter.prevent="f" @click.once.capture="f($event)" @x="() => f()" v-on="o" v-bind="o" :[a].camel="1" .prop="2" @[a]="f" v-model.trim.number="o.x" type="checkbox"/>'),
  'slots': setup('import C from "./C.vue"; const a = 1;', '<C><template #default="{ x = 1, ...y }">{{ x }}{{ y }}</template><template #[a]>d</template><template v-if="a" #other>o</template></C><slot name="s" :p="a">fallback</slot>'),
  'assets': setup('const a = 1;', '<img src="./a.png" srcset="./a.png 1x, ~pkg/b.png 2x, https://x.y/c.png 3x"/><video src="@/v.mp4" poster="/abs.png"/><use xlink:href="./s.svg#id"/><img src="//cdn/x.png"/><img src="data:image/png;base64,AA=="/>'),
  'static': setup('const a = 1;', Array.from({ length: 24 }, (_, i) => `<p class="c${i}" style="color: red; --x: ${i}">text &lt;${i}&gt; &copy;&nbsp;</p>`).join('\n')),
  'builtins': setup('const a = 1;', '<Teleport to="body"><Transition name="t"><KeepAlive><component :is="a"/></KeepAlive></Transition></Teleport><Suspense><template #fallback>f</template></Suspense><TransitionGroup tag="ul"/>'),
  'svg': setup('const a = 1;', '<svg viewBox="0 0 1 1"><path :d="a"/><foreignObject><div/></foreignObject></svg><math><mi>x</mi></math>'),
  'wide': setup('const \u00e9 = "\u{1F600}"; const a = \u00e9;', '<p title="\u4e2d\u6587">\u{1F468}\u200d\u{1F469}{{ a }}\u00a0</p>\r\n<!-- c -->'),
  'tsx': '<script lang="tsx">\nimport { defineComponent } from "vue"; export default defineComponent({ setup() { return () => <div>{1 as number}</div>; } });\n</script>',
  'custom block': `${setup('const a = 1;')}\n<i18n lang="json">\n{ "a": 1 }\n</i18n>\n<docs># x</docs>`,
  'src': '<script src="./part.js"></script>\n<template src="./part.html"></template>\n<style src="./part.css" scoped></style>',
  'no script': '<template><div>{{ $attrs.x }}<router-link to="/">r</router-link></div></template>',
  'empty': '',
  'props type file': ts('import type { Props } from "./props"; defineProps<Props & { z: 1 }>();', '<p>{{ x }}{{ z }}</p>'),
  'error template': setup('const a = 1;', '<div><p></div>'),
  'error script': setup('const a = ;'),
  'error twice': '<template>a</template><template>b</template>',
  'error expression': setup('const a = 1;', '<p :a="b +">{{ c d }}</p>'),
};
// Vite gives every id with `/`, also on Windows; the plugin refuses another one.
const root = join(import.meta.dirname, 'vue-files').replaceAll('\\', '/');
mkdirSync(root, { recursive: true });
writeFileSync(join(root, 'part.js'), 'export default { data: () => ({ a: 1 }) }');
writeFileSync(join(root, 'part.html'), '<p>{{ a }}</p>');
writeFileSync(join(root, 'part.css'), 'p { color: red }');
writeFileSync(join(root, 'props.ts'), 'export interface Base { x: string } export interface Props extends Base { y?: Partial<Record<"p" | "q", number>> }');
for (const [name, code] of Object.entries(files)) writeFileSync(join(root, `${name}.vue`), code);

await step('parseVueRequest', () => ['/a.vue', '/a.vue?vue&type=style&index=0&scoped=x&lang.css', '/a.vue?raw', '/a.vue?vue&type=script&setup=true&src=x', '/b.js?url'].map(parseVueRequest));
const config = (more) => ({
  root, command: 'build', isProduction: true, base: '/', define: {}, build: { sourcemap: true }, css: {}, server: { fs: { strict: true, allow: [root], deny: [] } }, fsDenyGlob: () => false, safeModulePaths: new Set(), plugins: [], experimental: {},
  logger: { warn() {}, info() {}, error() {} }, ...more,
});
// A file changed while the development server runs: the hook says which modules are loaded again.
const edits = {
  'nothing': (s) => s,
  'template': (s) => s.replace('</template>', '<i>hot</i></template>'),
  'script': (s) => s.replace(/<script([^>]*)>/, '<script$1>\nconst hotValue = 1;'),
  'styles': (s) => `${s}\n<style scoped>.hot { color: v-bind(hot) }</style>`,
  'no style': (s) => s.replace(/<style[^]*$/, ''),
  'custom block': (s) => `${s}\n<i18n>{ "b": 2 }</i18n>`,
};
async function hotUpdates(p, resolved) {
  const update = (file, code) => {
    const queries = ['', '?vue&type=script&setup=true&lang.ts', '?vue&type=template&lang.js', '?vue&type=style&index=0&lang.css', '?vue&type=i18n&index=0&lang.json'];
    const modules = file.endsWith('.vue') ? queries.map((q) => ({ url: file + q, file, type: q.endsWith('.css') ? 'css' : 'js', importers: new Set() })) : [];
    const ctx = context();
    const server = { config: resolved, moduleGraph: { getModulesByFile: (f) => new Set([{ url: f, file: f }]) }, ws: { send: (m) => ctx.logs.push(['ws', m]) } };
    return Promise.resolve(hook(p, 'handleHotUpdate', ctx, { file, modules, read: () => code, server })).then((r) => [r?.map((m) => m.url), ctx.logs]);
  };
  for (const name of ['options', 'both', 'scoped', 'types', 'events', 'custom block', 'no script', 'error template']) {
    for (const [what, edit] of Object.entries(edits)) await step(`hot update ${name}: ${what}`, () => update(`${root}/${name}.vue`, edit(files[name])));
  }
  await step('hot update of a file with types', () => update(`${root}/props.ts`, ''));
  await step('hot update of another file', () => update(`${root}/part.js`, ''));
}
const runs = {
  production: [undefined, config()],
  development: [{ features: { optionsAPI: false } }, config({ command: 'serve', isProduction: false })],
  ssr: [{ template: { compilerOptions: { whitespace: 'preserve', comments: true } }, script: { propsDestructure: true } }, config({ build: { sourcemap: false, ssr: true } }), { ssr: true }],
  element: [{ customElement: true, template: { transformAssetUrls: { img: ['src'], base: '/base/' } } }, config()],
};
for (const [run, [given, resolved, opt]] of Object.entries(runs)) {
  const p = vue(given);
  await step(`${run}: config`, async () => [p, await hook(p, 'config', context(), { define: { __VUE_PROD_DEVTOOLS__: 'false' }, build: resolved.build })]);
  await step(`${run}: start`, async () => {
    const ctx = context();
    await hook(p, 'configResolved', ctx, resolved);
    if (run === 'development') await hook(p, 'configureServer', ctx, { config: resolved, environments: { client: { config: resolved } }, watcher: { on() {} }, moduleGraph: {}, ws: { send() {} } });
    await hook(p, 'options', ctx, {});
    await hook(p, 'buildStart', ctx, {});
    return p.transform.filter;
  });
  for (const [name, code] of Object.entries(files)) {
    const id = `${root}/${name}.vue`;
    const ctx = context({ addWatchFile() {} });
    let main;
    await step(`${run} ${name}`, async () => {
      main = output(await hook(p, 'transform', ctx, code, id, opt));
      return [main, ctx.logs];
    });
    // The parts of the file, which the code of the main module imports.
    for (const [, part] of String(main?.code ?? '').matchAll(/from "([^"]+\?vue[^"]*)"/g)) {
      const partId = part.startsWith('/') || /^[A-Za-z]:/.test(part) ? part : `${root}/${part}`;
      await step(`${run} ${name}: ${part.slice(part.indexOf('?'))}`, async () => {
        const loaded = await hook(p, 'load', ctx, partId, opt);
        return [await hook(p, 'resolveId', ctx, partId), loaded, output(await hook(p, 'transform', ctx, loaded?.code ?? loaded ?? '', partId, opt)), ctx.logs];
      });
    }
  }
  if (run === 'development') await hotUpdates(p, resolved);
  await step(`${run}: the helper`, () => Promise.all(['resolveId', 'load'].map((h) => hook(p, h, context(), '\0plugin-vue:export-helper'))));
}
