// Buffer.concat, compare, equals, slice, subarray and copy.
// node: 24.22.1
// stress-every: 5
'use strict';
const show = (f) => { try { const v = f(); console.log(v); } catch (e) { console.log(e.name, e.code, e.message, String(e.stack).split('\n')[0]); } };
const l = [Buffer.from('ab'), Buffer.from('cde'), new Uint8Array([1, 2]), Buffer.alloc(0)];
for (const a of [[l], [l, 3], [l, 0], [l, 20], [l, -1], [l, 1.5], [l, '3'], [l, null], [[]], [[], 5], [5], [[1]], [[Buffer.from('a'), new Uint16Array(2)]], [[, Buffer.from('a')]], [[Buffer.from('a'), 'b'], 4], [{ length: 1, 0: l[0] }]]) show(() => Buffer.concat(...a));
const x = Buffer.from('abcdef'), y = Buffer.from('abcxyz');
for (const a of [[y], [y, 0, 3, 0, 3], [y, 3], [y, 3, 6, 3, 6], [y, 0, 7], [y, 7], [y, 0, 6, 7], [y, 0, 6, 0, 7], [y, -1], [y, '1'], ['x'], [y, undefined, undefined, 3], [new Uint8Array([97])], [y, 4, 2], [y, 0, 6, 4, 2]]) show(() => x.compare(...a));
show(() => Buffer.compare(x, y)); show(() => Buffer.compare(x, x)); show(() => Buffer.compare(1, x)); show(() => Buffer.compare(x, 'a'));
show(() => x.equals(Buffer.from('abcdef'))); show(() => x.equals(y)); show(() => x.equals(new Uint8Array([1]))); show(() => x.equals('abc'));
for (const a of [[1], [1, 3], [-2], [-9, -1], ['2', '4'], [1.9, 3.9], [4, 2], [NaN], [99], [undefined, 2], [null, null], [2, undefined], [0, -2], [2 ** 40], [-(2 ** 40), 2 ** 40]]) { show(() => x.slice(...a)); show(() => x.subarray(...a).toString()); }
for (const a of [[y], [y, 2], [y, 2, 1], [y, 2, 1, 3], [y, -1], [y, 0, -1], [y, 0, 7], [y, 0, 0, -1], [y, 9], [y, '2', '1'], [y, 1.5], [new Uint16Array(2)], ['x'], [], [new DataView(new ArrayBuffer(3))], [y, 0, 6], [y, NaN], [y, 0, 3, 2], [y, 0, 1, 99]]) { const s = Buffer.from('123456'); y.set([97, 98, 99, 120, 121, 122]); show(() => s.copy(...a)); console.log(y.toString()); }
{ const o = Buffer.from('abcdefgh'); console.log(o.copy(o, 2, 0, 5), o.toString(), o.copy(o, 0, 3), o.toString()); }
show(() => new Buffer.from('new')); show(() => new Buffer.from([1, 2])); show(() => new Buffer.concat([Buffer.from('a'), Buffer.from('b')])); show(() => Reflect.construct(Buffer.from, ['61', 'hex'], Array)); show(() => new Buffer.from(5)); show(() => new Buffer.alloc(2)); show(() => [Buffer.from.name, Buffer.from.length, Buffer.concat.name, Buffer.concat.length, typeof Buffer.from.prototype, Object.keys(Buffer.from).length].join());
