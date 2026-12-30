// node:tty own keys, descriptors, prototype chain, isatty edge cases, color & cursor methods.
// node: 24.22.1
// stress-every: 25
'use strict';
const tty = require('node:tty');
const { Duplex } = require('node:stream');

const isC = (f) => { try { Reflect.construct(Object, [], f); return 'C'; } catch { return 'm'; } };
const descFn = (f) => f === undefined ? '-' : `${f.name}|${f.length}|${isC(f)}|${Object.getPrototypeOf(f) === Function.prototype}`;
const show = (label, o, skip) => {
  for (const k of Reflect.ownKeys(o)) {
    if (skip && skip.has(String(k))) continue;
    const d = Object.getOwnPropertyDescriptor(o, k);
    const val = 'value' in d
      ? (typeof d.value === 'function' ? 'fn ' + descFn(d.value) : typeof d.value)
      : `get ${descFn(d.get)} set ${descFn(d.set)}`;
    console.log(label, String(k), val, (d.writable ? 'w' : '-') + (d.enumerable ? 'e' : '-') + (d.configurable ? 'c' : '-'));
  }
};

show('tty', tty);
show('ReadStream', tty.ReadStream);
show('ReadStream.prototype', tty.ReadStream.prototype);
show('WriteStream', tty.WriteStream);
show('WriteStream.prototype', tty.WriteStream.prototype);

const Socket = Object.getPrototypeOf(tty.ReadStream);
console.log('proto chain:',
  Object.getPrototypeOf(tty.WriteStream) === Socket,
  Object.getPrototypeOf(Socket) === Duplex,
  Object.getPrototypeOf(tty.ReadStream.prototype) === Socket.prototype,
  Object.getPrototypeOf(tty.WriteStream.prototype) === Socket.prototype,
  Object.getPrototypeOf(Socket.prototype) === Duplex.prototype);

// isatty edge cases (under piped test stdout, fds 0/1/2 are not TTYs in either node or ep9)
const isattyInputs = [
  -1, 1.5, NaN, Infinity, -Infinity, 2 ** 31, -(2 ** 31) - 1,
  '0', '1', '', null, undefined, false, true, {}, [], () => 0,
  Symbol('fd'), 1n, { valueOf() { return 1; } },
];
console.log('isatty edge:', isattyInputs.map((v) => String(tty.isatty(v))).join(','));
console.log('isatty -0 bool:', typeof tty.isatty(-0));

// Invalid fd constructor errors
for (const [label, fn] of [
  ['RS -1', () => new tty.ReadStream(-1)],
  ['RS 1.5', () => new tty.ReadStream(1.5)],
  ['RS NaN', () => new tty.ReadStream(NaN)],
  ['RS 2**31', () => new tty.ReadStream(2 ** 31)],
  ['RS str', () => new tty.ReadStream('1')],
  ['RS sym', () => new tty.ReadStream(Symbol('x'))],
  ['RS big', () => new tty.ReadStream(1n)],
  ['RS obj', () => new tty.ReadStream({ valueOf() { return 0; } })],
  ['WS -1', () => new tty.WriteStream(-1)],
  ['WS no-new', () => tty.WriteStream(-1)],
  ['RS no-new', () => tty.ReadStream(-1)],
]) {
  try {
    fn();
    console.log(label, 'OK');
  } catch (e) {
    console.log(label, e.name, e.code || '-', e.message.slice(0, 45));
  }
}

// Color depth & hasColors on WriteStream.prototype
const { getColorDepth, hasColors } = tty.WriteStream.prototype;
console.log('colors:',
  getColorDepth({ NO_COLOR: '1' }),
  getColorDepth({ FORCE_COLOR: '0' }),
  getColorDepth({ FORCE_COLOR: '1' }),
  getColorDepth({ FORCE_COLOR: '2' }),
  getColorDepth({ FORCE_COLOR: '3' }),
  hasColors(2, { NO_COLOR: '1' }),
  hasColors(16, { FORCE_COLOR: '1' }),
  hasColors(256, { FORCE_COLOR: '1' }),
  hasColors(256, { FORCE_COLOR: '2' }),
  hasColors({ FORCE_COLOR: '1' }),
  hasColors(16, { NO_COLOR: '1' }),
);

// Cursor & clear methods on mock WriteStream
const log = [];
const mock = {
  write(chunk, cb) { log.push(chunk); if (cb) cb(); return true; },
};
Object.setPrototypeOf(mock, tty.WriteStream.prototype);
console.log('cursorTo xy:', mock.cursorTo(5, 3, () => log.push('cb1')));
console.log('cursorTo x:', mock.cursorTo(0, () => log.push('cb2')));
console.log('moveCursor:', mock.moveCursor(2, -1, () => log.push('cb3')));
console.log('clearLine -1/0/1:', mock.clearLine(-1), mock.clearLine(0), mock.clearLine(1, () => log.push('cb4')));
console.log('clearScreenDown:', mock.clearScreenDown(() => log.push('cb5')));
console.log('mock writes:', JSON.stringify(log));

try {
  mock.cursorTo('bad');
} catch (e) {
  console.log('cursorTo bad:', e.name, e.code);
}
try {
  mock.cursorTo(undefined, 2);
} catch (e) {
  console.log('cursorTo no-x:', e.name, e.code);
}
