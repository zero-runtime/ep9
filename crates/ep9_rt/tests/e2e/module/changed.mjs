// stress-every: 10
// A program changes a file, deletes it in `require.cache` and imports it again under a URL with another
// query: the export names and the format come from the new text. A file that stays in the cache keeps them.
import { createRequire, registerHooks } from 'node:module';
import { mkdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
const require = createRequire(import.meta.url);
const dir = join(realpathSync.native(tmpdir()), `ep9 module_changed ${process.pid}`);
rmSync(dir, { recursive: true, force: true });
mkdirSync(dir);
const file = (name) => join(dir, name);
const write = (name, text) => writeFileSync(file(name), text);
const drop = (...names) => names.forEach((name) => delete require.cache[file(name)]);
const show = (ns) => Object.keys(ns).filter((key) => key !== 'module.exports')
  .map((key) => `${key}=${JSON.stringify(ns[key])}`).join(' ');
const names = (ns) => Object.keys(ns).join();
const url = (name) => name.replace(/^[^?]+/, (path) => pathToFileURL(file(path)).href);
const attempt = async (what, name, list = show) => {
  try {
    print(what, list(await import(url(name))));
  } catch (e) {
    print(what, e.name, e.message.split('\n')[0]);
  }
};

write('a.cjs', 'exports.old = 1;');
await attempt('first', 'a.cjs?1');
write('a.cjs', 'exports.fresh = 2;');
await attempt('in the cache', 'a.cjs?2');
drop('a.cjs');
await attempt('deleted', 'a.cjs?3');
await attempt('no query', 'a.cjs');
write('user.mjs', "import { fresh } from './a.cjs?4'; export { fresh };");
await attempt('static import', 'user.mjs');

// The file that gives the names on, a new one that gives the same names on. (No values: node gives `{}` for a
// file that it scanned for the names, if a file of the folder asked for it before.)
write('b.cjs', "module.exports = require('./c.cjs');");
write('c.cjs', 'exports.old = 1;');
await attempt('given on', 'b.cjs?1');
write('c.cjs', 'exports.fresh = 2;');
await attempt('in the cache', 'b.cjs?2');
drop('b.cjs', 'c.cjs');
await attempt('deleted', 'b.cjs?3', names);
write('c.cjs', 'exports.last = 3;');
write('d.cjs', "module.exports = require('./c.cjs'); exports.d = 4;");
drop('c.cjs');
await attempt('a new file', 'd.cjs', names);
drop('b.cjs');
await attempt('the first again', 'b.cjs?4', names);

// A file that `require` ran.
write('e.cjs', 'exports.old = 1;');
print('require', Object.keys(require(file('e.cjs'))));
await attempt('import', 'e.cjs?1');
write('e.cjs', 'exports.fresh = 2;');
drop('e.cjs');
print('require', Object.keys(require(file('e.cjs'))));
await attempt('import', 'e.cjs?2');
drop('e.cjs');
write('e.cjs', 'exports.last = 3;');
await attempt('import', 'e.cjs');

// The text decides the format.
write('f.js', 'exports.old = 1;');
await attempt('CommonJS', 'f.js?1');
write('f.js', 'export const fresh = 2;');
await attempt('a module', 'f.js?2');
print('require', JSON.stringify(require(file('f.js'))));
drop('f.js');
print('require', JSON.stringify(require(file('f.js'))));
await attempt('a module', 'f.js');
write('f.js', 'exports.last = 3;');
await attempt('CommonJS', 'f.js?3');
drop('f.js');
print('require', JSON.stringify(require(file('f.js'))));
await attempt('CommonJS', 'f.js?4');
write('g.js', 'let = = 1;');
await attempt('no format', 'g.js?1');
write('g.js', 'exports.g = 1;');
await attempt('CommonJS', 'g.js?2');

// Two modules of one file that wait for their turn.
write('h.cjs', 'exports.old = 1; exports.both = 1;');
const both = [import(url('h.cjs?1')), import(url('h.cjs?2'))];
print('together', (await Promise.all(both)).map(show).join(' | '));

// What a hook gave stays with the module object, not with the file.
write('i.cjs', 'exports.i = 1;');
const hook = registerHooks({
  load: (url, context, next) => (url.includes('i.cjs') ?
    { format: 'commonjs', source: 'exports.hooked = 1;', shortCircuit: true } : next(url, context)),
});
await attempt('hooked', 'i.cjs?1');
hook.deregister();
await attempt('in the cache', 'i.cjs?2');
drop('i.cjs');
await attempt('deleted', 'i.cjs?3');
await attempt('no query', 'i.cjs');

// Another object in the cache.
write('j.cjs', 'exports.j = 1; exports.k = 2;');
await attempt('first', 'j.cjs?1');
require.cache[file('j.cjs')] = { exports: { j: 'other' }, loaded: true };
await attempt('another object', 'j.cjs?2');
rmSync(dir, { recursive: true });
