// Objects that are frozen, sealed or not extensible keep their level under a wrap and a type tag, before and after it.
'use strict';
const m = require('./build/Release/locked.node');
class Point { #secret = 7; constructor(x) { this.x = x; this.y = -x; } get secret() { return this.#secret; } }
const makers = {
  literal: (i) => ({ x: i, y: -i }), empty: () => ({}), instance: (i) => new Point(i), array: (i) => [i, -i],
  function: (i) => Object.assign(function f() {}, { x: i }), noProto: (i) => Object.assign(Object.create(null), { x: i }),
  prototype: (i) => { const p = { x: i }; Object.create(p).x; return p; },
};
const locks = {
  freeze: Object.freeze, seal: Object.seal, preventExtensions: Object.preventExtensions,
  napiFreeze: (o) => m.lock(o, false), napiSeal: (o) => m.lock(o, true), none() {},
};
const tried = (f) => { try { f(); return 'yes'; } catch (e) { return e.name; } };
const look = (o) => [Object.isFrozen(o), Object.isSealed(o), Object.isExtensible(o), Reflect.ownKeys(o).join('+'), o.x, o.secret,
  tried(() => { o.x = 1; }), tried(() => { o.late = 1; }), tried(() => { delete o.y; }), Reflect.ownKeys(o).join('+')].join();
for (const [kind, make] of Object.entries(makers)) {
  for (const [name, lock] of Object.entries(locks)) {
    for (const first of ['lock', 'wrap']) {
      const seen = new Set();
      // (more than one, so that the later ones take the ways that the first one made)
      for (let i = 1; i <= 12; i++) {
        const o = make(3);
        if (first === 'lock') lock(o);
        const made = m.wrap(o, i).join();
        if (first === 'wrap') lock(o);
        const again = m.wrap(o, 99).join();
        const got = m.unwrap(o, false) === i;
        seen.add([made, again, got, look(o), m.unwrap(o, true) === i, m.unwrap(o, false), look(o), m.wrap(o, 5).join(), m.unwrap(o, false)].join(' '));
      }
      console.log(kind, name, first, [...seen].join(' | '));
    }
  }
}
