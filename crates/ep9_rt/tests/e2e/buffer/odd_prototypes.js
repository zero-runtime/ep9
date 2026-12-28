// A view with an unusual object among its prototypes, and a prototype of views as the receiver.
// node: 24.22.1
// stress-every: 17
'use strict';
const P = Buffer.prototype, lines = [], show = (name, f) => { let r; try { r = f(); } catch (e) { r = `${e.name} ${e.code} ${e.message}`; } lines.push(`${name}: ${typeof r === 'string' ? JSON.stringify(r) : String(r)}`); };
// An Array and a String object have a `length` of their own; a function too.
const above = { Array: () => ['x'], 'an empty Array': () => [], String: () => new String('ab'), 'an empty String': () => new String(''), function: () => (a, b, c) => 1, Number: () => new Number(5), RegExp: () => /a/g, Uint8Array: () => new Uint8Array(3), arguments: () => (function() { return arguments; })(1, 2) };
for (const name in above) for (const deep of [0, 1, 2]) {
  let p = Object.setPrototypeOf(above[name](), P); for (let i = 0; i < deep; i++) p = Object.create(p);
  const mk = () => Object.setPrototypeOf(new Uint8Array([97, 98, 99, 100]), p), b = mk(), t = Buffer.alloc(4, '.');
  for (let i = 0; i < 2; i++) show(`${name} ${deep}`, () => [b.length, P.toString.call(b), P.latin1Slice.call(b), P.copy.call(b, t), P.latin1Slice.call(P.subarray.call(b, 1)), P.latin1Slice.call(P.slice.call(b, 1, 3)), P.write.call(mk(), 'xy'), P.utf8Write.call(mk(), 'xyz', 2)].join());
}
// The getters of a view on an object that is no view.
for (const [name, o] of [['Buffer', P], ['Uint8Array', Uint8Array.prototype], ['%TypedArray%', Object.getPrototypeOf(Uint8Array.prototype)]]) for (const k of ['asciiWrite', 'latin1Write', 'utf8Write', 'hexWrite']) for (const at of [undefined, 0, -1]) show(`${k} to ${name}.prototype, ${at}`, () => P[k].call(o, 'ab', at));
console.log(lines.join('\n'));
