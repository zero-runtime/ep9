// The byte moves of TextDecoder and TextEncoder (8 bytes per host call, map M4 W7 piece P1
// ENC): every byte value at every place of an 8-byte word, the words that are NaN, -0,
// Infinity or subnormal as a float64, offsets that are not a multiple of 8, and a tail of 1 to
// 7 bytes. UTF-16LE gives one unit per 2 bytes, so the units show the bytes.
const td = new TextDecoder('utf-16le');
const sum = (s) => {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0;
  return `${s.length}:${h}`;
};
const all = new Uint8Array(512);
for (let i = 0; i < 512; i++) all[i] = (i * 7 + (i >> 8)) & 0xff;
for (let off = 0; off < 9; off++) {
  print('offset', off, sum(td.decode(all.subarray(off))), sum(td.decode(all.subarray(off, off + 13))));
}
const words = {
  nan: [0, 0, 0, 0, 0, 0, 0xf8, 0x7f],
  nanPayload: [1, 2, 3, 4, 5, 6, 0xf7, 0x7f],
  negNan: [0xff, 0xee, 0xdd, 0xcc, 0xbb, 0xaa, 0xff, 0xff],
  minusZero: [0, 0, 0, 0, 0, 0, 0, 0x80],
  infinity: [0, 0, 0, 0, 0, 0, 0xf0, 0x7f],
  subnormal: [1, 0, 0, 0, 0, 0, 0, 0],
  int: [0, 0, 0, 0, 0, 0, 0xf0, 0x3f],
};
for (const [name, w] of Object.entries(words)) {
  const b = new Uint8Array([...w, ...w, 0x41]);
  const s = td.decode(b.subarray(0, 16));
  const units = Array.from(s, (c) => c.charCodeAt(0).toString(16)).join(' ');
  print(name, units, JSON.stringify(new TextDecoder().decode(b.subarray(15))), sum(td.decode(b.subarray(1))));
}
// encode and encodeInto write the same bytes that decode reads back.
const te = new TextEncoder();
let text = '';
for (let c = 0; c < 0x800; c += 3) text += String.fromCharCode(c);
text += '\u{10000}\u{10ffff}\uffff\ud7ff\ue000';
const bytes = te.encode(text);
print('round trip', bytes.length, new TextDecoder().decode(bytes) === text);
const dest = new Uint8Array(bytes.length + 5).fill(0xaa);
const r = te.encodeInto(text, dest.subarray(3));
print('encodeInto', r.read, r.written, dest[0], dest[1], dest[2], dest[3 + r.written], dest[dest.length - 1]);
print('same bytes', bytes.every((b, i) => dest[3 + i] === b));
