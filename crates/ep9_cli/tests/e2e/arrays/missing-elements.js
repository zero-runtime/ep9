// stress-every: 23
// Missing elements of an Array: the common case and each way out of it.
const show = (a) => a.length + ':' + Array.from(a, (x, i) => (i in a ? String(x) : '-')).join();
const load = (a, i) => a[i];
const store = (a, i, v) => { a[i] = v; return a; };
const tryStore = (a, i, v) => { 'use strict'; try { a[i] = v; return show(a); } catch (e) { return e.name + ': ' + e.message; } };
function rounds(tag) {
  const out = [tag];
  let holes = 0;
  for (let n = 0; n < 400; n++) {
    const a = new Array(12);
    for (let i = 0; i < 12; i += 2) store(a, i, n + i);
    for (let i = 0; i < 14; i++) if (load(a, i) === undefined) holes++;
    if (n % 200 === 0) out.push(show(a));
  }
  out.push(holes);
  for (const v of [1, 1.5, -0, NaN, 'x', { toString: () => 'obj' }, undefined, null, true, 5n]) {
    const ints = [1, 2, , 4], dbls = [1.5, , 2.5], vals = ['a', , {}.x];
    for (const a of [ints, dbls, vals, new Array(4), []]) { store(a, 1, v); store(a, 2, v); store(a, a.length, v); out.push(show(a), Object.is(load(a, 1), v)); }
  }
  const far = [1, 2]; store(far, 9, 3); out.push(show(far)); store(far, 5, 4); out.push(show(far));
  const sparse = []; store(sparse, 4000000, 'far'); store(sparse, 3, 'near'); out.push(sparse.length, load(sparse, 3), load(sparse, 4), load(sparse, 4000000));
  out.push(load([1, 2], -1), load([1, 2], 2 ** 31), load([1, 2], 4294967295), load([1, 2], 1.5), load([1, 2], '1'), load([1, 2], '7'));
  for (const a of [Object.freeze([1, , 3]), Object.seal([1, , 3]), Object.preventExtensions([1, , 3])])
    out.push(tryStore(a, 1, 9), tryStore(a, 3, 9), tryStore(a, 0, 9), load(a, 1));
  { const fixed = Object.defineProperty([1, , 3], 'length', { writable: false }); out.push(tryStore(fixed, 1, 9), tryStore(fixed, 3, 9).split(':')[0], show(fixed)); }
  class Row extends Array {}
  const r = new Row(5); store(r, 0, 1.5); store(r, 1, 2.5); store(r, 4, 7); out.push(show(r), load(r, 2), load(r, 9));
  const bare = Object.setPrototypeOf([1, , 3], null); store(bare, 1, 5); out.push(load(bare, 1), load(bare, 8));
  const seen = [];
  const p = Object.setPrototypeOf([1, , 3], new Proxy([], { get(t, k) { seen.push('get ' + String(k)); return 'proxy'; }, set(t, k, v) { seen.push('set ' + String(k)); return true; } }));
  out.push(load(p, 1)); store(p, 1, 5); out.push(load(p, 1), seen.join());
  const above = Object.setPrototypeOf([1, , 3], ['p0', 'p1', 'p2', 'p3']);
  out.push(load(above, 1), load(above, 3), load(above, 9)); store(above, 1, 'own'); out.push(load(above, 1));
  const view = Object.setPrototypeOf([1, , 3], new Uint8Array([7, 8, 9, 10])); out.push(load(view, 1), load(view, 3), load(view, 4));
  return out.join('\n');
}
print(rounds('plain'));
print(rounds('after a Proxy as a prototype'));
let log = '';
Object.defineProperty(Array.prototype, 1, { get() { log += 'get,'; return 'from above'; }, set(v) { log += 'set ' + String(v) + ','; }, configurable: true });
{ const a = [1, , 3]; print(load(a, 1), show(store(a, 1, 'v')), load(a, 1), load([], 1), load([], 2)); }
print(log);
delete Array.prototype[1];
print(rounds('after an index key of the prototype'));
Object.prototype[3] = 'object';
print(load([], 3), load(new Array(9), 3), load([], 4));
Object.defineProperty(Object.prototype, 3, { value: 'fixed', writable: false });
print(tryStore([1], 3, 5), tryStore([1], 2, 5));
delete Object.prototype[3];
print(load([], 3), tryStore([1], 3, 5));
