import Dep, { live, konst, bump, useHidden as uh } from './dep.mjs';
import * as ns from './dep.mjs';
const out = [];
let mine = 0;
export let exported = 3;
function inner(a) { let q = a + live; mine += q; exported++; return q; }
const first = await Promise.resolve(4);
for (let i = 0; i < 2; i++) { bump(i + 1); out.push(live, inner(i), ns.live); }
out.push(Dep.make(4).twice, uh(), uh(), konst, first);
const later = await (async () => { const z = await inner(1); return z; })();
out.push(later, exported, mine);
console.log(JSON.stringify(out));
