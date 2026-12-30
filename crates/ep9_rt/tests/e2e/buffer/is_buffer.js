// `Buffer.isBuffer(v)`, `buf.parent` and `buf.offset` ask `v instanceof Buffer`: what a program changes there is seen
// by the next call, also by one of a loop. The end: the global `Buffer`.
// stress-every: 7
const { log } = console;
const B = Buffer, { isBuffer } = B, b = B.from('abc');
// (as long as Buffer is the prototype of no class)
const twice = () => [1, 2, 3].map(() => B.isBuffer(b)).join();
log(twice());
Object.defineProperty(B, Symbol.hasInstance, { value: () => false, configurable: true });
log(twice());
delete B[Symbol.hasInstance];
log(twice());
class Sub extends B {}
const text = (v) => { try { return String(v()); } catch (e) { return `${e.name}: ${e.message}`; } };
const moved = Object.setPrototypeOf(new Uint8Array(3), B.prototype);
const values = [b, moved, Object.setPrototypeOf(new Uint8Array(2), Sub.prototype), Object.create(B.prototype),
  Object.setPrototypeOf(new Int8Array(2), B.prototype), new Uint8Array(3), {}, 'abc', 7, null, undefined, B.prototype,
  new Proxy(b, { getPrototypeOf(t) { log('asked'); return Reflect.getPrototypeOf(t); } })];
const ask = (name) => {
  const rows = [(v) => B.isBuffer(v), (v) => isBuffer(v), (v) => Sub.isBuffer(v), (v) => isBuffer.call(Uint8Array, v)];
  log(name, rows.map((f) => values.map((v) => { text(() => f(v)); return text(() => f(v))[0]; }).join('')).join(' '),
    text(() => B.isBuffer(b)), [1, 2, 3].map(() => text(() => b.offset)).join(), text(() => b.parent === b.buffer));
};
const quiet = values.pop();
const { hasInstance } = Symbol, old = B.prototype, bytes = Object.getPrototypeOf(B), views = Object.getPrototypeOf(bytes);
ask('usual');
log(B.isBuffer(quiet), isBuffer(quiet), B.isBuffer(), new B.isBuffer(b) instanceof B.isBuffer);
for (const [name, o] of [['Buffer', B], ['Uint8Array', bytes], ['TypedArray', views]]) {
  Object.defineProperty(o, hasInstance, { value: (v) => v === 7 ? 'yes' : 0, configurable: true });
  ask(`${name} value`);
  let n = 0;
  Object.defineProperty(o, hasInstance, { get() { n++; return this === B ? undefined : null; } });
  ask(`${name} getter`);
  log(n);
  Object.defineProperty(o, hasInstance, { value: 5 });
  ask(`${name} no function`);
  delete o[hasInstance];
  ask(`${name} as before`);
}
B.prototype = Sub.prototype;
ask('other prototype');
B.prototype = 5;
ask('no prototype');
log(text(() => B.isBuffer(b)), text(() => B.isBuffer('s')));
B.prototype = old;
for (const o of [null, { __proto__: null }, { [hasInstance]: () => true }, Function.prototype, bytes]) {
  Object.setPrototypeOf(B, o);
  ask('other parent');
}
Object.setPrototypeOf(b, bytes.prototype);
ask('no Buffer any more');
Object.setPrototypeOf(b, old);
B.other = 1;
delete B.other;
ask('the end');

const d = Object.getOwnPropertyDescriptor(globalThis, 'Buffer');
log(d.get.name, d.get.length, d.set.name, d.set.length, d.enumerable, d.configurable, 'prototype' in d.get, `${d.get}`.length > 5);
const read = () => { let v; for (let i = 0; i < 4; i++) v = Buffer; return v; };
log(read() === B, d.get.call(5) === B, d.get.call() === B, text(() => new d.get()));
Buffer = 5;
log(read(), globalThis.Buffer, d.get(), typeof Buffer);
Buffer = undefined;
log(read(), typeof Buffer, 'Buffer' in globalThis);
d.set(B);
log(read() === B, require('buffer').Buffer === B);
Object.defineProperty(globalThis, 'Buffer', { get: () => 'mine' });
log(read());
delete globalThis.Buffer;
log(text(read), typeof Buffer);
Object.defineProperty(globalThis, 'Buffer', d);
log(read() === B, read().isBuffer(b));
