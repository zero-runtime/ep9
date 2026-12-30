// A proxy can make the chain of prototypes a circle: the walk has a limit. And the order in which it asks a proxy.
'use strict';
const names = require('./build/Release/walk.node');
const ENUMERABLE = 2;
let asked = 0;
const show = (what, o, filter = 0) => {
  asked = 0;
  const [status, r] = names(o, filter);
  console.log(what, filter, status, r instanceof Error ? `${r.name}: ${r.message}` : r.map(String).join(), 'asked', asked);
};
const circle = new Proxy({ own: 1 }, { getPrototypeOf() { asked++; return circle; } });
let left = 0;
const some = new Proxy({ a: 1 }, { getPrototypeOf() { asked++; return --left > 0 ? some : null; } });
for (const filter of [0, ENUMERABLE]) {
  show('a circle', circle, filter);
  show('a circle above an object', Object.create(circle, { x: { value: 1 } }), filter);
  left = 3;
  show('three times', some, filter);
}
show('a trap that throws', new Proxy({}, { getPrototypeOf() { asked++; throw new TypeError('no'); } }));
for (const filter of [0, ENUMERABLE]) {
  const log = [];
  const told = (name, target, ...more) => { log.push([name, ...more.map(String)].join(' ')); return Reflect[name](target, ...more); };
  const above = new Proxy({ c: 1 }, { ownKeys: (t) => told('ownKeys', t), getPrototypeOf: (t) => { told('getPrototypeOf', t); return null; }, getOwnPropertyDescriptor: (t, k) => told('getOwnPropertyDescriptor', t, k) });
  const first = new Proxy({ a: 1, b: 2 }, { ownKeys: (t) => told('ownKeys', t), getPrototypeOf: (t) => { told('getPrototypeOf', t); return above; }, getOwnPropertyDescriptor: (t, k) => told('getOwnPropertyDescriptor', t, k) });
  show('order', first, filter);
  console.log(log.join('; '));
}
