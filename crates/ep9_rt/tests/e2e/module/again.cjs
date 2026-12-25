// stress-every: 5
// The same specifier many times in one module: the known answers of `require`, and each way out of them.
// node: 24.22.1
'use strict';
const path = require('node:path');
const print = (...a) => console.log(...a);
const own = path.join(__dirname, 'lib');
const short = (s) => String(s).replaceAll(own, 'lib').replaceAll('\\', '/');
const times = (n, f) => { let last; for (let i = 0; i < n; i++) last = f(i); return last; };
const attempt = (f) => { try { return f(); } catch (e) { return `${e.name} ${e.code}`; } };

globalThis.runs = 0;
const counted = () => require('./lib/counted.cjs');
const file = require.resolve('./lib/counted.cjs');
const first = times(20, counted);
print(first.n, first === counted(), globalThis.runs);
print(module.children.filter((m) => m.id === file).length);

// A child that the program took out comes back.
module.children.length = 0;
counted(); counted();
print(module.children.map((m) => short(m.id)));

// A deleted entry loads again.
delete require.cache[file];
print(counted().n, times(3, counted).n, globalThis.runs);

// An entry that the program put there.
const old = require.cache[file];
require.cache[file] = { exports: 'mine', loaded: true };
print(counted(), counted());
require.cache[file] = { loaded: true, get exports() { return ++globalThis.runs; } };
print(counted(), counted());
require.cache[file] = old;
print(counted() === old.exports);
old.exports = 'new exports';
print(counted());

// A built-in module, and another one in its place.
const os = times(20, () => require('os'));
const same = times(20, () => require('node:os'));
print(os === same, os === require('os'));
require.cache.os = { exports: 'my os' };
print(times(3, () => require('os')), times(3, () => require('node:os')) === os);
delete require.cache.os;
print(require('os') === os);

// A text that is made at run time, and errors.
print(times(20, (i) => require('./lib/' + 'counted' + (i % 2 ? '.cjs' : '.cjs'))));
print(times(12, () => attempt(() => require('./lib/none.cjs'))), attempt(() => require('')), attempt(() => require(1)), attempt(() => require(Symbol('x'))));

// Many specifiers of one file, 3 times.
const names = Array.from({ length: 70 }, (_, i) => `./lib/${'./'.repeat(i)}counted.cjs`);
const sum = times(3, () => names.reduce((n, name) => n + (require(name) === 'new exports'), 0));
print(sum, globalThis.runs);

// Two functions of two modules: the same text, other files.
const { createRequire } = require('module');
const inLib = createRequire(path.join(own, 'x.js'));
print(times(12, () => inLib('./counted.cjs')), times(12, () => attempt(() => require('./counted.cjs'))));

// Now the class is open. A step that the program changes counts from the next call on.
const Module = require('module');
print(times(12, counted));
module.require = (id) => `own ${id}`;
print(times(3, counted));
delete module.require;
const { _load, _cache } = Module;
Module._load = (id, parent) => `load ${id} ${parent === module}`;
print(times(3, counted));
Module._load = _load;
print(times(3, counted));
Module._cache = { __proto__: null, [file]: { exports: 'other cache', loaded: true } };
print(times(3, counted));
Module._cache = _cache;
print(times(3, counted));
const { require: first_require } = Module.prototype;
Module.prototype.require = function(id) { return `prototype ${id}`; };
print(times(3, counted));
Module.prototype.require = first_require;
Object.setPrototypeOf(module, { require: (id) => `another prototype ${id}` });
print(times(3, counted));
Object.setPrototypeOf(module, Module.prototype);
print(times(3, counted));
