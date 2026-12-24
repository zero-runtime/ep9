// An Array has an own `length` that is not enumerable: it hides an enumerable one further up.
function keys(o) { const r = []; for (const k in o) r.push(k); return r.join(); }
const a = [1, 2];
a.x = 1;
print('no length up', keys(a));
Object.prototype.length = 5;
print('on Object.prototype', keys(a), '|', keys({ y: 1 }), '|', keys([]), '|', keys(new String('ab')));
delete Object.prototype.length;
const parent = { length: 1, z: 2 };
print('on the prototype', keys(Object.setPrototypeOf([7], parent)));
print('object below an array', keys(Object.setPrototypeOf({ q: 1 }, a)));
print('own length of the object below', keys(Object.setPrototypeOf({ length: 9 }, a)));
class Sub extends Array {}
Object.defineProperty(Sub.prototype, 'length', { value: 0, enumerable: true });
print('subclass', keys(new Sub(3).fill(0)));
print('proxy of an array', keys(new Proxy(Object.setPrototypeOf([1], parent), {})));
print('typed array', keys(Object.setPrototypeOf(new Uint8Array(2), parent)));
print('arguments', keys((function () { return Object.setPrototypeOf(arguments, parent); })(1)));
print('function', keys(Object.setPrototypeOf(function () {}, parent)));
