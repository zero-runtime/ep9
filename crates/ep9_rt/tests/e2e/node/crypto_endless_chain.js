// createHash asks whether its first argument is a handle (`instanceof`): proxies can make the chain of prototypes
// endless, and then it is a RangeError.
// node: 24.22.1
// stress-every: 100000
'use strict';
const c = require('crypto');
let asked = 0;
const p = new Proxy({}, { getPrototypeOf: () => { asked++; return p; } });
const q = new Proxy({}, { getPrototypeOf: () => null });
for (const v of [p, Object.create(p), q]) {
  for (const f of [() => c.createHash(v), () => new c.Hash(v), () => c.hash(v, 'a')]) {
    asked = 0;
    try { f(); console.log('no error'); } catch (e) { console.log(e.name, e.code, e.message, asked > 1000); }
  }
}
