// util.getCallSites with and without source maps, and the names of the system errors.
'use strict';
const path = require('node:path');
const util = require('node:util');
const { pathToFileURL } = require('node:url');
const { getCallSites } = util;

const here = __dirname + path.sep;
const plain = (s) => s.replaceAll('\\\\', '\\').replaceAll(pathToFileURL(here).href, 'URL/').replaceAll(here, '').replaceAll('\\', '/');
// (the number of a script is not the one of node)
const shown = (sites) => sites.map((s) => plain(JSON.stringify({ ...s, scriptId: typeof s.scriptId }))).join('\n');
const thrown = (f) => { try { f(); return 'no error'; } catch (e) { return `${e.name} ${e.code} ${e.message}`; } };

function outer(count, options) {
  return (() => inner(count, options))();
}
function inner(count, options) {
  return getCallSites(count, options);
}
print(shown(outer(3)));
print(shown(outer(1)), Object.getPrototypeOf(outer(1)[0]), Object.keys(outer(1)[0]).join());
Error.stackTraceLimit = 0;
print(outer(2).length, outer({}).length > 3, getCallSites(1)[0].lineNumber);
Error.stackTraceLimit = 10;
for (const args of [[0], [201], [1.5], ['x'], [null], [[]], [1, null], [1, 5], [{ sourceMap: 1 }], [1, { sourceMap: null }], [{}, {}], [() => {}]]) {
  print(thrown(() => getCallSites(...args)));
}
print(getCallSites.name, getCallSites.length, 'prototype' in getCallSites);

process.setSourceMapsEnabled(true);
const shop = require('./maps/shop.js');
let sites;
class Guest { toString() { sites = [getCallSites(3, { sourceMap: true }), getCallSites(2, { sourceMap: false })]; return 'g'; } }
try { new shop.Shop('A').open(new Guest()); } catch {}
print(shown(sites[0]));
print(shown(sites[1]));

// Only the flag --enable-source-maps makes the sources the default.
try { new shop.Shop('B').open({ toString() { sites = getCallSites(2); return 'g'; } }); } catch {}
print(shown(sites));
// Not here: built-in functions, async functions that wait, and the sourceURL of eval code.
print(shown([1].map(() => getCallSites(2))[0]));
print(shown((0, eval)('(f) => f()\n//# sourceURL=named.js')(() => getCallSites(2))));
const waits = async () => { await null; return getCallSites().filter((s) => !s.scriptName.startsWith('node:')); };
(async () => print('waits', shown(await waits())))();

const { getSystemErrorName, getSystemErrorMessage, getSystemErrorMap } = util;
const all = getSystemErrorMap();
print(all instanceof Map, all === getSystemErrorMap(), all.size > 70);
for (const code of ['ENOENT', 'EPERM', 'EADDRINUSE', 'EOF', 'EAI_AGAIN']) {
  const [n, [name, text]] = [...all].find(([, row]) => row[0] === code);
  print(name, text, getSystemErrorName(n) === name, getSystemErrorMessage(n) === text);
}
print(getSystemErrorName(-99999), getSystemErrorMessage(-99999));
for (const v of [undefined, '1', 0, 5, -1.5, NaN, -(2 ** 60)]) {
  print(thrown(() => getSystemErrorName(v)));
  print(thrown(() => getSystemErrorMessage(v)));
}
