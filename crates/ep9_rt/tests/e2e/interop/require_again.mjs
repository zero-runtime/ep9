// stress-every: 3
// require() of an ES module more than once in a cycle: each try looks again if a module of the graph runs
// now, a module that an earlier graph linked is no reason, and nothing half made stays behind.
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import * as path from 'node:path';
const dir = path.dirname(fileURLToPath(import.meta.url));
const clean = (s) => String(s).replaceAll(dir, '<dir>').replaceAll('\\', '/');
globalThis.tell = (name, f) => {
  try {
    print(name, f());
  } catch (e) {
    print(name, e.name, e.code, clean(e.message));
  }
};
const require = createRequire(import.meta.url);
tell('q before', () => require('./again/p.cjs').config.port);
tell('q after', () => require('./again/q.mjs').port);
print('q', (await import('./again/q.mjs')).port);
for (const file of ['m1.mjs', 'm3.mjs', 'a.mjs', 'b.mjs', 'xy.mjs', 'z.mjs']) {
  const ns = await import(`./again/${file}`);
  print(file, Object.keys(ns), ns.got ?? ns.a ?? ns.z);
}
// y.cjs alone: the import of z.mjs is a cycle now, as nothing linked it before.
tell('n', () => require('./again/n.cjs').late);
tell('n later', () => require('./again/o.mjs').o);
