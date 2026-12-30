// stress-every: 5
// for-in over each kind of object: an own key that is not enumerable hides the same key of a prototype,
// also the keys that an object does not store (the length of an array, the prototype of a function).
const P = () => ({ length: 5, name: 1, prototype: 2, a: 1, lastIndex: 3, callee: 4, stack: 5, message: 6, constructor: 9, 0: 'z', 5: 'y', toString: 1, size: 1, byteLength: 1, description: 1, cause: 1, errors: 1, raw: 1, index: 1, input: 1, groups: 1 });
const f = (n, o) => { let r = []; try { Object.setPrototypeOf(o, P()); for (const k in o) r.push(k); } catch (e) { r.push(e.name); } print(n, r.join()); };
f('array', [1, 2]); f('array0', []); f('holey', [1, , 3]); f('double', [1.5, 2]); 
f('frozen', [1, 2]); { const a = [1, 2]; a.x = 1; f('arrayx', a); } { const a = [1, 2]; Object.defineProperty(a, 0, { enumerable: false, value: 1 }); f('arraydict', a); }
{ const a = []; a[1e6] = 1; f('sparse', a); } { const a = [1]; a.length = 0; f('zerolen', a); }
f('fn', function () { }); f('arrow', () => 1); f('named', function nm(a, b) { 'use strict'; }); f('class', class { static a = 5; }); f('class2', class A { static x() { } }); f('asyncfn', async function () { }); f('gen', function* () { }); f('method', ({ m() { } }).m); f('getter', Object.getOwnPropertyDescriptor({ get q() { return 1; } }, 'q').get); f('bound', (function (a) { }).bind(null)); f('native', Math.max.bind.call.bind(1)); f('host', Array.prototype.map); f('ctor', Map);
{ const g = function () { }; g.a; g.name; g.length; g.prototype; f('fnmat', g); } { const g = function () { }; delete g.length; delete g.name; f('fndel', g); } { const g = () => 1; delete g.name; f('fndel2', g); }
f('string', new String('ab')); f('string0', new String('')); { const s = new String('ab'); s.q = 1; s[7] = 1; f('stringx', s); } f('number', new Number(1)); f('bool', new Boolean(true)); f('sym', Object(Symbol('d')));
f('regexp', /x/g); { const r = /x/; r.q = 1; f('regexp2', r); } f('error', new Error('x')); f('error0', new Error()); f('errorc', new Error('x', { cause: 1 })); f('agg', new AggregateError([1], 'm')); f('date', new Date(0));
f('args', (function () { return arguments; })(1, 2)); f('args_strict', (function () { 'use strict'; return arguments; })(1, 2)); f('args_mapped', (function (a) { return arguments; })(1, 2)); { const a = (function (a) { return arguments; })(1, 2); delete a[0]; delete a.length; f('argsdel', a); }
f('u8', new Uint8Array(2)); f('u80', new Uint8Array(0)); f('f64', new Float64Array(1)); { const u = new Uint8Array(1); u.q = 1; f('u8x', u); } { const b = new ArrayBuffer(4, { maxByteLength: 8 }); const u = new Uint8Array(b); b.resize(0); f('u8r', u); } { const b = new ArrayBuffer(4); const u = new Uint8Array(b); b.transfer(); f('u8d', u); } 
f('buffer', new ArrayBuffer(2)); f('dv', new DataView(new ArrayBuffer(2))); f('map', new Map([[1, 2]])); f('set', new Set([1])); f('weakmap', new WeakMap()); f('promise', Promise.resolve()); f('proxyarr', new Proxy([1, 2], {})); f('proxyfn', new Proxy(function () { }, {})); f('proxystr', new Proxy(new String('ab'), {}));
f('match', /(?<q>b)/.exec('abc')); (function (s) { f('tag', [...s]); })`a${1}b`; f('null', Object.create(null)); f('iter', [][Symbol.iterator]()); f('genobj', (function* () { })()); { const o = { a: 1, b: 2 }; Object.defineProperty(o, 'length', { value: 1, configurable: true }); f('objhid', o); delete o.b; f('objhid2', o); Object.defineProperty(o, '0', { value: 1 }); f('objhid3', o); Object.freeze(o); }
{ const mid = Object.setPrototypeOf([7], P()); const o = { z: 1 }; Object.setPrototypeOf(o, mid); let r = []; for (const k in o) r.push(k); print('chain array', r.join()); r = []; for (const k in o) r.push(k); print('chain array2', r.join()); }
{ const mid = Object.setPrototypeOf(function () { }, P()); const o = { z: 1 }; Object.setPrototypeOf(o, mid); let r = []; for (const k in o) r.push(k); print('chain fn', r.join()); r = []; for (const k in o) r.push(k); print('chain fn2', r.join()); }
{ const mid = Object.setPrototypeOf(new String('ab'), P()); const o = { z: 1, 1: 4 }; Object.setPrototypeOf(o, mid); let r = []; for (const k in o) r.push(k); print('chain str', r.join()); }
{ const mid = Object.setPrototypeOf(/x/, P()); const o = { z: 1, 1: 4 }; Object.setPrototypeOf(o, mid); let r = []; for (const k in o) r.push(k); print('chain re', r.join()); }
{ class A { static length = 1; static name = 'q'; } f('classl', A); class B { static get length() { return 1; } } f('classg', B); }
{ const o = []; Object.defineProperty(o, 'length', { writable: false }); f('lenro', o); }
// A proxy lists its keys in the order that its trap gives, indices too, and they hide those behind it.
const order = new Proxy({}, {
  ownKeys: () => ['b', '1', 'a', '0'],
  getOwnPropertyDescriptor: (t, k) => ({ value: k, enumerable: k !== '1', configurable: true }),
});
f('proxy order', order);
{ const o = Object.setPrototypeOf([7, 8], order); let r = []; for (const k in o) r.push(k); print('proxy behind', r.join()); }
// A long list with a proxy behind it, and a proxy with a long list.
{
  const names = Array.from({ length: 300 }, (_, i) => (i % 3 ? 'k' : '') + (299 - i));
  const long = new Proxy({}, {
    ownKeys: () => names,
    getOwnPropertyDescriptor: (t, k) => ({ value: k, enumerable: k !== '299', configurable: true }),
  });
  const o = Object.setPrototypeOf({ k298: 1, 296: 1, k1: 1, z: 1 }, long);
  let r = []; for (const k in o) r.push(k); print(r.length, new Set(r).size, r.slice(0, 9).join(), r.slice(-3).join());
  Object.setPrototypeOf(long, { 299: 1, k298: 1, last: 1 });
  r = []; for (const k in long) r.push(k); print(r.length, new Set(r).size, r.includes('299'), r.slice(-3).join());
  const own = {}; for (const k of names) own[k] = 1;
  r = []; for (const k in Object.setPrototypeOf(own, order)) r.push(k); print(r.length, new Set(r).size, r.slice(-3).join());
}
