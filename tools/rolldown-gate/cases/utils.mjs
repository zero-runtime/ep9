// The functions of rolldown/utils, /experimental and /parseAst beside the builds.
import * as utils from 'rolldown/utils';
import * as experimental from 'rolldown/experimental';
import { parseAst, parseAstAsync } from 'rolldown/parseAst';
import { RolldownMagicString } from 'rolldown';
import getLogFilter from 'rolldown/getLogFilter';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { step } from './lib.mjs';

const { Visitor, parse, parseSync, transform, transformSync, minify, minifySync, parseModuleId, stringifyModuleId, TsconfigCache } = utils;
const sources = {
  'a.js': 'export default class A { #x = 1n; static { /re+/giu.test(`t${1}`); } }',
  'b.ts': 'declare module "x"; let a: number = 1; export = a;',
  'c.jsx': '<A b="1" {...c}>{/* d */}text</A>;',
  'd.js': 'let a = 1; let a = 2; return;',
  'e.js': '"\u{1F600}"; const \u4e2d = 0.1 + 1e400;',
  'f.cjs': 'with (a) { b } delete c;',
};
for (const [id, code] of Object.entries(sources)) {
  await step(`parseSync ${id}`, () => {
    const r = parseSync(id, code, { range: id === 'a.js' });
    return [r.program, r.module, r.comments, r.errors];
  });
  await step(`parse ${id}`, async () => (await parse(id, code)).program);
  await step(`parseAst ${id}`, () => parseAst(code, { lang: id.endsWith('jsx') ? 'jsx' : 'js' }));
  await step(`transform ${id}`, async () => transform(id, code, { sourcemap: true, target: 'es2020' }));
  await step(`transformSync ${id}`, () => transformSync(id, code, { jsx: { runtime: 'classic' } }));
  await step(`minify ${id}`, async () => [await minify(id, code, { sourcemap: true }), minifySync(id, code, { compress: false, mangle: { toplevel: true } })]);
}
await step('parseAstAsync', () => parseAstAsync('a + b'));
await step('Visitor', () => {
  const seen = [];
  const { program } = parseSync('a.js', 'function f(a, { b }) { if (a) return () => b; }');
  new Visitor({ Identifier(n) { seen.push(n.name); }, 'FunctionDeclaration:exit'(n) { seen.push(`exit ${n.id.name}`); }, ArrowFunctionExpression(n) { seen.push(n.type); } }).visit(program);
  return seen;
});
await step('Visitor, a bad name', () => new Visitor({ Nope() {} }));
await step('module ids', () => ['a.js?x=1&y', '/b.vue?vue&type=style&lang.css#h', 'data:text/plain,a?b', ''].map((id) => {
  const p = parseModuleId(id);
  return [p, stringifyModuleId(p)];
}));
await step('getLogFilter', () => {
  const f = getLogFilter(['code:A&!message:*x*', '!plugin:b', 'code:C*']);
  return [{ code: 'A', message: 'm' }, { code: 'A', message: 'axb' }, { code: 'B', plugin: 'b' }, { code: 'CD', plugin: 'b' }].map((l) => f(l));
});
const dir = join(import.meta.dirname, 'utils-files');
mkdirSync(join(dir, 'node_modules', 'pkg'), { recursive: true });
writeFileSync(join(dir, 'tsconfig.json'), '{ "compilerOptions": { "jsx": "react", "jsxFactory": "h", /* c */ "paths": { "@/*": ["./src/*"] }, }, }');
writeFileSync(join(dir, 'node_modules', 'pkg', 'package.json'), '{ "name": "pkg", "exports": { ".": { "import": "./a.mjs", "require": "./a.cjs" }, "./x": null } }');
for (const f of ['a.mjs', 'a.cjs']) writeFileSync(join(dir, 'node_modules', 'pkg', f), '');
await step('tsconfig', async () => {
  const cache = new TsconfigCache();
  return [await transform(join(dir, 'a.tsx'), 'let a = <b/>;', { tsconfig: true }, cache), cache.size()];
});
await step('ResolverFactory', async () => {
  const r = new experimental.ResolverFactory({ conditionNames: ['import'] });
  return [r.sync(dir, 'pkg'), await r.async(dir, 'pkg'), r.cloneWithOptions({ conditionNames: ['require'] }).sync(dir, 'pkg'), r.sync(dir, 'pkg/x'), r.sync(dir, './nope')];
});
await step('isolatedDeclarationSync', () => experimental.isolatedDeclarationSync('a.ts', 'export const a: number = 1; export function f(): string { return ""; } export const b = f();', { sourcemap: true }));
await step('RolldownMagicString', () => {
  const s = new RolldownMagicString('abc \u{1F600} def\n  ghi', { filename: 'f.js' });
  const r = [];
  s.overwrite(0, 3, 'X').append('!').prepend('^').appendLeft(4, '<').appendRight(4, '>').remove(6, 8);
  r.push(s.toString(), s.hasChanged(), s.length(), s.slice(4, 6), s.isRolldownMagicString, s.constructor.name);
  const c = s.clone();
  c.replace(/g(h)/, (m, h) => h + m).replaceAll('d', 'D').indent('\t');
  r.push(c.toString(), JSON.parse(c.generateMap({ hires: true, includeContent: true, source: 's' }).toString()), s.toString());
  return r;
});
for (const [name, f] of Object.entries({
  range: (s) => s.overwrite(2, 1, 'x'), end: (s) => s.remove(0, 99), type: (s) => s.append(1), twice: (s) => s.remove(1, 3).overwrite(2, 4, 'x'),
})) await step(`RolldownMagicString, bad ${name}`, () => f(new RolldownMagicString('abcdef')).toString());
