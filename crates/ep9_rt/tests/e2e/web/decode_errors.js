// node's errors of TextDecoder and TextEncoder: the labels (an unknown label, or the label of
// an encoding with no decoder: node's RangeError ERR_ENCODING_NOT_SUPPORTED), the options, a
// wrong `this`, an input that is not a BufferSource (node's error of each path) and the fatal
// error (node's TypeError ERR_ENCODING_INVALID_ENCODED_DATA). The legacy encodings that node
// decodes (single-byte, CJK) are map M4 W7 piece P1b, so no test reads them.
// Control characters of a label show as \uXXXX (the .out file stays text).
const esc = (s) => s.replace(/[\u0000-\u001f\u007f-\u009f]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
const show = (what, f) => {
  try {
    const r = f();
    print(what, 'ok', typeof r === 'string' ? JSON.stringify(r) : r && r.encoding);
  } catch (e) {
    print(what, e.name, e.code, esc(e.message), '|', esc(String(e)), '|', Object.keys(e).join(','), e instanceof TypeError, e instanceof RangeError);
  }
};
for (const label of ['nope', '', 'utf-32', 'utf-7', '\u00a0utf-8', 'utf\u00ad8', 'utf-8\u0000', '\u000butf-8',
  'replacement', 'csiso2022kr', 'hz-gb-2312', 'iso-2022-cn', 'iso-2022-cn-ext', 'iso-2022-kr', 'REPLACEMENT', 'unicode-1-1-utf-7']) {
  show(`label ${JSON.stringify(label)}`, () => new TextDecoder(label));
}
show('label symbol', () => new TextDecoder(Symbol('x')));
show('label object', () => new TextDecoder({ toString() { return 'utf-16be'; } }));
show('label null', () => new TextDecoder(null));
show('label undefined', () => new TextDecoder(undefined));
show('label number', () => new TextDecoder(8));
show('options string', () => new TextDecoder('utf-8', 'x'));
show('options number', () => new TextDecoder('utf-8', 1));
show('options null', () => new TextDecoder('utf-8', null));
show('options function', () => new TextDecoder('utf-8', function f() {}));
show('options array', () => new TextDecoder('utf-8', [1]));
show('options first', () => new TextDecoder('nope', 'x'));
show('label getter order', () => new TextDecoder({ toString() { print('label toString'); return 'utf-8'; } }, { get fatal() { print('fatal read'); return true; }, get ignoreBOM() { print('ignoreBOM read'); return false; } }));
const td = new TextDecoder();
show('decode this', () => TextDecoder.prototype.decode.call({}, new Uint8Array(1)));
show('decode this null', () => TextDecoder.prototype.decode.call(null));
show('getter this', () => Object.getOwnPropertyDescriptor(TextDecoder.prototype, 'fatal').get.call(new TextEncoder()));
show('decode options', () => td.decode(new Uint8Array(1), 'x'));
show('decode options null', () => td.decode(new Uint8Array([0x61]), null));
show('decode this first', () => TextDecoder.prototype.decode.call(1, 1, 1));
show('decode options first', () => td.decode(1, 1));
show('utf-8 number', () => td.decode(1));
show('utf-8 null', () => td.decode(null));
show('utf-8 array', () => td.decode([1, 2]));
show('utf-8 string', () => td.decode('abc'));
show('utf-8 stream number', () => td.decode(1, { stream: true }));
td.decode(new Uint8Array([0xe2]), { stream: true });
show('utf-8 pending number', () => td.decode(1));
show('utf-8 after error', () => td.decode(new Uint8Array([0x61])));
// A call with no stream clears "BOM seen" before the input error and keeps the pending byte:
// the BOM that the next call completes is dropped.
const tb = new TextDecoder();
tb.decode(new Uint8Array([0x41]), { stream: true });
tb.decode(new Uint8Array([0xef]), { stream: true });
show('utf-8 pending null, BOM seen', () => tb.decode(null));
show('utf-8 BOM after error', () => tb.decode(new Uint8Array([0xbb, 0xbf]), { stream: true }));
for (const label of ['utf-16le', 'utf-16be']) {
  const d = new TextDecoder(label);
  show(`${label} number`, () => d.decode(1));
  show(`${label} object`, () => d.decode({}));
  show(`${label} stream null`, () => d.decode(null, { stream: true }));
}
for (const [label, bytes] of [['utf-8', [0x61, 0xff]], ['utf-8', [0xc3]], ['utf-8', [0xed, 0xa0, 0x80]],
  ['utf-16le', [0x00, 0xd8]], ['utf-16le', [0x61]], ['utf-16be', [0xdc, 0x00]], ['utf-16be', [0x00, 0x61, 0x00]]]) {
  const d = new TextDecoder(label, { fatal: true });
  show(`fatal ${label} ${bytes}`, () => d.decode(new Uint8Array(bytes)));
  show(`fatal ${label} after`, () => d.decode(new Uint8Array(label === 'utf-8' ? [0x61] : [0x61, 0x00].map((b, i, a) => (label === 'utf-16be' ? a[1 - i] : b)))));
}
show('fatal ok', () => new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array([0xef, 0xbb, 0xbf, 0xe2, 0x82, 0xac])));
