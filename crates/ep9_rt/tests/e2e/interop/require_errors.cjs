// stress-every: 3
// node: 24.22.1
// The errors of require (rule R11): node's class, `code`, text and own properties (`requireStack`,
// `path`, `requestPath`) for each way a specifier can fail. The files are in errors/.
const path = require('node:path');
const dir = path.join(__dirname, 'errors');
const clean = (s) =>
  s.replaceAll(require('node:url').pathToFileURL(dir).href, '<url>')
    .replaceAll(JSON.stringify(dir).slice(1, -1), '<dir>').replaceAll(dir, '<dir>')
    .replaceAll(JSON.stringify(__dirname).slice(1, -1), '<top>').replaceAll(__dirname, '<top>')
    .replaceAll('\\\\', '/').replaceAll('\\', '/')
    // node on Windows shows some paths with their long form.
    .replace(/\/?\/\?\//g, '');
const show = (e) => {
  const own = Object.fromEntries(Object.keys(e).map((k) => [k, e[k]]));
  const first = e.stack.split('\n    at ')[0];
  return clean(`${e instanceof TypeError} ${e.name} ${JSON.stringify(own)}\n    ${first}`);
};
const { load, resolve } = require('./errors/load.cjs');
for (const specifier of [
  './lib/ok', './lib/none', './lib/none.js', './lib/dir', './lib/withmain', './lib/a.foo', './lib/missing.mjs',
  './lib/syntax.cjs', './lib/req_missing.cjs', './lib/req2.cjs', './lib/ok.js?x', './lib/ok.js#x',
  '#ok', '#bad', '#ext', '#a/none', '#none', '#', '#t',
  'dep', 'dep/sub', 'dep/none.js', 'none', 'none/sub', '@s/p', '@s', 'nomain', 'nopkg', 'nopkg/file',
  'exp', 'exp/gone', 'exp/null', 'exp/bad', 'exp/up', 'exp/p/none', 'exp/none', 'exp/onlyreq', 'exp/onlyimp',
  'exp/p/../i', 'nodot', 'mixed', 'badjson', 'gonemain', 'gonex', 'node:nope', 'https://example.com/x.js', 'file:///x.js', '..',
]) {
  try {
    print(`${specifier}: ${Object.keys(load(specifier))}`);
  } catch (e) {
    print(`${specifier}: ${show(e)}`);
  }
}
try {
  resolve('./none');
} catch (e) {
  print(`resolve: ${show(e)}`);
}
