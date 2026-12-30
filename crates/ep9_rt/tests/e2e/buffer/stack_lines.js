// The line `at <function> (node:<module>` of the function that a program called is in `error.stack`. (The lines of node's inner
// functions and the places in its files are not in ep9.)
// stress-every: 11
'use strict';
const { StringDecoder } = require('string_decoder');
const line = (name, f) => {
  try { f(); console.log(name, 'no error'); } catch (e) {
    const lines = String(e.stack).split('\n').filter((l) => l.startsWith('    at ')).map((l) => l.slice(7));
    const at = lines.findIndex((l) => l.startsWith(`${name} (`));
    console.log(at < 0 ? `NOT FOUND ${name}: ${lines.slice(0, 3).join(' | ')}` : lines[at].replace(/:\d+:\d+\)$/, ')'), e.code);
  }
};
const b = Buffer.alloc(4), bad = {}, sym = Symbol('s');
line('Buffer.from', () => Buffer.from(5)); line('Buffer.from', () => Buffer.from('a', 'nope')); line('Buffer.from', () => Buffer.from(new ArrayBuffer(2), 3));
line('Buffer.alloc', () => Buffer.alloc('5')); line('Buffer.alloc', () => Buffer.alloc(-1)); line('Buffer.allocUnsafe', () => Buffer.allocUnsafe()); line('Buffer.allocUnsafeSlow', () => Buffer.allocUnsafeSlow(NaN));
line('Buffer.compare', () => Buffer.compare(1, b)); line('Buffer.concat', () => Buffer.concat(1)); line('Buffer.concat', () => Buffer.concat([1])); line('Buffer.byteLength', () => Buffer.byteLength(1));
line('new Buffer', () => new Buffer(5, 'utf8')); line('Buffer.write', () => b.write('a', 9)); line('Buffer.write', () => b.write(1)); line('Buffer.toString', () => b.toString('nope'));
line('Buffer.equals', () => b.equals('a')); line('Buffer.compare', () => b.compare('a')); line('Buffer.copy', () => b.copy('a')); line('Buffer.fill', () => b.fill('a', 0, 9)); line('Buffer.fill', () => b.fill('zz', 'hex'));
line('Buffer.indexOf', () => b.indexOf(bad)); line('Buffer.lastIndexOf', () => b.lastIndexOf(bad)); line('Buffer.includes', () => b.includes(bad)); line('Buffer.subarray', () => b.subarray(sym)); line('Buffer.slice', () => b.slice(sym));
line('new StringDecoder', () => new StringDecoder('nope')); line('StringDecoder.write', () => new StringDecoder().write(1)); line('StringDecoder.end', () => new StringDecoder().end(1)); line('StringDecoder.text', () => new StringDecoder().text(1));
line('new Buffer', () => new (class Mine extends Buffer { constructor() { super(5, 'utf8'); } })());
// The methods for numbers, the ones for one encoding, and the functions beside Buffer.
const { transcode, isUtf8, isAscii } = require('buffer'), m = { transcode, isUtf8, isAscii };
line('Buffer.readUIntLE', () => b.readUIntLE(0, 9)); line('Buffer.readIntBE', () => b.readIntBE(2, 3)); line('Buffer.<anonymous>', () => b.readUInt8(4)); line('Buffer.<anonymous>', () => b.readUint32LE('a')); line('Buffer.readBigUInt64LE', () => b.readBigUInt64LE(0)); line('Buffer.readBigInt64BE', () => b.readBigInt64BE(0));
line('Buffer.writeUInt8', () => b.writeUInt8(256)); line('Buffer.writeUInt16LE', () => b.writeUint16LE(1, 3)); line('Buffer.writeInt32BE', () => b.writeInt32BE({ valueOf() { throw new RangeError('mine'); } })); line('Buffer.writeUIntBE', () => b.writeUIntBE(1, 0, 0)); line('Buffer.writeBigInt64LE', () => b.writeBigInt64LE(1)); line('new <anonymous>', () => new b.readUInt16BE(0));
line('Buffer.swap16', () => Buffer.alloc(3).swap16()); line('Buffer.swap64', () => b.swap64()); line('Buffer.copyBytesFrom', () => Buffer.copyBytesFrom(1)); line('Object.transcode', () => m.transcode('a')); line('Object.transcode', () => m.transcode(b, 'x')); line('Object.isUtf8', () => m.isUtf8('a')); line('Object.isAscii', () => m.isAscii('a')); line('transcode', () => transcode('a'));
