import * as babel from '@babel/core';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { step } from './lib.mjs';

const plain = { babelrc: false, configFile: false };
const JSX = 'export default function App({ a, ...rest }) { return <main {...rest}><h1 key="k" title={a}>Hi &amp; {a}</h1>{/* c */}<><b/></></main>; }';
await step('names', () => [Object.keys(babel).sort(), babel.version, babel.DEFAULT_EXTENSIONS, babel.getEnv()]);
for (const [name, options] of Object.entries({
  automatic: {}, development: { development: true }, classic: { runtime: 'classic', pragma: 'h', pragmaFrag: 'F' }, source: { importSource: 'preact', throwIfNamespace: false }, impure: { pure: false },
})) {
  await step(`preset-react ${name}`, async () => {
    const r = await babel.transformAsync(JSX, { ...plain, filename: '/src/a.jsx', sourceMaps: true, presets: [['@babel/preset-react', options]] });
    return [r.code, r.map, r.sourceType, Object.keys(r).sort()];
  });
}
const decorated = 'const log = (v, c) => v; @log class A { @log x = 1; @log static #y = 2; @log m() { return this.#z; } @log get g() { return 1; } @log accessor s = 3; #z = 4; }';
const legacy = 'const log = (t, k, d) => d; const C = class { @log m() {} }; @log class A { @log x = 1; @log m(a) { return a; } static { this.q = 1; } }';
for (const [name, code, options] of [['2023-11', decorated, { version: '2023-11' }], ['legacy', legacy, { version: 'legacy' }], ['no version', decorated, {}], ['bad', decorated, { version: '1999' }]]) {
  await step(`decorators ${name}`, () => {
    const r = babel.transformSync(code, { ...plain, filename: '/src/a.js', sourceMaps: 'both', plugins: [['@babel/plugin-proposal-decorators', options]] });
    return [r.code, r.map];
  });
}
await step('typescript syntax', () => babel.transformSync('type A = 1; let x: A = <A>1; function f<T extends object>(this: Window, a?: T): a is T { return a!; } abstract class Q<T> extends P<T> { declare y: T; constructor(private readonly z: number) { super(); } } enum E { A = "a" } namespace N { export const c = 1 }',
  { ...plain, filename: '/src/a.ts', parserOpts: { plugins: ['typescript'] }, generatorOpts: { retainLines: true } }).code);
