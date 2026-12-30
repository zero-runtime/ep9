// stress-every: 2
// The module of a CommonJS file with 9 or 17 names has a place more than names (module/facade.rs): nothing
// of it is seen.
import * as n8 from './places/n8.cjs';
import * as n9 from './places/n9.cjs';
import n17, * as all17 from './places/n17.cjs';
import { n16 } from './places/n17.cjs';
import * as star from './places/star.mjs';
const show = (ns) => {
  const d = Object.getOwnPropertyDescriptor(ns, 'default');
  return `${Object.keys(ns)} ${ns.default === ns['module.exports']} ${Object.keys(ns.default).length} ${Object.keys(d)}`;
};
print(show(n8));
print(show(n9));
print(show(all17), n17 === all17.default, n16, n17.n16);
print(Object.keys(star), star.n8);
const dirty = await import('./places/dirty.cjs');
for (let i = 0; i < 24; i++) delete Array.prototype[i];
print(show(dirty), dirty.a8, dirty.default.a8);
