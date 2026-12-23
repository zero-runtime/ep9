// stress-every: 7
// Each way out of a named access with many shapes: own fields, out of line, of a prototype that changes,
// a missing name, an accessor, a read-only field, an add, a dictionary, a proxy, a string, an Array, a
// number (the shared routines of T1; `t1_shared.rs` of ep9_cli runs this program too).
let out = [];
const show = (v) => typeof v + ':' + String(v);
const rec = (f) => { let r; try { r = show(f()); } catch (e) { r = 'throws ' + (e && e.name || e); } out.push(r); };
const row = (name) => { let h = 0; const all = out.join('|'); for (let i = 0; i < all.length; i++) h = (h * 31 + all.charCodeAt(i)) | 0; print(name, out.length, h, out.slice(-6).join(' ')); out = []; };

const get = (o) => { 'use strict'; return o.x; };
const len = (o) => { 'use strict'; return o.length; };
const set = (o, v) => { 'use strict'; o.x = v; return o.x; };
const add = (o, v) => { 'use strict'; o.fresh = v; return o.fresh; };
const make = (k, v) => ({ ['k' + k]: 1, x: v });
const proto = { x: 'p' }, below = Object.create(proto);
function kind(i) {
  switch (i % 20) {
    case 0: return { x: i };
    case 1: return { a: 1, x: i };
    case 2: return { a: 1, b: 2, x: i };
    case 3: return Object.create(below);
    case 4: return Object.assign(Object.create(below), { c: 1 });
    case 5: return Object.freeze({ f: 1, x: i });
    case 6: return { get x() { return 'g' + i; }, set x(v) { this.w = v; } };
    case 7: { const o = { x: 1, q: 1 }; delete o.x; return o; }
    case 8: return [1, 2, 3];
    case 9: return 'str' + i;
    case 10: return Object.defineProperty({ r: 1 }, 'x', { value: i, writable: false, configurable: true });
    case 11: return function () {};
    case 12: return { d: 1.5, x: i + 0.5 };
    case 13: return { s: 's', x: 's' + i };
    case 14: return new Proxy({ x: i }, {});
    case 15: { const o = {}; for (let k = 0; k < 40; k++) o['l' + k] = k; o.x = i; return o; }
    case 16: return i;
    case 17: return new Uint8Array(4);
    case 18: return Object.assign([], { x: i });
    default: return Object.create(null);
  }
}
const changes = [
  () => { proto.x = 'changed'; },
  () => { Object.defineProperty(proto, 'x', { get() { return 'getter'; }, set(v) { out.push('S' + v); }, configurable: true }); },
  () => { delete proto.x; gc(); },
  () => { Object.defineProperty(proto, 'fresh', { value: 1, writable: false }); },
  () => {},
];
for (const [r, change] of changes.entries()) {
  for (let i = 0; i < 40; i++) {
    const o = kind(i);
    rec(() => get(o)); rec(() => len(o)); rec(() => set(o, i)); rec(() => set(o, i / 4)); rec(() => set(o, 't' + i));
    rec(() => get(o)); rec(() => add(o, i)); rec(() => JSON.stringify(make(i % 9, i)));
  }
  row('turn ' + r); change();
}
// More names and slots than a byte holds.
{
  let src = '"use strict"; let s = 0;'; for (let i = 0; i < 280; i++) src += `s += o.q${i} | 0;`; src += 'o.q279 = s; return o.q279 + o.q5';
  const wide = new Function('o', src), shapes = [];
  for (let i = 0; i < 8; i++) { const o = { ['z' + i]: 1 }; for (let j = 0; j < 280; j += 1 + (i % 3)) o['q' + j] = j + i; shapes.push(o); }
  for (let i = 0; i < 24; i++) rec(() => wide(shapes[i % 8]));
  row('wide');
}
