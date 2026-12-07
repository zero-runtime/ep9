// node:util and node:util/types (map M4 S4 RT-NODE-B): the exports that ep9_rt has, their
// names and lengths, and the module identities.
const util = require('util');
const types = require('util/types');
const built = [
  '_extend', 'callbackify', 'debug', 'debuglog', 'deprecate', 'format', 'styleText',
  'formatWithOptions', 'inherits', 'inspect', 'isArray', 'isDeepStrictEqual',
  'markPromiseAsHandled', 'promisify', 'stripVTControlCharacters', 'toUSVString', 'types',
];
for (const k of built) {
  const v = util[k];
  console.log(k, typeof v, typeof v === 'function' ? `${v.name}/${v.length}` : '');
}
console.log(util.debug === util.debuglog, util.types === types, require('node:util') === util);
console.log(require('node:util/types') === types);
for (const k of Object.keys(types)) {
  const f = types[k];
  console.log(k, typeof f, JSON.stringify(f.name), f.length);
}
const d = Object.getOwnPropertyDescriptor(types, 'isKeyObject');
console.log(d.writable, d.enumerable, d.configurable);
console.log(types.isArrayBufferView === ArrayBuffer.isView);
console.log(Object.keys(util.inspect).join(), typeof util.inspect.defaultOptions);
console.log(util.inspect.custom === Symbol.for('nodejs.util.inspect.custom'));
console.log(util.promisify.custom === Symbol.for('nodejs.util.promisify.custom'));
const io = Object.getOwnPropertyDescriptor(util.inspect, 'defaultOptions');
console.log(typeof io.get, typeof io.set, io.enumerable, io.configurable);
console.log(util.inspect.defaultOptions);
console.log(Object.keys(util.inspect.styles).join());
console.log(Object.keys(util.inspect.colors).length, util.inspect.colors.grey === util.inspect.colors.gray);
console.log(Object.getOwnPropertyNames(util.inspect.colors).length);
