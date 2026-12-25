// stress-every: 4
// node: 24.22.1
// The errors of import() (HH-9): node's class, `code`, `url`, text and hint for each way a specifier can
// fail, and the errors of the import attributes. The files are in errors/. (node looks for the file of a
// hint for a relative specifier from the current directory, ep9 from the importer: not shown here.)
import { fileURLToPath } from 'node:url';
import * as path from 'node:path';
const url = new URL('./errors/', import.meta.url);
const dir = path.dirname(fileURLToPath(new URL('./x', url)));
const clean = (s) =>
  s.replaceAll(url.href, '<url>/').replaceAll(url.pathname, '<dir>/')
    .replaceAll(JSON.stringify(dir).slice(1, -1), '<dir>').replaceAll(dir, '<dir>').replaceAll('\\\\', '/')
    .replaceAll('\\', '/').replace(/\/?\/\?\//g, '').replace(/\nDid you mean to import "\.[^"]*"\?/, '');
const show = (e) => {
  const own = Object.fromEntries(Object.keys(e).map((k) => [k, e[k]]));
  const first = e.stack.split('\n    at ')[0];
  return clean(`${e instanceof TypeError} ${e.name} ${JSON.stringify(own)}\n    ${first}`);
};
const { load } = await import('./errors/load.mjs');
for (const specifier of [
  './lib/ok.js', './lib/ok', './lib/none.js', './lib/dir', './lib/dir/', './lib/withmain', './lib/data.json',
  './lib/a.foo', './lib/a.txt', './lib/missing.mjs', './lib/noexport.mjs', './lib/noexport2.mjs',
  './lib/syntax.cjs', './lib/req2.cjs', './lib/ok.js?x', './lib%2fok.js', './lib/o%6b.js', './lib/\u00e9.js',
  '#ok', '#bad', '#ext', '#a/ok', '#a/none', '#none', '#', '#t',
  'dep', 'dep/sub', 'dep/sub.js', 'dep/none.js', 'none', 'none/sub', '@s/none', '@s/p', '@s/p/other', '@s',
  'nomain', 'nopkg', 'nopkg/file.js', 'nopkg/file', '%', 'a%2fb', 'dep/%2e%2e/x',
  'exp', 'exp/gone', 'exp/null', 'exp/bad', 'exp/up', 'exp/p/q', 'exp/p/none', 'exp/none', 'exp/dir',
  'exp/onlyreq', 'exp/onlyimp', 'exp/i.js', 'exp/p/../i', 'nodot', 'mixed', 'badjson', 'gonemain', 'gonex',
  'node:nope', 'https://example.com/x.js', 'ftp:x', '.', './',
]) {
  try {
    print(`${specifier}: ${Object.keys(await load(specifier))}`);
  } catch (e) {
    print(`${specifier}: ${show(e)}`);
  }
}
for (const [specifier, attributes] of [
  ['./lib/data.json', { type: 'json' }],
  ['./lib/ok.js', { type: 'json' }],
  ['./lib/data.json', { type: 'css' }],
  ['./lib/ok.js', { type: 'css' }],
  ['./lib/dir/index.js', { more: 'yes' }],
  ['./lib/a.txt', { type: 'json' }],
  ['./lib/none.json', { type: 'json' }],
  ['./lib/none.json', { type: 'css' }],
  ['node:path', { type: 'json' }],
]) {
  const name = `${specifier} ${JSON.stringify(attributes)}`;
  try {
    print(`${name}: ${JSON.stringify((await load(specifier, { with: attributes })).default)}`);
  } catch (e) {
    print(`${name}: ${show(e)}`);
  }
}
