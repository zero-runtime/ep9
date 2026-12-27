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