await step('all syntax', () => babel.transformSync(`#!/usr/bin/env node
"use strict";
import a, * as b from 'x' with { type: 'json' }; export * as q from 'y'; export { a as default, b as 'str name' };
label: for (const [x = 1, ...y] of z) { if (x) continue label; else break label }
async function* g() { yield* h; for await (const k of l) await k; }
const o = { __proto__: null, [c]: 1, get d() { return 1 }, set d(v) {}, async *e() {}, 'f-g': 0x1F, 1n: .5e-3, ...r };
class C extends (class {}) { static { new.target } static async #p() { super.x?.[1]?.(2) } #q in o }
try { throw 1 } catch { } finally { debugger }
x ??= y ||= z &&= 2 ** 3 ** 4; a = b ? (c, d) : (e => ({}))(f); \`a\${b}\\u{41}\`; String.raw\`\\unicode\`; /[/]\\/(?<n>a)/dgv; import.meta.url; await import('z'); 1_000_000n; "\\u{1F600}\u{1F600}\\x41"; <!-- html
`.replace('#q in o', '#q = 1; r() { return #q in o }').replace(' <!-- html', ''), { ...plain, filename: '/src/a.js', compact: false, comments: true }).code);
await step('generator options', () => ['auto', true, false].map((compact) => babel.transformSync('/** doc */ function a ( b , c ) { return b+ +c - -b /* x */ } // end\n;;', { ...plain, compact, minified: compact === true, comments: compact !== true }).code));
for (const [name, code] of Object.entries({ token: 'let a = ;', string: 'let a = "x\n";', twice: 'let a; let a;', jsx: '<a></b>', eof: 'function f() {', regex: '/(/', wide: '"\u{1F600}"; let \u00e9 = @;', reserved: 'let let = 1', escape: '"\\u{110000}"' })) {
  await step(`error ${name}`, () => babel.transformSync(code, { ...plain, filename: '/src/a.jsx', parserOpts: { plugins: ['jsx'] } }));
}
await step('parse', () => {
  const ast = babel.parseSync('a?.b(1, "x")', plain);
  return [ast.type, ast.program.body, ast.errors, ast.tokens];
});
await step('own plugin', async () => {
  const seen = [];
  const own = ({ types: t, template }, options, dirname) => ({
    name: 'own', pre() { seen.push('pre'); }, post() { seen.push('post'); },
    visitor: {
      Identifier: { enter(path) { if (path.node.name === 'from') path.node.name = 'to'; }, exit(path) { seen.push(path.scope.hasBinding(path.node.name)); } },
      'BinaryExpression|LogicalExpression'(path) { const r = path.evaluate(); if (r.confident) path.replaceWith(t.valueToNode(r.value)); },
      CallExpression(path) { if (path.node.callee.name === 'add') path.replaceWithMultiple(template.statements('LEFT; RIGHT;')({ LEFT: path.node.arguments[0], RIGHT: path.node.arguments[1] })); },
      Program(path) { path.unshiftContainer('body', template.statement.ast`const added = ${t.stringLiteral('x')};`); seen.push(Object.keys(path.scope.bindings)); path.scope.rename('q', 'renamed'); },
    },
  });
  const r = await babel.transformAsync('let from = 1 + 2 * 3; add(a, "b"); const q = from ?? 1; { let q = 2; q; } q;', { ...plain, plugins: [[own, { x: 1 }]] });
  return [r.code, seen, r.metadata];
});
await step('ast to code', async () => (await babel.transformFromAstAsync(babel.template.program.ast`let x = 1; x++;`, undefined, { ...plain, cloneInputAst: true })).code);
await step('input map', () => {
  const one = babel.transformSync(JSX, { ...plain, filename: '/src/a.jsx', sourceMaps: true, presets: ['@babel/preset-react'] });
  return babel.transformSync(one.code, { ...plain, filename: '/src/a.jsx', sourceMaps: true, inputSourceMap: one.map, plugins: [] }).map;
});
await step('external helpers', () => babel.buildExternalHelpers(['classPrivateFieldGet2', 'applyDecs2311', 'defineProperty'], 'module').length);

// Config files, which Babel finds, loads (also as ES modules) and caches.
const dir = join(import.meta.dirname, 'babel-files');
mkdirSync(join(dir, 'sub'), { recursive: true });
writeFileSync(join(dir, 'package.json'), '{"name":"x","type":"module"}');
writeFileSync(join(dir, 'babel.config.mjs'), 'export default (api) => { api.cache.using(() => 1); return { presets: ["@babel/preset-react"], env: { special: { comments: false } } }; };');
writeFileSync(join(dir, 'sub', '.babelrc.json'), '{ /* json5 */ "plugins": [["@babel/plugin-proposal-decorators", { version: "2023-11", }]], "ignore": ["./no*.js"] }');
writeFileSync(join(dir, 'sub', 'package.json'), '{}');
writeFileSync(join(dir, 'sub', 'a.js'), '// c\n@d class A {} ; <A/>;');
const at = (file, more) => ({ cwd: dir, root: dir, filename: join(dir, file), babelrcRoots: true, ...more });
await step('config files', async () => (await babel.transformFileAsync(join(dir, 'sub', 'a.js'), at('sub/a.js', { envName: 'special' }))).code);
await step('ignored', async () => babel.transformAsync('x', at('sub/no1.js')));
await step('partial config', async () => {
  const c = await babel.loadPartialConfigAsync(at('sub/a.js', { showIgnoredFiles: true }));
  return [[...c.files].map((f) => f.slice(dir.length)).sort(), c.options.plugins.length, c.options.presets.length, c.hasFilesystemConfig(), c.fileHandling];
});
await step('sync with an ES module config', () => babel.transformSync('<a/>', at('b.js')).code);
for (const [name, options] of Object.entries({
  option: { nope: 1 }, preset: { presets: ['no-such-preset'] }, plugin: { plugins: ['./no.js'] }, type: { compact: 5 }, twice: { plugins: [['@babel/plugin-syntax-jsx'], ['@babel/plugin-syntax-jsx']] },
})) await step(`bad config: ${name}`, () => babel.transformSync('1', { ...plain, ...options, cwd: dir }));
