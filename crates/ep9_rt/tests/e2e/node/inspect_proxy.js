// A proxy is shown as its target, and no trap runs; with showProxy (also in %o) as Proxy [ target, handler ].
for (const t of [[1, 2], new Map([[1, 2]]), new Set([1]), { a: 1 }, function f() {}, class A {}, new Date(0), /a/g, new Uint8Array(2), Promise.resolve(1), new Error('x').message, new (class Q { z = 1; })()]) { if (typeof t === 'string') continue; console.log(new Proxy(t, {})); console.log([new Proxy(t, {})]); }
const { proxy, revoke } = Proxy.revocable({}, {}); revoke(); console.log(proxy); console.log([proxy]); console.log(new Proxy({ a: 1 }, { get() { throw 1; }, ownKeys() { throw 2; }, getOwnPropertyDescriptor() { throw 3; }, getPrototypeOf() { throw 4; }, has() { throw 5; } })); console.log(new Proxy(new Proxy([1], {}), {}));
console.log('%o', Object('str')); console.log('%o', Object.assign(Object('ab'), { x: 1 })); console.log('%o', Object('')); console.log('%o', [Object('ab')]); console.log('%o', Object(1)); console.log('%O', Object('str'));
console.log(require('util').inspect(Object('str'), { showHidden: true })); console.log(require('util').inspect(Object.assign(Object('ab'), { x: 1, 5: 2 }), { showHidden: true }));
const { inspect } = require('util');
console.log('%o', new Proxy({ a: 1, b: { c: [1] } }, { get: null }));
console.log(inspect(new Proxy(function f() {}, {}), { showProxy: true }));
console.log(inspect([new Proxy({ a: new Proxy([1], {}) }, {})], { showProxy: true, depth: 1 }));
console.log(inspect({ a: { b: new Proxy({}, {}) } }, { showProxy: true, depth: 1 }));
const custom = { [inspect.custom](depth, options, f) { return [this === shown, f === inspect, Object.getPrototypeOf(options)]; } };
const shown = new Proxy(custom, {});
console.log(shown);
console.log('%s|%s|%s', new Proxy({}, {}), new Proxy({ toString() { return 'own'; } }, {}), new Proxy(class A {}, {}));
const seen = {}; seen.self = new Proxy(seen, {}); console.log(seen);
console.log(new Proxy(new (class Foo extends Map {})([[{ a: 1 }, new Proxy(new Set([1]), {})]]), {}));
