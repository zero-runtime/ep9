// An error whose `stack` is not a string (node's getStackString): the error goes on the path,
// so a stack that is the error itself prints `[Circular *1]`; the value is formatted 4 spaces
// in with node's recurseTimes undefined (no depth limit, NaN as the depth of a custom inspect
// function, each entry on its own line); a throw while the stack is formatted (or from
// Error.prototype.toString) gives node's `[object Error]`.
const util = require('util');
const custom = util.inspect.custom;
const withStack = (message, stack) => {
  const e = new Error(message);
  e.stack = stack;
  return e;
};
const self = new Error('self');
self.stack = self;
console.log(self);
console.log(util.inspect({ k: self }));
console.log(util.inspect(withStack('deep', { a: { b: { c: { d: { e: 1 } } } } })));
console.log(util.inspect({ outer: { e: withStack('in', { a: 1 }) } }));
console.log(util.inspect({ a: { b: { c: withStack('past depth', { x: { y: 1 } }) } } }));
console.log(util.inspect(withStack('arr', [1, 2]), { compact: 1 }));
console.log(util.inspect(withStack('num', 5)));
console.log(util.inspect(withStack('d', { [custom](depth) { return `depth=${depth}`; } })));
console.log(util.inspect(withStack('d0', { [custom](depth) { return `depth=${depth}`; } }), { depth: null }));
console.log(util.inspect(withStack('throws', { [custom]() { throw new Error('no'); } })));
const keyed = withStack('keyed', { z: 1 });
keyed.extra = { q: [1, 2] };
console.log(util.inspect(keyed));
console.log(util.inspect([withStack('grid', [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]), 'after']));
console.log(util.inspect(withStack('cmp', { a: { b: 1 } }), { compact: true }));
console.log(util.inspect(withStack('cmpf', { a: { b: 1 } }), { compact: false }));
const nameThrows = withStack('nt', '');
Object.defineProperty(nameThrows, 'name', { get() { throw new Error('n'); } });
console.log(util.inspect(nameThrows));
const both = withStack('both', { a: 1 });
Object.defineProperty(both, 'name', { get() { throw new Error('n'); } });
console.log(util.inspect(both));
console.log(util.inspect(withStack('map', new Map([[1, { x: 1 }]]))));
const chain = withStack('outer', null);
chain.stack = withStack('inner', { v: 1 });
console.log(util.inspect(chain));
const ring = { name: 'ring' };
ring.err = withStack('ring', ring);
console.log(util.inspect(ring));
console.log('end');
