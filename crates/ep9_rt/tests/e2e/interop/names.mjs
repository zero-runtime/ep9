// stress-every: 3
// The names of a CommonJS file under import (module/names.rs, module/facade.rs): the forms that tsc,
// babel, esbuild and rollup write, names given on through require, a getter that throws, an
// exports value that is no object, a cycle, a file that is no UTF-8.
import * as path from 'node:path';
import { fileURLToPath } from 'node:url';
import tsc, { a, b as bee, default as same, __esModule, 'module.exports' as whole } from './cjs/tsc.cjs';
export { x as again, y } from './cjs/chain.cjs';
export * from './cjs/spread.cjs';
const dir = path.dirname(fileURLToPath(import.meta.url));
const show = (v) => (typeof v === 'function' ? 'function' : JSON.stringify(v));
for (const file of [
  'tsc.cjs', 'babel.cjs', 'dep.cjs', 'esbuild.cjs', 'rollup.cjs', 'chain.cjs', 'chain2.cjs', 'spread.cjs',
  'ghost.cjs', 'fn.cjs', 'prim.cjs', 'null_exports.cjs', 'undefined_exports.cjs', 'me.cjs', 'cyca.cjs', 'cycb.cjs', 'missre.cjs',
  'order.cjs', 'plain.js', 'bad.js', 'latin.cjs', 'bom.cjs',
]) {
  try {
    const ns = await import(`./cjs/${file}`);
    print(file, Object.keys(ns).map((k) => `${k}=${show(ns[k])}`).join(' '), ns.default === ns['module.exports']);
  } catch (e) {
    print(file, e.name, e.stack.split('\n    at ')[0].replaceAll(dir, '').replaceAll('\\', '/'));
  }
}
print(a, bee, same === tsc, same === whole, __esModule, tsc.default);
