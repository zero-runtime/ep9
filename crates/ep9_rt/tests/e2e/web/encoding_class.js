// stress-every: 23
// The classes TextEncoder and TextDecoder as a program sees them: members, receivers, subclasses,
// a changed prototype, other realms and copies. (They are host classes: `encoding/class.rs`.)
'use strict';
const vm = require('node:vm');
const { inspect } = require('node:util');

const isConstructor = (f) => {
  try {
    Reflect.construct(Object, [], f);
    return 'constructor';
  } catch {
    return 'no constructor';
  }
};
const attrs = (d) => `${d.writable ? 'w' : '-'}${d.enumerable ? 'e' : '-'}${d.configurable ? 'c' : '-'}`;
const about = (f) => (f ? `${f.name}/${f.length} ${isConstructor(f)} [${Reflect.ownKeys(f).join()}]` : f);
const attempt = (what, f) => {
  try {
    const v = f();
    print(what, typeof v === 'string' ? JSON.stringify(v) : v);
  } catch (e) {
    print(what, e.name, e.code, e.message);
  }
};

for (const C of [TextEncoder, TextDecoder]) {
  print(about(C), attrs(Object.getOwnPropertyDescriptor(globalThis, C.name)));
  for (const key of Reflect.ownKeys(C.prototype)) {
    const d = Object.getOwnPropertyDescriptor(C.prototype, key);
    const kind = 'value' in d ? (typeof d.value === 'function' ? about(d.value) : d.value) : `get ${about(d.get)} set ${about(d.set)}`;
    print(' ', String(key), attrs(d), kind);
  }
  attempt('call', () => C());
}

// Receivers.
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-16le', { fatal: true, ignoreBOM: true });
const getter = (C, key) => Object.getOwnPropertyDescriptor(C.prototype, key).get;
for (const [what, o] of [['null', null], ['{}', {}], ['encoder', encoder], ['decoder', decoder], ['prototype', TextDecoder.prototype], ['proxy', new Proxy(decoder, {})], ['heir', Object.create(decoder)]]) {
  attempt(`${what}: encode`, () => TextEncoder.prototype.encode.call(o, 'ab').join());
  attempt(`${what}: encoding of an encoder`, () => getter(TextEncoder, 'encoding').call(o));
  attempt(`${what}: decode`, () => TextDecoder.prototype.decode.call(o, new Uint8Array([97, 0])));
  for (const key of ['encoding', 'fatal', 'ignoreBOM']) attempt(`${what}: ${key}`, () => getter(TextDecoder, key).call(o));
}

// Subclasses, and another new.target.
class Encoder extends TextEncoder {
  extra = 1;
  encode(s) {
    return super.encode(`<${s}>`);
  }
}
class Decoder extends TextDecoder {
  #calls = 0;
  decode(...args) {
    this.#calls++;
    return `${this.#calls}:${super.decode(...args)}`;
  }
  get fatal() {
    return !super.fatal;
  }
}
const e2 = new Encoder();
const d2 = new Decoder('utf8', { fatal: true });
for (let i = 0; i < 3; i++) print(e2.encode('a').join(), e2.encoding, e2.extra, d2.decode(e2.encode('b')), d2.encoding, d2.fatal, d2.ignoreBOM);
print(e2 instanceof TextEncoder, Object.prototype.toString.call(d2), inspect(e2), inspect(d2));
function Other() {}
const made = Reflect.construct(TextDecoder, ['utf-16be'], Other);
print(Object.getPrototypeOf(made) === Other.prototype, getter(TextDecoder, 'encoding').call(made), TextDecoder.prototype.decode.call(made, new Uint8Array([0, 98])));

// More properties, a frozen one, and changed prototypes.
const wide = Object.assign(new TextDecoder(), { a: 1, b: 2 });
print(wide.encoding, wide.fatal, wide.decode(new Uint8Array([99])), Object.keys(wide).join());
print(Object.freeze(new TextEncoder()).encode('z').join());
const read = (o) => o.encoding;
for (let i = 0; i < 3; i++) print(read(encoder), read(decoder));
const old = Object.getOwnPropertyDescriptor(TextEncoder.prototype, 'encoding');
Object.defineProperty(TextEncoder.prototype, 'encoding', { get() { return 'mine'; }, configurable: true });
print(read(encoder), read(e2), read(decoder));
Object.defineProperty(TextEncoder.prototype, 'encoding', old);
print(read(encoder), read(e2));
Object.defineProperty(encoder, 'encoding', { value: 'own' });
print(read(encoder), read(new TextEncoder()));

// The order in which the options and the arguments are read.
const log = [];
const options = { get stream() { log.push('stream'); return false; }, get fatal() { log.push('fatal'); return 1; }, get ignoreBOM() { log.push('ignoreBOM'); return 0; } };
const label = { toString() { log.push('label'); return ' UTF-8\n'; } };
const d3 = new TextDecoder(label, options);
print(d3.decode(new DataView(new Uint8Array([100, 101]).buffer, 1), options), d3.fatal, d3.ignoreBOM, log.join());
attempt('text throws', () => encoder.encode({ toString() { throw new RangeError('mine'); } }));

// Other realms and copies.
print(vm.runInNewContext('typeof TextEncoder + typeof TextDecoder'));
const foreign = vm.runInNewContext('new Uint8Array([104, 105])');
print(new TextDecoder().decode(foreign), new TextDecoder().decode(foreign.buffer));
attempt('another realm', () => vm.runInNewContext('decode.call({})', { decode: TextDecoder.prototype.decode }));
for (const depth of [-1, 0, 1]) print(inspect(new TextEncoder(), { depth }).replace(/\n */g, ' '), inspect({ a: { b: new TextDecoder() } }, { depth }).replace(/\n */g, ' '));
