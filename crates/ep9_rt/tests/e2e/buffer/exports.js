// transcode, isUtf8, isAscii, atob, btoa and SlowBuffer of node:buffer.
// node: 24.22.1
// stress-every: 17
'use strict';
const m = require('buffer'), { transcode, isUtf8, isAscii, SlowBuffer } = m;
const show = (v) => (ArrayBuffer.isView(v) ? `${v.constructor.name} ${Buffer.from(v.buffer, v.byteOffset, v.byteLength).toString('hex')}` : String(v));
const run = (name, f) => { let r; try { r = show(f()); } catch (e) { r = `${e.name} ${e.code}: ${e.message} [${Object.keys(e)}] ${e.errno}`; } console.log(`${name}: ${r}`); };
const hex = (h) => Buffer.from(h, 'hex'), encs = ['utf8', 'latin1', 'ascii', 'ucs2'];
const samples = ['h\u00e9llo', '\u20ac5', '\ud83d\ude00!', 'a\u00adb\u200b\ufeffc\u2060', '\u0000\u007f\u0080\u00ff\u0100', ''].map((t) => [JSON.stringify(t), { utf8: Buffer.from(t), latin1: Buffer.from(t, 'latin1'), ascii: Buffer.from(t, 'latin1'), ucs2: Buffer.from(t, 'ucs2') }]);
for (const from of encs) for (const to of encs) for (const [name, of] of samples) run(`${from} to ${to} ${name}`, () => transcode(of[from], from, to));
for (const [h, from] of [['61ff62', 'utf8'], ['e282', 'utf8'], ['f09f98', 'utf8'], ['eda080', 'utf8'], ['c0af', 'utf8'], ['efbbbf61', 'utf8'], ['3dd8', 'ucs2'], ['3dd86100', 'ucs2'], ['00de', 'ucs2'], ['610062', 'ucs2'], ['61', 'ucs2'], ['fffe6100', 'ucs2']]) for (const to of encs) run(`${from} ${h} to ${to}`, () => transcode(hex(h), from, to));
for (const [from, to] of [['UTF-8', 'Latin1'], ['binary', 'utf16le'], ['utf-16le', 'UCS-2'], ['hex', 'utf8'], ['utf8', 'hex'], ['base64', 'ascii'], ['nope', 'utf8'], ['utf8', 'nope'], [undefined, 'latin1'], ['latin1', null], ['', ''], [5, 'utf8'], ['utf8', {}], ['utf8', ['ascii']]]) run(`${JSON.stringify(from)} to ${JSON.stringify(to)}`, () => transcode(Buffer.from('a\u00e9'), from, to));
for (const v of [undefined, 'abc', new Uint16Array(2), new ArrayBuffer(2), new DataView(new ArrayBuffer(2)), { length: 0 }]) run(`transcode ${Object.prototype.toString.call(v)}`, () => transcode(v, 'utf8', 'latin1'));
run('no bytes, bad names', () => transcode(Buffer.alloc(0), 'x', 'y')); run('Uint8Array', () => transcode(new Uint8Array([65, 0xe9]), 'latin1', 'utf8')); run('own memory', () => { const r = transcode(Buffer.from('abc'), 'utf8', 'utf8'); return `${r.byteOffset} ${r.buffer.byteLength}`; });
for (const h of ['', '61', 'c3a9', 'ff', 'e282', 'e282ac', 'eda080', 'f09f9880', 'f4908080', '7f', '80']) { const b = hex(h), ab = b.buffer.slice(b.byteOffset, b.byteOffset + b.length); console.log(h, isUtf8(b), isAscii(b), isUtf8(ab), isAscii(ab)); }
{ const s = new SharedArrayBuffer(3); new Uint8Array(s).set([0xc3, 0xa9, 65]); console.log(isUtf8(s), isAscii(s), isUtf8(new Uint8Array(s, 1)), isAscii(new Uint8Array(s, 2)), isUtf8(new Uint16Array([0x6161])), isAscii(new Float64Array([1.5])), isAscii(new Float32Array(3))); const ab = new ArrayBuffer(4), u = new Uint8Array(ab).fill(255); structuredClone(ab, { transfer: [ab] }); console.log(isUtf8(ab), isAscii(ab), isUtf8(u), isAscii(u)); }
for (const f of [isUtf8, isAscii]) for (const v of [undefined, null, 'abc', [1], {}, new DataView(new ArrayBuffer(1)), 5]) run(`${f.name} ${Object.prototype.toString.call(v)}`, () => f(v));
console.log(m.atob === globalThis.atob, m.btoa === globalThis.btoa, m.atob('aGk='), m.btoa('hi')); run('atob', () => m.atob('a')); run('btoa', () => m.btoa('\u0100')); run('no argument', () => m.atob());
// SlowBuffer: one warning at the first call.
const said = []; process.emitWarning = function(...a) { said.push(`${this === undefined} ${a.map((v) => (typeof v === 'function' ? v === SlowBuffer : v)).join(' | ')}`); };
const inner = Object.getPrototypeOf(SlowBuffer); console.log(inner.name, inner.length, SlowBuffer.name, SlowBuffer.length, SlowBuffer.prototype === inner.prototype, inner.prototype.constructor === inner, Object.getPrototypeOf(inner) === Uint8Array, Object.getPrototypeOf(inner.prototype) === Uint8Array.prototype, inner !== SlowBuffer);
run('SlowBuffer', () => { const s = SlowBuffer(4); return `${s.constructor === Buffer} ${s.length} ${s.buffer.byteLength}`; }); run('new SlowBuffer', () => { const s = new SlowBuffer(0); return `${s instanceof Buffer} ${s instanceof SlowBuffer} ${s.length}`; });
for (const v of [undefined, '4', -1, NaN, 2 ** 53, {}]) run(`SlowBuffer ${v}`, () => SlowBuffer(v)); console.log(said.length, said[0]);
class Mine extends SlowBuffer {} run('a class on SlowBuffer', () => { const s = new Mine(3); return `${s.constructor.name} ${s.length}`; });
