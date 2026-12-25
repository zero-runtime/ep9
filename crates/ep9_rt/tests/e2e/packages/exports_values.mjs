// stress-every: 4
// `exports` that is null or false (as if it were not there), a null under a condition (it ends the
// search, also for `default`), and `%20` in the name of a file: a blank under import and in `exports`.
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import * as path from 'node:path';
const dir = path.dirname(fileURLToPath(import.meta.url));
const url = new URL('.', import.meta.url).href;
const { pathname } = new URL('.', import.meta.url);
const clean = (s) => String(s).split('\nDid you mean')[0].replaceAll(url, '<url>/').replaceAll(pathname, '<dir>/').replaceAll(dir, '<dir>').replaceAll('\\', '/');
const require = createRequire(import.meta.url);
for (const name of [
  'nullish', 'nullish/x.js', 'nullish/x', 'nullish/lib/main', 'nullish/a%20dir/b%20c.js', 'nullish/a dir/b c.js', 'nullish/none.js', 'nullish/none',
  'closed', 'closed/x.js',
  'nomap', 'nomap/sub/a%20b.js', 'nomap/sub/a b.js', 'nomap/sub/%41.js', 'nomap/sub/%2541.js', 'nomap/sub%2Fa.js',
  'nomap/sub/a%20c.js',
  'mapped/a%20b.js', 'mapped/a b.js', 'mapped/one', 'mapped/two', 'mapped/two%20', 'mapped/a%20c.js',
  'cond', 'cond/r', 'cond/deep', 'cond/next', 'cond/last', 'cond/list', 'cond/nulls', 'cond/p/a.js', 'cond/p/ab.js',
  'cond/q/a.js', 'cond/q/a', 'cond/none',
]) {
  // (A target with no extension: `require` in ep9 still finds the file, node does not.)
  const exact = ['mapped/two', 'cond/q/a'].includes(name);
  for (const [kind, load] of [['import', async (n) => (await import(n)).default], ['require', (n) => require(n)]]) {
    if (exact && kind === 'require') continue;
    try {
      print(kind, name, await load(name));
    } catch (e) {
      print(kind, name, e.name, e.code, clean(e.message).split('\nRequire stack')[0]);
    }
  }
}
