import * as utils from '@rolldown/pluginutils';
import * as filter from '@rolldown/pluginutils/filter';
import * as rolldownFilter from 'rolldown/filter';
import { step } from './lib.mjs';

const { and, or, not, id, code, moduleType, importerId, query, queries, include, exclude, interpreter, interpreterImpl, exprInterpreter } = utils;
await step('names', () => [Object.keys(utils).sort(), Object.keys(filter).sort(), Object.keys(rolldownFilter).sort()]);
for (const s of ['a.b', '/x/[id].ts', '$&^', 'a\nb', '\u{1F600}+', '', 'a-b', '\0virtual']) {
  await step(`exactRegex ${JSON.stringify(s)}`, () => [utils.exactRegex(s), utils.exactRegex(s, 'i'), utils.exactRegex(s).test(s)]);
  await step(`prefixRegex ${JSON.stringify(s)}`, () => [utils.prefixRegex(s), utils.prefixRegex(s, 'u').test(`${s}x`)]);
}
for (const s of [['foo'], ['foo', 'g'], ['a.b'], ['$x']]) await step(`wordRegex ${s}`, () => [utils.wordRegex(...s), utils.wordRegex(...s).test('a foo b')]);
await step('makeIdFiltersToMatchWithQuery', () => [
  utils.makeIdFiltersToMatchWithQuery('/a/*.js'), utils.makeIdFiltersToMatchWithQuery(['**/*.ts', /\.vue$/, /x$/i]),
  utils.makeIdFiltersToMatchWithQuery(/\.[tj]sx?$/)[Symbol.iterator] === undefined, utils.makeIdFiltersToMatchWithQuery(/a$|b/gu),
]);
const expressions = {
  id: [include(id(/\.js$/))],
  clean: [include(id('/a/b.js', { cleanUrl: true }))],
  exclude: [exclude(id(/node_modules/)), include(id(/\.js$/))],
  and: [include(and(id(/\.ts$/), code('import'), not(moduleType('json'))))],
  or: [include(or(id('/x.css'), code(/export\s+default/), moduleType('css')))],
  query: [include(query('raw', true)), exclude(query('url', 'no')), include(query('v', /^\d+$/))],
  queries: [include(queries({ a: '1', b: true }))],
  importer: [include(importerId(/main/))],
};
const modules = [
  ['/a/b.js', 'import x from "y"', 'js'], ['/a/b.js?raw', '', 'js'], ['/node_modules/c.js', 'export default 1', 'js'], ['/d.ts', 'import a', 'ts'],
  ['/e.json', 'import {}', 'json'], ['/x.css', 'a{}', 'css'], ['/f.js?a=1&b', '', 'js'], ['/g.js?v=12&url=no', '', 'js'],
];
for (const [name, e] of Object.entries(expressions)) {
  await step(`filter ${name}`, () => [e, ...modules.map(([i, c, t]) => {
    try {
      return interpreter(e, c, i, t, '/src/main.js');
    } catch (error) {
      return error.message;
    }
  })]);
}
await step('exprInterpreter', () => modules.map(([i, c, t]) => exprInterpreter(and(id(/js/), code(/./)), c, i, t)));
await step('interpreterImpl', () => modules.map(([i, c, t]) => interpreterImpl([include(id(/js/))], c, i, t)));
for (const [name, f] of Object.entries({
  and: () => and(), or: () => or(id('a')), id: () => id(1), importer: () => interpreter([include(importerId(/a/))], '', 'x', 'js'),
  empty: () => interpreter([], '', 'x', 'js'), one: () => interpreter(id('x'), '', 'x', 'js'),
})) await step(`edge ${name}`, f);
await step('withFilter', () => {
  const plugins = rolldownFilter.withFilter([{ name: 'a', transform() {} }, { name: 'b', load: { handler() {} } }],
    [{ transform: { id: /x/ } }, { load: { id: 'y' } }]);
  return plugins;
});
await step('filterVitePlugins', () => [utils.filterVitePlugins([{ name: 'a', apply: 'serve' }, [{ name: 'b' }, null, { name: 'c', apply: () => true }], false]), utils.filterVitePlugins(null)]);
