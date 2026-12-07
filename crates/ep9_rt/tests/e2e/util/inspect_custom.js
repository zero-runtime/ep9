// util.inspect.custom: node's formatValue calls a custom inspect function with the depth left,
// node's options object (getUserOptions) and util.inspect; console.log, util.format and
// util.inspect all take it; console.dir does not.
const util = require('util');
const custom = util.inspect.custom;
class Temp {
  constructor(c) {
    this.c = c;
  }
  [custom](depth, options, inspect) {
    return `Temp<${this.c}C depth=${depth}>`;
  }
}
console.log(new Temp(21));
console.log([new Temp(1), { t: new Temp(2) }]);
console.log({ a: { b: { c: new Temp(3) } } });
console.log(util.inspect(new Temp(4), { depth: 0 }), util.inspect(new Temp(5), { depth: null }));
console.log(util.format('%s|%o|%O|%j', new Temp(6), new Temp(7), new Temp(8), new Temp(9)));
console.dir(new Temp(10));
console.log(util.inspect(new Temp(11), { customInspect: false }));
// The arguments.
const seen = {
  [custom](depth, options, inspect) {
    const keys = Object.keys(options);
    return [
      `depth=${depth}`,
      `keys=${keys.join(',')}`,
      `this=${this === seen}`,
      `inspect=${inspect === util.inspect}`,
      `stylize=${typeof options.stylize} ${options.stylize('s', 'string')}`,
      `proto=${Object.getPrototypeOf(options) === Object.prototype}`,
      `extra=${options.extra}`,
    ].join(' ');
  },
};
console.log(seen);
console.log(util.inspect(seen, { depth: 5, extra: 'user', colors: true }));
console.log(util.inspect({ x: seen }, { depth: null }));
// A multi-line result is indented at the place it goes.
const multi = { [custom]() { return 'line1\nline2'; } };
console.log({ a: { b: multi } });
// A result that is not a string is inspected.
const obj = { [custom]() { return { replaced: [1, 2], when: new Date(0) }; } };
console.log(obj, [obj]);
const prim = { [custom]() { return 42; } };
console.log(prim, util.inspect(prim), util.format('%s', prim));
// Returning `this` prints the object.
const self = { v: 1, [custom]() { return this; } };
console.log(self);
// The inspect argument with the given options; stylize with colors.
const nested = {
  [custom](depth, options, inspect) {
    return `N(${inspect({ deep: { deeper: { deepest: 1 } } }, { ...options, depth: options.depth })})`;
  },
};
console.log(nested, util.inspect(nested, { depth: 0 }));
const styled = { [custom](depth, options) { return options.stylize('green text', 'string'); } };
console.log(util.inspect(styled, { colors: true }), util.inspect(styled));
// Not called: util.inspect itself as the custom function, a prototype object.
const same = { [custom]: util.inspect, a: 1 };
console.log(util.inspect(same, { depth: 0 }));
class Proto {
  [custom]() {
    return 'instance';
  }
}
console.log(new Proto(), Proto.prototype);
// A null-prototype value gets a null-prototype options object with primitives only.
const bare = Object.create(null);
bare[custom] = function (depth, options) {
  return `bare proto=${Object.getPrototypeOf(options)} stylize=${options.stylize('x', 'number')} user=${options.u}`;
};
console.log(bare, util.inspect(bare, { u: 'p', o: {} }));
// A throw goes out.
const thrower = { [custom]() { throw new Error('from custom'); } };
try {
  console.log(thrower);
} catch (e) {
  console.log('caught', e.message);
}
// The prototype test reads only the value of an own data property `constructor` (node's
// `ObjectGetOwnPropertyDescriptor(value, 'constructor')?.value?.prototype`): a getter, own
// or inherited, is not called.
const ownGetter = { [custom]() { return 'own getter'; }, get constructor() { throw new Error('own'); } };
console.log(util.inspect(ownGetter));
const inherited = Object.create({ get constructor() { throw new Error('inherited'); } });
inherited[custom] = () => 'inherited getter';
console.log(util.inspect(inherited));
let ctorReads = 0;
const counted = { [custom]() { return 'counted'; }, get constructor() { ctorReads++; return Object; } };
console.log(util.inspect(counted), ctorReads);
const viaChain = { [custom]() { return 'via chain'; } };
Object.setPrototypeOf(viaChain, { constructor: { get prototype() { return viaChain; } } });
console.log(util.inspect(viaChain));
// Symbol.for('nodejs.util.inspect.custom') without node:util (no require).
