// node: 24.22.1
// The functions of the module are read as properties. A program can put the same function there as the other kind of
// property: a getter in the place of a value, or a value in the place of a getter. Then a read gives something else.
const { StringDecoder } = require('string_decoder');
// (printed at the end: with a replaced `length` the console of node itself stops the process on Windows)
const lines = [];
const print = (...list) => lines.push(list.join(' '));
const attempt = (name, f) => {
    try {
        print(name, f());
    } catch (e) {
        print(name, e.name, e.message);
    }
};
const swapped = (o, key, change, run) => {
    const old = Object.getOwnPropertyDescriptor(o, key);
    Object.defineProperty(o, key, { configurable: true, ...change(old) });
    try {
        run();
    } finally {
        Object.defineProperty(o, key, old);
    }
};
const asGetter = ({ value }) => ({ get: value });
const buf = Buffer.from('0123456789');

swapped(Buffer.prototype, 'subarray', asGetter, () => attempt('slice', () => buf.slice(2, 4).toString()));
swapped(Buffer, 'allocUnsafeSlow', asGetter, () => attempt('a long text', () => Buffer.from('x'.repeat(100_000)).length));
swapped(Buffer, 'alloc', asGetter, () => attempt('a decoder', () => new StringDecoder('utf8').lastNeed));

const Typed = Object.getPrototypeOf(Uint8Array.prototype);
swapped(Typed, 'length', ({ get }) => ({ value: get }), () => {
    attempt('from a view with a value length', () => Buffer.from(new Uint8Array([1, 2, 3])).byteLength);
});
swapped(Object.prototype, 'valueOf', asGetter, () => {
    attempt('from a view with a getter valueOf', () => Buffer.from(new Uint8Array([1, 2, 3])).byteLength);
});
attempt('as before', () => [buf.slice(2, 4).toString(), new StringDecoder('utf8').write(buf)].join());
console.log(lines.join('\n'));
