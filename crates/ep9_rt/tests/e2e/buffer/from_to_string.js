// Buffer.from, Buffer.byteLength and buf.toString: each encoding, each kind of argument.
// node: 24.22.1
// stress-every: 13
'use strict';
const show = (f) => { try { const v = f(); console.log(v); } catch (e) { console.log(e.name, e.code, e.message, String(e.stack).split('\n')[0]); } };
const texts = ['', 'a', 'hello world', 'h\u00e9llo \u20ac \u{1F600}', '\ud800x\udc00', '\u00ff\u0100', 'YWJj', 'YW=Jj', '=bad', 'a-_/+b', '0g11', 'deadbeef0', 'DEADbeef'];
const encs = ['utf8', 'UTF-8', 'utf16le', 'UCS-2', 'latin1', 'binary', 'ascii', 'hex', 'base64', 'base64url', undefined, null, '', 5];
for (const t of texts) for (const e of encs) {
  show(() => Buffer.from(t, e).toString('hex'));
  show(() => Buffer.byteLength(t, e));
}
const b = Buffer.from([0, 1, 2, 0x7f, 0x80, 0xc3, 0xa9, 0xe2, 0x82, 0xff, 0xf0, 0x9f, 0x98, 0x80, 0xed, 0xa0, 0x80]);
for (const e of [...encs, 'nope', {}, ['hex']]) for (const [s, n] of [[], [2], [2, 9], [-3, 9], [9, 2], ['3', '8'], [1.7, 7.9], [0, 1e10], [NaN, NaN], [0, null]])
  show(() => JSON.stringify(b.toString(e, s, n)));
for (const v of [undefined, null, 5, {}, true, Symbol('x'), 10n, () => 1, /re/g, { length: 3, 0: 1, 1: 300, 2: -1 }, { length: 'x' }, { type: 'Buffer', data: [1, 2] }, { valueOf() { return 'str'; } }, { [Symbol.toPrimitive]() { return 'prim'; } }, new String('boxed'), new Uint16Array([1, 256, 65535]), new ArrayBuffer(4), new Uint8Array([9, 8]), Buffer.from('zz')])
  show(() => Buffer.from(v));
const ab = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]).buffer;
for (const a of [[], [2], [2, 3], [9], [2, 9], ['1', '2'], [NaN, -1], [-1], [8], [1.5, 2.5]]) show(() => Buffer.from(ab, ...a));
