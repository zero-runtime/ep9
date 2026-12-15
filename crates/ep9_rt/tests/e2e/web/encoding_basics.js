// TextEncoder.encode and TextDecoder.decode of UTF-8, UTF-16LE and UTF-16BE (the Encoding
// Standard as node 24): the labels, the inputs (ArrayBuffer, SharedArrayBuffer, any typed
// array or DataView, with an offset, detached), U+FFFD for each maximal subpart of a bad
// UTF-8 sequence, lone surrogates and the BOM.
const te = new TextEncoder();
const hex = (u8) => Array.from(u8, (b) => b.toString(16).padStart(2, '0')).join(' ');
const units = (s) => Array.from(s, (c) => c.codePointAt(0).toString(16)).join(' ');
const enc = (v) => {
  const r = te.encode(v);
  print('encode', JSON.stringify(String(v)).slice(0, 40), '->', hex(r), r.constructor.name, r.buffer.byteLength, r.byteOffset);
};
enc('');
enc(undefined);
print('no argument', te.encode().length);
enc(null);
enc(12.5);
enc({ toString() { return 'obj'; } });
enc('a\u00e9\u4e2d\u{1f600}');
enc('\ud800');
enc('x\udc00y');
enc('\u{1f600}\ud83d');
enc('\u0000\u007f\u0080\u07ff\u0800\uffff');
for (const label of ['utf-8', 'UTF8', ' unicode-1-1-utf-8\n', 'unicode20utf8', 'x-unicode20utf8',
  'utf-16', 'UTF-16LE', 'ucs-2', 'csunicode', 'iso-10646-ucs-2', 'unicode', 'unicodefeff',
  'utf-16be', 'unicodefffe', '\tUTF-16BE\f']) {
  print('label', JSON.stringify(label), new TextDecoder(label).encoding);
}
const u8 = (...b) => new Uint8Array(b);
const dec = (label, bytes, opts) => {
  try {
    const s = new TextDecoder(label, opts).decode(bytes);
    print('decode', label, JSON.stringify(s), units(s));
  } catch (e) {
    print('decode', label, e.name, e.code, e.message);
  }
};
dec('utf-8', u8(0x61, 0xc3, 0xa9, 0xe4, 0xb8, 0xad, 0xf0, 0x9f, 0x98, 0x80));
dec('utf-8', u8(0xef, 0xbb, 0xbf, 0x61));
dec('utf-8', u8(0xef, 0xbb, 0xbf, 0x61), { ignoreBOM: true });
dec('utf-8', u8(0x61, 0xef, 0xbb, 0xbf));
// maximal subparts
dec('utf-8', u8(0xf0, 0x9f, 0x98, 0x61, 0xe4, 0xb8, 0x62, 0xc3, 0x63));
dec('utf-8', u8(0xff, 0xfe, 0x80, 0xbf, 0xc0, 0xaf, 0xc1, 0xbf));
dec('utf-8', u8(0xed, 0xa0, 0x80, 0xf4, 0x90, 0x80, 0x80, 0xe0, 0x80, 0x80));
dec('utf-8', u8(0xf0, 0x9f, 0x98));
dec('utf-8', u8(0xe0, 0xa0));
dec('utf-16le', u8(0x61, 0x00, 0x3d, 0xd8, 0x00, 0xde, 0x00, 0xd8, 0x62, 0x00));
dec('utf-16le', u8(0xff, 0xfe, 0x61, 0x00));
dec('utf-16le', u8(0xff, 0xfe, 0x61, 0x00), { ignoreBOM: true });
dec('utf-16le', u8(0xfe, 0xff, 0x61, 0x00));
dec('utf-16le', u8(0x61, 0x00, 0x62));
dec('utf-16le', u8(0x3d, 0xd8));
dec('utf-16le', u8(0x00, 0xdc, 0x61, 0x00));
dec('utf-16be', u8(0x00, 0x61, 0xd8, 0x3d, 0xde, 0x00, 0xdc, 0x00));
dec('utf-16be', u8(0xfe, 0xff, 0x00, 0x61));
dec('utf-16be', u8(0xff, 0xfe, 0x00, 0x61));
dec('utf-16be', u8(0x00, 0x61, 0xd8));
// The inputs
const td = new TextDecoder();
const ab = new TextEncoder().encode('hello, world').buffer;
print('ArrayBuffer', td.decode(ab));
print('DataView', td.decode(new DataView(ab, 7, 5)));
print('subarray', td.decode(new Uint8Array(ab).subarray(2, 9)));
print('Uint16Array', td.decode(new Uint16Array(ab, 2, 3)));
print('Float64Array', td.decode(new Float64Array(new Uint8Array([0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68]).buffer)));
print('Int8Array', td.decode(new Int8Array([104, 105])));
print('BigInt64Array', JSON.stringify(td.decode(new BigInt64Array([0x6968n]))));
const sab = new SharedArrayBuffer(4);
new Uint8Array(sab).set([0xe2, 0x82, 0xac, 0x21]);
print('SharedArrayBuffer', td.decode(sab), td.decode(new Uint8Array(sab, 3)));
const gone = new Uint8Array([0x61, 0x62]).buffer;
const view = new Uint8Array(gone);
gone.transfer();
print('detached', JSON.stringify(td.decode(gone)), JSON.stringify(td.decode(view)));
print('undefined', JSON.stringify(td.decode(undefined)), JSON.stringify(td.decode()));
print('empty', JSON.stringify(td.decode(new Uint8Array(0))), JSON.stringify(td.decode(new ArrayBuffer(0))));
const rab = new ArrayBuffer(4, { maxByteLength: 8 });
const tracking = new Uint8Array(rab);
tracking.set([0x61, 0x62, 0x63, 0x64]);
rab.resize(2);
print('resized', td.decode(tracking), td.decode(rab));
rab.resize(6);
print('grown', JSON.stringify(td.decode(tracking)));
