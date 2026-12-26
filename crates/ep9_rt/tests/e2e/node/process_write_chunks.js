// process.stdout.write takes a text and each view of bytes, on its short way (src/node/stdio.rs `fast_write`) and
// on the usual one, and refuses the rest with the error of the stream.
const w = process.stdout;
const views = [Buffer.from('buffer\n'), new Uint8Array([65, 66, 10]), new Uint16Array([0x4241, 0x0a43]),
  new DataView(new Uint8Array([68, 69, 70, 10]).buffer, 1, 3), Buffer.from('a large one\n').subarray(2), Buffer.alloc(0),
  new Uint8Array(new SharedArrayBuffer(2)).fill(71), '\n', ''];
for (const c of views) {
  print(w.write(c), w.write(c, 'utf8'), w.write(c, () => print('called', c.byteLength ?? c.length)));
}
const gone = (view) => {
  structuredClone(view, { transfer: [view.buffer] });
  return view;
};
for (const c of [gone(new Uint8Array([72, 73])), gone(Buffer.from(new Uint8Array(3).buffer)), null, undefined, 1, {}, [],
  new String('x'), Object.create(Buffer.prototype), new ArrayBuffer(3), Symbol.iterator, true]) {
  try {
    print('gave', w.write(c));
  } catch (e) {
    print(e.name, e.code, e.code && e.message);
  }
}
w.on('error', (e) => print('event', e.code));
print(w.writableLength);
