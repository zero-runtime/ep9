// The invariants of the get, set and has traps for each kind of target property. `any` answers
// what no target has.
function use(t, k) {
  var p = new Proxy(t, { get: () => 'any', set: () => true, has: () => false }), r;
  for (var i = 0; i < N; i++) r = [T(() => p[k]), T(() => { 'use strict'; p[k] = 'any'; return 'set'; }), T(() => k in p)];
  return r.join(' | ');
}
function prop(d) { return Object.defineProperty({}, 'a', d); }
var s = Symbol('s');
print(use({}, 'a')); print(use({ a: 1 }, 'a'));
print(use(prop({ value: 1, writable: true }), 'a'));
print(use(prop({ value: 1 }), 'a'));
print(use(prop({ value: 'any' }), 'a'));
print(use(prop({ value: 1, configurable: true }), 'a'));
print(use(prop({ get() { return 1; } }), 'a'));
print(use(prop({ set(v) {} }), 'a'));
print(use(prop({ get: undefined, configurable: true }), 'a'));
print(use(Object.preventExtensions({ a: 1 }), 'a')); print(use(Object.preventExtensions({}), 'a'));
print(use(Object.freeze({ a: 1, [s]: 1 }), 'a')); print(use(Object.freeze({ [s]: 1 }), s));
print(use(Object.create(Object.freeze({ a: 1 })), 'a'));
print(use([1, 2], '0')); print(use([1, 2], '2')); print(use([1, 2], 'length'));
print(use(Object.freeze([1, 2]), '0')); print(use(Object.freeze([1, 2]), '2')); print(use(Object.freeze([1, 2]), 'length'));
print(use(Object.seal([1, 2]), '1')); var sparse = [1]; sparse[1e6] = 2; Object.defineProperty(sparse, '5', { value: 5 }); print(use(sparse, '5'), use(sparse, '6'));
print(use(new String('ab'), '0')); print(use(new String('ab'), 'length')); print(use(new String('ab'), '2'));
print(use(function () {}, 'prototype')); print(use(() => 1, 'prototype')); print(use(function () {}, 'length'));
print(use((function () { return arguments; })(1), '0')); print(use(new Uint8Array(2), '0')); print(use(new Uint8Array(2), '2')); print(use(new Uint8Array(2), '-0'));
print(use(new Proxy(Object.freeze({ a: 1 }), {}), 'a')); print(use(Object.defineProperty({}, '3', { value: 3 }), '3')); print(use({ 3: 3 }, '3')); print(use({ 3: 3 }, '4'));
// A trap that changes the target: the check reads the target after the trap.
var late = { a: 1 }; print(T(() => new Proxy(late, { get(t) { Object.freeze(t); return 2; } }).a));
var gone = prop({ value: 1, configurable: true }); print(T(() => new Proxy(gone, { get(t) { delete t.a; return 2; } }).a));
