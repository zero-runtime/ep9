// util.inspect: node's getConstructorName for a chain with no constructor (Name <proto>),
// the prototype properties that showHidden adds (addPrototypeProperties), and getPrefix.
const util = require('util');
const a = Object.create(Object.create(null));
a.x = 1;
console.log(util.inspect(a), util.inspect(Object.create(Object.create(Object.create(null)))));
console.log(util.inspect({ a: Object.create(Object.create(null)) }, { depth: 0 }));
const np = Object.create(null); np.k = 1;
console.log(util.inspect(Object.create(np)));
class X { constructor() { this._y = 1; } get y() { return this._y; } set z(v) {} m() {} static s() {} }
X.prototype.data = 5;
console.log(util.inspect(new X(), { showHidden: true }), util.inspect(new X(), { showHidden: true, getters: true }));
class Y extends X { get w() { return 2; } }
console.log(util.inspect(new Y(), { showHidden: true }));
console.log(util.inspect(new Y(), { showHidden: true, colors: true }));
console.log(util.inspect({ n: new Y() }, { showHidden: true, depth: 0 }));
console.log(util.inspect([new Y()], { showHidden: true }));
class Z extends Map { get q() { return 1; } }
console.log(util.inspect(new Z([[1, 2]]), { showHidden: true }));
console.log(util.inspect(Object.create(X.prototype), { showHidden: true }));
console.log(util.inspect(X.prototype, { showHidden: true }));
console.log(util.inspect(Object.setPrototypeOf({ a: 1 }, X.prototype), { showHidden: true }));
const t = { [Symbol.toStringTag]: 'a.b.Foo' };
class Foo { get [Symbol.toStringTag]() { return 'ns.Foo'; } }
console.log(util.inspect(new Foo()), util.inspect(t));
