import plugin, { defineRolldownBabelPreset } from '@rolldown/plugin-babel';
import { context, hook, output, step } from './lib.mjs';

const react = ['@babel/preset-react', { runtime: 'automatic' }];
const inputs = {
  'a.jsx': 'export const A = ({ x }) => <div onClick={() => x}>{x}<B {...x}/></div>;',
  'b.tsx': 'type P = { a: string }; export const A = <T,>({ a }: P & T) => <p title={a as string}>{a!}</p>; let x = y satisfies Z;',
  'c.ts': 'export abstract class A<T> { constructor(private x: T) {} } export type { B } from "b"; let a = <any>b;',
  'd.js': 'export const top = await import("x"); class K { #p = 1; has(o) { return #p in o; } }',
  'e.js': 'const s = "\u{1F600}"; /* \u4e2d\u6587 */ export default `${s}\n`;',
  'f.jsx?query=1': '<a/>;',
  'g.mjs': '@dec class A { @dec static x = 1; @dec() m() {} }',
  'h.jsx': 'let a = <a>;',
  'i.ts': 'let a: = 1;',
  'j.js': '',
  'k.js': '// only a comment\r\n',
  'l.jsx': `export default [${Array.from({ length: 200 }, (_, i) => `<li key={${i}}>{"${i}"}</li>`).join(',\n')}];`,
};
const own = (name) => () => ({ name, visitor: { NumericLiteral(p) { if (p.node.value === 1) { p.node.value = 2; p.node.extra = undefined; } } } });
const options = {
  react: { presets: [react] },
  classic: { presets: [['@babel/preset-react', { runtime: 'classic', development: true }]], sourceMap: false },
  decorators: { plugins: [['@babel/plugin-proposal-decorators', { version: '2023-11' }]] },
  overrides: { overrides: [{ test: /\.jsx$/, presets: [react] }, { include: ['**/*.js'], exclude: /e\.js$/, plugins: [own('o')] }] },
  include: { include: [/\.jsx/, 'd.js'], exclude: 'h.jsx', plugins: [own('i')], parserOpts: { plugins: ['jsx'] } },
};
for (const [o, given] of Object.entries(options)) {
  const p = await plugin(given);
  await step(`${o}: outputOptions`, async () => [await hook(p, 'outputOptions', context()), p]);
  for (const [id, code] of Object.entries(inputs)) {
    await step(`${o} ${id}`, async () => output(await hook(p, 'transform', context(), code, `/src/${id}`, { moduleType: /tsx?/.exec(id)?.[0] ?? 'js' })));
  }
  await step(`${o}: closeBundle`, () => hook(p, 'closeBundle', context()));
}
// Vite's hooks: a preset with a filter for each environment.
const preset = defineRolldownBabelPreset({
  preset: ['@babel/preset-react', {}],
  rolldown: { filter: { code: /<[a-z]/, id: { include: /\.jsx$/, exclude: /skip/ }, moduleType: ['jsx'] }, applyToEnvironmentHook: (env) => env.name === 'client', optimizeDeps: { include: ['react'] } },
});
await step('vite', async () => {
  const p = await plugin({ presets: [preset], exclude: [/x$/] });
  const r = [await hook(p, 'config', context())];
  await hook(p, 'configResolved', context(), { root: '/src', command: 'build' });
  r.push(p.transform.filter);
  for (const name of ['client', 'ssr']) r.push(await hook(p, 'applyToEnvironment', context(), { name, config: {} }));
  r.push(output(await hook(p, 'transform', context({ environment: { name: 'client' } }), '<a/>', '/src/a.jsx', { moduleType: 'jsx' })));
  r.push(await hook(p, 'transform', context({ environment: { name: 'ssr' } }), '<a/>', '/src/a.jsx', { moduleType: 'jsx' }));
  return r;
});
for (const [name, given] of Object.entries({ runtime: { runtimeVersion: '^8.0.0' }, parallel: { parallel: 0.5 } })) {
  await step(`bad option: ${name}`, () => plugin(given));
}
