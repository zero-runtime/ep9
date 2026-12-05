// console.log (lane L5 stage 3): node's format and a small inspect.
console.log('plain', 1, -0, 1n, true, null, undefined, Symbol('s'));
console.log({ a: 1, b: 'two', c: [1, 2, 3], d: { e: { f: { g: 1 } } } });
console.log([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27]);
console.log(['a', 'bb', 'ccc', 'dddd', 'eeeee', 'ffffff', 'ggggggg']);
console.log([[1, [2, [3, [4]]]]], [], {}, [,1,,,2]);
console.log({ 'a-b': 1, [Symbol('k')]: 2, _ok: 3, 'it\'s': "q'uote" });
console.log(Object.create(null), Object.assign(Object.create(null), { x: 1 }));
class Point {
  constructor() {
    this.x = 1;
    this.y = 2;
  }
}
class Empty {}
console.log(new Point(), new Empty(), [new Point()]);
console.log(function named() {}, () => {}, class A {}, class B extends Point {}, async function af() {});
console.log(new Map([['a', 1], ['b', { c: 2 }]]), new Set([1, 'x']), new Map(), new Set());
console.log({ get g() { return 1; }, set s(v) {}, get gs() { return 1; }, set gs(v) {} });
const circ = { name: 'c' };
circ.self = circ;
console.log(circ);
console.log('%s is %d years and %i, %f', 'Bob', 42.5, 42.9, '3.5', 'extra');
console.log('%j %O %%', { a: [1] }, { b: 2 }, 'rest');
console.log('%c styled', 'color: red', 'after');
console.log('%s', { a: { b: 1 } }, '%s');
console.log('no args %s %d');
console.log(Promise.resolve(5), new Promise(() => {}));
console.log(new Uint8Array([1, 2, 3]), [1.5, -2, 300, 4, 5, 6, 7, 8]);
console.log(new Date(0), /ab+c/gi);
console.log(['a\nb', 'tab\t', 'back\\'], 'top\nlevel');
console.log(Array.from({ length: 120 }, (_, i) => i).length, Array.from({ length: 101 }, () => 0));
console.info('info');
console.debug('debug');
console.error('to stderr');
console.warn('to stderr too');
console.dir({ dir: [1, 2] });
console.dir('dir string');
console.assert(true, 'not shown');
console.assert(false, 'shown on stderr');
print(console === require('console'), Object.getOwnPropertyDescriptor(globalThis, 'console').enumerable);
