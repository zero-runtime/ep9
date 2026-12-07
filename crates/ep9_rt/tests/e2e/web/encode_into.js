// TextEncoder.encodeInto (the Encoding Standard as node 24): it writes whole scalars only, a
// lone surrogate is U+FFFD (1 unit read, 3 bytes written), the bytes past `written` keep their
// values; a view with an offset, a SharedArrayBuffer and a detached buffer; node's errors.
const te = new TextEncoder();
const into = (src, n, fill = 0xaa) => {
  const dest = new Uint8Array(n).fill(fill);
  const r = te.encodeInto(src, dest);
  print(JSON.stringify(src), n, '->', JSON.stringify(r), Object.keys(r).join(','), Array.from(dest, (b) => b.toString(16)).join(' '));
};
into('', 0);
into('abc', 0);
into('abc', 2);
into('abc', 5);
into('a\u00e9', 2);
into('a\u00e9', 3);
into('\u4e2d\u6587', 5);
into('\u{1f600}x', 3);
into('\u{1f600}x', 4);
into('\u{1f600}x', 5);
into('\ud800x', 2);
into('\ud800x', 3);
into('\ud800x', 4);
into('\udc00\ud800', 6);
into('\u{1f600}\ud83d', 6);
into('\u{1f600}\ud83d', 7);
// 8 zero bytes (one word) and 1 more over the old bytes.
into('\0'.repeat(9), 10);
const buf = new Uint8Array(10);
const r = te.encodeInto('h\u00e9llo', buf.subarray(3, 8));
print('subarray', JSON.stringify(r), buf.join(' '));
const sab = new Uint8Array(new SharedArrayBuffer(6));
print('SharedArrayBuffer', JSON.stringify(te.encodeInto('\u20ac\u20ac', sab)), sab.join(' '));
const ab = new ArrayBuffer(8);
const view = new Uint8Array(ab);
ab.transfer();
print('detached', JSON.stringify(te.encodeInto('abc', view)));
const rab = new ArrayBuffer(4, { maxByteLength: 8 });
const tracking = new Uint8Array(rab, 1);
rab.resize(3);
print('resized', JSON.stringify(te.encodeInto('abcdef', tracking)), new Uint8Array(rab).join(' '));
rab.resize(4);
const fixed = new Uint8Array(rab, 1, 3);
rab.resize(2);
print('out of bounds', JSON.stringify(te.encodeInto('abc', fixed)));
const errs = [
  () => te.encodeInto(1, new Uint8Array(2)),
  () => te.encodeInto(undefined, new Uint8Array(2)),
  () => te.encodeInto('a', [1, 2]),
  () => te.encodeInto('a'),
  () => te.encodeInto('a', null),
  () => te.encodeInto('a', new Uint16Array(2)),
  () => te.encodeInto('a', new Uint8ClampedArray(2)),
  () => te.encodeInto('a', new ArrayBuffer(2)),
  () => te.encodeInto('a', new DataView(new ArrayBuffer(2))),
  () => te.encodeInto('a', { __proto__: Uint8Array.prototype }),
  () => te.encodeInto('a', 5),
  () => te.encodeInto('a', 'str'),
  () => te.encodeInto(Symbol('s'), new Uint8Array(2)),
  () => TextEncoder.prototype.encodeInto.call({}, 'a', new Uint8Array(2)),
  () => TextEncoder.prototype.encode.call(new TextDecoder()),
  () => Object.getOwnPropertyDescriptor(TextEncoder.prototype, 'encoding').get.call(null),
];
for (const f of errs) {
  try {
    print('no error', JSON.stringify(f()));
  } catch (e) {
    print(e.name, e.code, e.message, '|', String(e), '|', Object.keys(e).join(','));
  }
}
// node reads `constructor?.name` once for the text of the error; a primitive constructor, or a
// name that is not a non-empty string, gives util.inspect's text.
let reads = 0;
for (const [what, dest] of [
  ['constructor 1', { constructor: 1 }],
  ['constructor "Foo"', { constructor: 'Foo' }],
  ['name ""', { constructor: { name: '' } }],
  ['name 5', { constructor: { name: 5 } }],
  ['getter 1', { get constructor() { reads++; return 1; } }],
  ['getter Bar', { get constructor() { reads++; return { get name() { reads++; return 'Bar'; } }; } }],
]) {
  reads = 0;
  try {
    print('dest', what, 'no error', JSON.stringify(te.encodeInto('a', dest)));
  } catch (e) {
    print('dest', what, e.name, e.code, e.message, '| reads', reads);
  }
}
