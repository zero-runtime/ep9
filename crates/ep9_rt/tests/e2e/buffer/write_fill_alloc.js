// buf.write, buf.fill, Buffer.alloc and Buffer.of: places, lengths and encodings.
// node: 24.22.1
// stress-every: 5
'use strict';
const show = (f) => { try { const v = f(); console.log(v); } catch (e) { console.log(e.name, e.code, e.message, String(e.stack).split('\n')[0]); } };
const wr = () => Buffer.alloc(10, 0x2e);
for (const a of [['abc'], ['abc', 2], ['abc', 2, 2], ['abc', 2, 2, 'latin1'], ['abc', 'latin1'], ['616263', 'hex'], ['616263', 3, 'hex'], ['abc', 11], ['abc', -1], ['abc', 1.5], ['abc', 'nope'], ['abc', 2, 'nope'], ['abc', 0, 11], ['h\u00e9\u20ac\u{1F600}', 0, 4], ['h\u00e9\u20ac\u{1F600}', 0, 5], ['h\u00e9\u20ac\u{1F600}', 0, 9], ['\u20ac', 0, 5, 'utf16le'], ['\u20acabcdefgh', 1, 'ucs2'], [5], [undefined], [null], ['abc', undefined, 1], ['abc', null], ['abc', 10], ['abc', '3'], ['abc', 2, undefined, 'hex'], ['abc', 'utf8', 5], ['', 3], ['YWJjZGVm', 1, 4, 'base64']]) {
  const t = wr(); show(() => t.write(...a)); console.log(t.toString('latin1'));
}
for (const a of [['a'], [1], [0], ['abc'], ['\u20ac'], ['\u20ac', 1], ['\u20ac', 0, 5], ['abcd', 1, 6], ['abcd', 'hex'], ['zz', 'hex'], ['zz', 0, 3, 'hex'], ['', 2, 5], ['x', 'nope'], ['x', 0, 1, 5], [Buffer.from('xy')], [Buffer.alloc(0)], [new Uint16Array([0x4142])], [null], [undefined], [{}], [true], [1, 3], [1, 3, 5], [1, 5, 3], [1, 11], [1, 0, 11], [1, -1], ['ab', 1, 'latin1'], ['\u00e9', 'latin1'], ['\u0142', 'latin1'], ['\u{1F600}', 0, 7], ['\u{1F600}', 0, 7, 'utf16le'], ['x', 0, 5, 'utf16le']]) {
  const t = wr(); show(() => t.fill(...a) === t); console.log(t.toString('hex'));
}
for (const a of [[5], [5, 'a'], [5, 'abc'], [5, '\u20ac'], [5, 'ff', 'hex'], [5, 'zz', 'hex'], [0, 'x'], [-1], ['5'], [5, 7], [5, 257], [5, Buffer.from('ab')], [5, 'YQ==', 'base64'], [NaN], [1.5], [2 ** 53], [2 ** 53 - 1], [5, null], [5, '']]) show(() => Buffer.alloc(...a));
for (const f of ['allocUnsafe', 'allocUnsafeSlow']) for (const a of [0, 5, 70000, -1, 'x', NaN]) show(() => Buffer[f](a).length);
show(() => Buffer.of(1, 2, 300, 'x', '7'));
