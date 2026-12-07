// console.log calls util.inspect.custom (Symbol.for('nodejs.util.inspect.custom')) with no
// require of node:util (the record is made at the first such call).
const k = Symbol.for('nodejs.util.inspect.custom');
class Event {
  constructor(type) {
    this.type = type;
  }
  [k](depth, options, inspect) {
    if (depth < 0) return this;
    return `${this.constructor.name} ${inspect({ type: this.type, bubbles: false }, { ...options, depth: options.depth === null ? null : options.depth - 1 })}`;
  }
}
console.log(new Event('x'));
console.log([new Event('y')]);
console.log({ e: { f: { g: new Event('deep') } } });
console.log('%o', new Event('z'));
console.log(typeof Symbol.for('nodejs.util.inspect.custom'));
const enc = { encoding: 'utf-8', [k](d, o, i) { return `TextEncoder ${i({ encoding: this.encoding }, o)}`; } };
console.log(enc);
