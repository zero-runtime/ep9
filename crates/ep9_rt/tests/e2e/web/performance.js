// The global performance (R40 W2-2): node's replaceable accessor (it stays an accessor after a
// write; the getter gives the written value for any receiver), now(), the tag and the
// receiver check of now.
const d0 = Object.getOwnPropertyDescriptor(globalThis, 'performance');
print('desc', 'get' in d0, 'value' in d0, d0.get.name, d0.set.name, d0.get.length, d0.set.length, d0.enumerable, d0.configurable);
print('keys', Object.keys(globalThis).includes('performance'));
const p = performance;
print('same', p === performance, d0.get.call({}) === p, d0.get.call(undefined) === p);
print('tag', Object.prototype.toString.call(p), Object.keys(p).length, Object.getOwnPropertyNames(p).length);
const nd = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(p), 'now');
print('now', typeof p.now, p.now.name, p.now.length, nd.writable, nd.enumerable, nd.configurable);
const t1 = performance.now();
let x = 0;
for (let i = 0; i < 1000; i++) x += i;
const t2 = p.now();
print('ordered', typeof t1, t1 >= 0, t2 >= t1, x);
for (const [what, recv] of [['plain', {}], ['inherits', Object.create(p)], ['undefined', undefined]]) {
  try {
    p.now.call(recv);
    print('receiver', what, 'no throw');
  } catch (e) {
    print('receiver', what, e.name, e.code, JSON.stringify(e.message));
  }
}
performance = 5;
const d1 = Object.getOwnPropertyDescriptor(globalThis, 'performance');
print('write', 'get' in d1, d1.get === d0.get, d1.set === d0.set, performance, d1.get.call({}));
d0.set.call({}, 7);
print('set with another receiver', performance);
globalThis.performance = undefined;
print('undefined kept', performance, 'performance' in globalThis);
delete globalThis.performance;
print('delete', typeof globalThis.performance, 'performance' in globalThis);
