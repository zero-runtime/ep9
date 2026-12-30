// Specifiers with `?` and `#` that name no file, an error whose `code` no setter sees, and a module that a
// failed graph leaves as it is.
// node: 24.22.1
// stress-every: 5
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import * as path from 'node:path';
const dir = path.dirname(fileURLToPath(import.meta.url));
const clean = (s) => String(s).split('\n')[0].replaceAll(dir, '<dir>').replaceAll('\\', '/');
const require = createRequire(import.meta.url);
const show = async (name, f) => {
  try {
    console.log(name, Object.keys(await f()));
  } catch (e) {
    console.log(name, e.name, e.code, clean(e.message));
  }
};

// `%3F` is a character of the name; `?` in the URL starts a query.
await show('query', () => import('./odd/plugin.mjs?a=1'));
await show('name', () => import('./odd/plugin.mjs%3Fextra'));
await show('name of require', () => require('./odd/plugin.cjs?extra'));
await show('fragment', () => import('./odd/plugin.mjs#a'));
await show('# in a name', () => import('./odd/plugin.mjs%23a'));
await show('# of require', () => require('./odd/plugin.cjs#a'));

// A long text of `#` takes no long time.
const start = performance.now();
for (const n of [5_000, 100_000]) {
  try {
    require(`./${'#'.repeat(n)}`);
  } catch (e) {
    console.log(n, e.code);
  }
}
console.log('short', performance.now() - start < 1000);

// `code` is a property of its own from the start.
const seen = [];
Object.defineProperty(Error.prototype, 'code', { configurable: true, get() {}, set(v) { seen.push(v); } });
await show('import', () => import('./odd/none.mjs'));
await show('package', () => import('no-such-package'));
await show('scheme', () => import('odd:x'));
await show('require', () => require('./odd/none.cjs'));
console.log('setter', seen);
delete Error.prototype.code;

// A graph with a file that is not there: the modules that ran before stay as they are.
await show('first', () => import('./odd/count.mjs'));
await show('fails', () => import('./odd/fails.mjs'));
await show('again', () => import('./odd/count.mjs'));
console.log('runs', globalThis.runs);
