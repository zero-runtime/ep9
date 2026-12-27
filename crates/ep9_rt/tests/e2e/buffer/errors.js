// The error objects of node:buffer and node:string_decoder: the message, the own keys and their order, the class, the head of the stack.
// node: 24.22.1
'use strict';
const { StringDecoder } = require('string_decoder');
const one = Buffer.from('a'), view = new DataView(new ArrayBuffer(2));
const all = {
  type: () => Buffer.from(5),
  'type of a view': () => one.equals([]),
  'type of a name': () => Buffer.alloc(3).fill('ab', 0, 1, 5),
  'type of a chunk': () => new StringDecoder().write(5),
  range: () => Buffer.alloc(-1),
  'whole number': () => Buffer.concat([one], 1.5),
  'large number': () => one.copy(Buffer.alloc(2), 0, 2 ** 33),
  encoding: () => new StringDecoder('no'),
  'encoding with half a pair': () => Buffer.from('a', '\ud800x'),
  'encoding object': () => one.toString({ a: 1 }),
  'encoding symbol': () => one.toString(Symbol('s')),
  bounds: () => Buffer.from(new ArrayBuffer(2), 3),
  'bounds of a length': () => Buffer.from(new ArrayBuffer(2), 1, 2),
  'bounds with no name': () => Buffer.prototype.fill.call(view, 'ab', 0, 3),
  value: () => Buffer.alloc(3).fill('zz', 'hex'),
  this: () => StringDecoder.prototype.write.call({}, one),
  'text of a binding': () => Buffer.alloc(1).write(5),
};
for (const [name, f] of Object.entries(all)) {
  try {
    f();
    console.log(name, 'no error');
  } catch (e) {
    const above = Object.getPrototypeOf(e);
    console.log(name, '|', JSON.stringify(e.message), '|', e.code, '|', Object.getOwnPropertyNames(e).join(), '|', Object.keys(e).join(), '|', e.constructor.name,
      Object.hasOwn(above, 'constructor'), '|', e.stack.split('\n')[0].slice(0, 40), '|', String(e).slice(0, 40));
  }
}
// One class for each code.
const proto = (f) => { try { f(); } catch (e) { return Object.getPrototypeOf(e); } };
console.log(proto(all.type) === proto(all['type of a view']), proto(all.type) === proto(all.encoding), proto(all.encoding) === proto(all['encoding object']));
