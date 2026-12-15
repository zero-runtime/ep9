// util.inspect of the value kinds of node's formatRaw.
const util = require('util');
const insp = util.inspect;
console.log(insp(new Number(3)), insp(new Number(-0)), insp(new String('ab')), insp(new Boolean(false)));
console.log(insp(Object(Symbol('q'))), insp(Object(5n)));
const boxed = new String('xy');
boxed.extra = 1;
console.log(insp(boxed), insp(Object.assign(new Number(1), { k: 'v' })));
class MyNum extends Number {}
console.log(insp(new MyNum(2)));
console.log(insp(new WeakMap()), insp(new WeakSet()), insp(Promise.reject(new Error('r')).catch(() => {}) && 1));
const rejected = Promise.reject(3);
rejected.catch(() => {});
console.log(insp(rejected), insp(Promise.resolve({ a: 1 })), insp(new Promise(() => {})));
console.log(insp(new Map([[{ k: 1 }, [1, 2]]])), insp(new Set([[1], 'a'])));
class MyMap extends Map {}
class MySet extends Set {}
console.log(insp(new MyMap([[1, 2]])), insp(new MySet()), insp(new MyMap()));
console.log(insp(new Float64Array([1.5, -0])), insp(new BigInt64Array([1n, -2n])), insp(new Uint8Array(0)));
class MyArr extends Array {}
console.log(insp(MyArr.from([1, 2])), insp(Object.assign([1, 2], { extra: true })));
console.log(insp([1, , 3, , , 6]), insp(new Array(5)), insp([undefined, null]));
const nullProto = Object.create(null);
nullProto.a = 1;
console.log(insp(nullProto), insp(Object.create(null)));
const nullArr = Object.setPrototypeOf([1, 2], null);
console.log(insp(nullArr));
class Tagged {
  get [Symbol.toStringTag]() {
    return 'TagName';
  }
}
console.log(insp(new Tagged()), insp({ [Symbol.toStringTag]: 'own' }), insp(Object.assign(Object.create(null), { [Symbol.toStringTag]: 'T' })));
console.log(insp(function named() {}), insp(async () => {}), insp(function* gen() {}), insp(async function* ag() {}));
console.log(insp(class A {}), insp(class B extends Array {}), insp(class {}), insp(Math.max), insp(Math.max.bind(null)));
const withProps = Object.assign(function fp() {}, { p: 1 });
console.log(insp(withProps));
const nullFn = Object.setPrototypeOf(function nf() {}, null);
console.log(insp(nullFn));
console.log(insp({ 'a-b': 1, '__proto__x': 2, ['__proto__']: 3, 0: 'zero', [Symbol('s\n')]: 4, [Symbol()]: 5 }));
console.log(insp({ "it's": "q'uote", both: 'a\'"b', all: 'a\'"`b', ctl: '\x00\x7f\n\t\\' }));
console.log(insp(new Date(NaN)), insp(Object.assign(new Date(0), { x: 1 })));
console.log(insp(Object.assign(/re/g, { y: 2 })));
class MyRe extends RegExp {}
console.log(insp(new MyRe('a', 'i')));
const e = new RangeError('bad');
e.stack = 'RangeError: bad';
console.log(insp(e));
const e2 = new Error('with keys');
e2.stack = 'Error: with keys\n    at frame (file.js:1:1)';
e2.code = 'E_CODE';
console.log(insp(e2), insp({ nested: e2 }));
const e3 = new TypeError('m', { cause: 'why' });
e3.stack = 'TypeError: m';
console.log(insp(e3));
const e4 = new Error('outer', { cause: e3 });
e4.stack = 'Error: outer';
console.log(insp(e4));
const agg = new AggregateError([e3], 'many');
agg.stack = 'AggregateError: many';
console.log(insp(agg));
class MyError extends Error {}
const me = new MyError('mine');
me.stack = 'Error: mine';
console.log(insp(me));
const noStack = new Error('ns');
noStack.stack = undefined;
console.log(insp(noStack));
const named = new Error('nm');
named.name = 'CustomName';
named.stack = 'CustomName: nm';
console.log(insp(named));
const fake = Object.create(Error.prototype);
console.log(insp(fake) === insp(fake), typeof insp(fake));
console.log(insp([1, [2, [3, [4, [5]]]]]), insp({ a: [{ b: { c: {} } }] }));
const circ = { name: 'c', list: [] };
circ.list.push(circ, { back: circ });
console.log(insp(circ));
const a = {};
const b = { a };
a.b = b;
console.log(insp([a, b]));
console.log(insp(new Map([['self', null]]).set('m', 1)));
const m = new Map();
m.set('me', m);
console.log(insp(m));
console.log(insp(globalThis.undefined), insp(null), insp(-0), insp(0n), insp(Symbol.iterator));
console.log(insp([1.5, 'two', [3]], { compact: 3, breakLength: 10 }));
console.log(insp({ __proto__: { inherited: 1 }, own: 2 }));
console.log(insp(new (class Foo { constructor() { this.x = 1; } })()));
console.log(insp(Object.create({ constructor: { name: 'Fake' } })));
const href = new (class Loc { get href() { return 'https://x/'; } get protocol() { return 'https:'; } })();
console.log(insp(href));
console.log(insp([new ArrayBuffer(2)].length), insp(Object.assign(Object.create(Array.prototype), { 0: 1 })));
