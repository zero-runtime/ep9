// stress-every: 7
// Constructors with a known first shape, and classes whose objects come with their constant fields: the
// function, its prototype and the new objects change between the constructs and keep a fast shape
// (`props/refit.rs`), or the function is in dictionary mode. T1 text pushes the frames of these constructs
// itself (`t1_shared.rs` of ep9_cli runs this program too).
const N = 3;
const say = (f) => { try { return String(f()); } catch (e) { return e.name; } };
const look = (o) => Object.keys(o).join('') + JSON.stringify(o) + (o.p ? say(() => o.p()) : '-') + (o.up || '') + (Object.isFrozen(o) ? 'F' : '') + (Object.isExtensible(o) ? '' : 'N');
const alter = (o, how) => {
  if (how === 1) delete o.a; if (how === 2) Object.freeze(o); if (how === 3) Object.defineProperty(o, 'b', { value: 7, enumerable: false });
  if (how === 4) Object.setPrototypeOf(o, { up: 'up' }); if (how === 5) Object.preventExtensions(o);
};
const Up = class { static up = 1; };
const changes = {
  freeze(K) { Object.freeze(K); }, name(K) { Object.defineProperty(K, 'name', { value: 'R' }); },
  later(K) { delete K.s1; K.s1 = 3; }, parent(K) { const p = Object.getPrototypeOf(K); Object.setPrototypeOf(K, Up); Object.setPrototypeOf(K, p); },
  frozenPrototype(K) { Object.freeze(K.prototype); },
  prototype(K) { K.prototype = { p() { return 'new'; } }; }, fixed(K) { Object.defineProperty(K, 'prototype', { writable: false }); }, length(K) { delete K.length; },
};
const extend = (d, b) => { Object.setPrototypeOf(d, b); function T() { this.constructor = d; } T.prototype = b.prototype; d.prototype = new T(); };
const make = () => {
  class Fields { a = 1; b = 'x'; #p = null; static s1 = 1; static s2 = 2; constructor(how) { this.v = how; alter(this, how); } q() {} p() { return this.#p; } }
  class Sub extends Fields { c = 5; constructor(how) { super(how); this.w = this.a; } }
  function Plain(how) { this.a = 1; this.b = 'x'; this.v = how; alter(this, how); } Plain.s1 = 1; Plain.prototype.q = 0; Plain.prototype.p = () => 'P';
  function Leaf(how) { Plain.call(this, 0); this.l = 1; alter(this, how); } extend(Leaf, Plain); Leaf.s1 = 2;
  class Mixed extends Leaf { m = 1; }
  return [Fields, Sub, Plain, Leaf, Mixed];
};
const all = (K) => { 'use strict'; const s = []; for (let n = 0; n < N; n++) for (let how = 0; how < 6; how++) s[how] = say(() => look(new K(how))); return s.join('|'); };
// (Few rounds: the facts of 2 runs are compared, and a collection would change them.)
for (const table of [false, true]) for (const name of table ? ['freeze', 'prototype'] : Object.keys(changes)) {
  const classes = make(), out = [];
  if (table) for (const K of classes) delete K.length;
  classes.forEach((K, i) => {
    const before = all(K); changes[name](K); const after = all(K); gc(); const last = all(K);
    changes[name](classes[0]); changes[name](classes[2]); const again = all(K);
    out.push([before === after ? 'same' : after, after === last ? 'same' : last, last === again ? 'same' : again, look(Reflect.construct(classes[0], [0], K)), look(Reflect.construct(K, [0], classes[2])), Object.getOwnPropertyNames(K).filter((k) => k !== 'arguments' && k !== 'caller').join()].join(' ; '));
  });
  let h = 0; const text = out.join('\n'); for (let i = 0; i < text.length; i++) h = (h * 31 + text.charCodeAt(i)) | 0;
  print(table, name, h); if (!table) for (const l of out) print('  ' + l.slice(0, 200));
}
