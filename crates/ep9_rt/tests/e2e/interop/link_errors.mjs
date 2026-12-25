// stress-every: 3
// The place and the name in the error of an import that does not link, the error of a file whose first
// fault is an import or an export, and the names of TypeScript files that import or export types.
import * as path from 'node:path';
import { port as one } from './link/types.cts';
import { port as two, server } from './link/common/lib.ts';
import { fileURLToPath } from 'node:url';
const dir = path.dirname(fileURLToPath(import.meta.url));
const url = new URL('.', import.meta.url).href.slice(0, -1);
const clean = (s) => String(s).replaceAll(url, '<url>').replaceAll(dir, '<dir>').replaceAll('\\', '/');
for (const file of [
  'default.mjs', 'default2.mjs', 'default3.mjs', 'default4.mjs', 'star.mjs', 'star2.mjs', 'named.mjs', 'named2.mjs',
  'syntax1.js', 'syntax2.js', 'syntax3.js', 'syntax4.js', 'syntax5.js',
  'syntax6.ts', 'types.cts', 'gives.cjs', 'enum.cts', 'common/lib.ts',
]) {
  try {
    print(file, Object.keys(await import(`./link/${file}`)));
  } catch (e) {
    print(file, e.name, clean(e.message));
  }
}
print(one, two, server);
