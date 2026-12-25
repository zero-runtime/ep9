// stress-every: 7
// The known answers of `require` for ES modules, and with other extensions and paths after the first calls.
// node: 24.22.1
'use strict';
const print = (...a) => console.log(...a);
const times = (n, f) => { let last; for (let i = 0; i < n; i++) last = f(i); return last; };
const attempt = (f) => { try { return f(); } catch (e) { return `${e.name} ${e.code}`; } };
globalThis.again = () => times(12, () => attempt(() => require('./lib/asks_again.mjs').done));
print(times(12, () => require('./lib/asks_again.mjs')).seen, globalThis.again());

// The answer stays what it was: node does not look at the extensions or the folders for a file that it has.
const data = () => require('./lib/data');
print(times(12, data));
require.extensions['.first'] = (module) => { module.exports = 'first'; };
const { '.first': f, ...rest } = require.extensions;
for (const key of Object.keys(require.extensions)) delete require.extensions[key];
Object.assign(require.extensions, { '.first': f, ...rest });
print(times(3, data));
delete require.extensions['.first'];

const pkg = () => require('dep');
print(times(12, pkg));
module.paths.length = 0;
print(times(3, pkg), attempt(() => require('dep/other')));
module.filename = '/nowhere/x.js';
print(times(3, pkg), times(3, data));
