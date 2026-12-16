// The fetch globals (R40 W2-1): after a read, node's data properties (writable, not enumerable,
// configurable); the class shapes (names, lengths, the prototype keys and attributes, the
// toStringTag), the iterator object, and the errors of a wrong receiver.
const show = (v) => JSON.stringify(v);
const attrs = (d) => [typeof d.value, d.writable, d.enumerable, d.configurable].join(' ');
const names = ['Headers'];
for (const n of names) {
  const v = globalThis[n];
  const d = Object.getOwnPropertyDescriptor(globalThis, n);
  print(n, typeof v, v.name, v.length, 'value' in d, d.writable, d.enumerable, d.configurable, d.value === v);
  print(n, 'own', Reflect.ownKeys(v).map(String).join(','));
  const p = Object.getOwnPropertyDescriptor(v, 'prototype');
  print(n, 'prototype', p.writable, p.enumerable, p.configurable);
}
print('keys', Object.keys(globalThis).filter((k) => names.includes(k)).length);
// The prototype keys, less node's util.inspect.custom (a gap of ep9_rt).
const custom = Symbol.for('nodejs.util.inspect.custom');
const keysOf = (o) => Reflect.ownKeys(o).filter((k) => k !== custom);
const P = Headers.prototype;
print('Headers.prototype', keysOf(P).map(String).join(','));
for (const k of keysOf(P)) {
  const d = Object.getOwnPropertyDescriptor(P, k);
  print(' ', String(k), attrs(d), typeof d.value === 'function' ? `${d.value.name} ${d.value.length}` : show(d.value));
}
print('iterator is entries', P[Symbol.iterator] === P.entries);
print('constructor', P.constructor === Headers);
const it = new Headers([['a', '1']]).entries();
const IP = Object.getPrototypeOf(it);
const IteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));
print('iterator proto', Reflect.ownKeys(IP).map(String).join(','), Object.getPrototypeOf(IP) === IteratorPrototype);
for (const k of Reflect.ownKeys(IP)) {
  const d = Object.getOwnPropertyDescriptor(IP, k);
  print(' ', String(k), attrs(d), typeof d.value === 'function' ? `${d.value.name} ${d.value.length}` : show(d.value));
}
print('iterator own', Reflect.ownKeys(it).length, Object.prototype.toString.call(it), it[Symbol.iterator]() === it);
print('instance own', Reflect.ownKeys(new Headers({ a: '1' })).length, String(new Headers()));
print('same iterator proto', Object.getPrototypeOf(new Headers().keys()) === IP);
// Wrong receivers: node's TypeError "Illegal invocation" (code ERR_INVALID_THIS).
const err = (e) => [e.name, e.code, show(e.message)].join(' ');
for (const m of ['append', 'delete', 'get', 'has', 'set', 'getSetCookie', 'keys', 'values', 'entries', 'forEach']) {
  for (const self of [undefined, null, 1, {}, Headers]) {
    try {
      P[m].call(self, 'a', 'b');
      print(m, 'no throw');
    } catch (e) {
      print(m, String(self === Headers ? 'Headers' : self === null ? 'null' : typeof self), err(e));
    }
  }
}
for (const self of [undefined, {}, new Headers()]) {
  try {
    IP.next.call(self);
    print('next no throw');
  } catch (e) {
    print('next', err(e));
  }
}
// A call with no new.
try {
  Headers();
} catch (e) {
  print('call', e.name);
}
// A subclass.
class H2 extends Headers {
  extra() { return this.get('a'); }
}
const h2 = new H2({ a: 'x' });
print('subclass', h2.extra(), h2 instanceof Headers, Object.prototype.toString.call(h2));
