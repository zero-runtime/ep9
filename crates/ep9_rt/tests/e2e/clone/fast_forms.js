// stress-every: 12
// The fast forms of the arrays and objects of structuredClone, and each way out of them.
const log = console.log;
const show = (name, v) => { let c; try { c = structuredClone(v); } catch (e) { log(name, 'throws', e.name, e.message.slice(0, 80)); return; } log(name, c, Array.isArray(c) ? [c.length, Object.keys(c).join()] : Object.keys(c).join()); };
const n = (length, f = (i) => i) => Array.from({ length }, (_, i) => f(i));
// Dense arrays of each kind, shorter and longer than one step.
for (const length of [0, 1, 31, 32, 33, 64, 65, 100]) {
  for (const [name, f] of [['ints', (i) => i - 5], ['doubles', (i) => i / 2], ['texts', (i) => 't' + i], ['mixed', (i) => [i, 't', null, undefined, true, 1.5, -0, 10n, NaN][i % 9]], ['objects', (i) => ({ i })]]) {
    const a = n(length, f), c = structuredClone(a);
    log(name, length, c.length, a.every((v, i) => typeof v === 'object' && v ? c[i].i === i && c[i] !== v : Object.is(v, c[i])), Object.keys(c).length === length);
  }
}
const at = (a, i, v) => { a[i] = v; return a; };
show('double then int', at([1.5, 2.5], 0, 1));
show('only ints in a store of doubles', at(at([1.5, 2.5], 0, 1), 1, 2));
show('minus zero', [1, -0]);
show('hole first', [, 1, 2]);
show('hole in the middle', [1, , 3]);
show('hole last', [1, 2, ,]);
show('hole after 40', at(n(41), 45, 'x').slice(38));
show('hole in doubles', at([1.5, 2.5], 4, 3.5));
show('named', Object.assign([1, 2], { a: 1, b: [3] }));
show('named, no element', Object.assign([], { a: 1 }));
show('symbol key', Object.assign([1, 2], { [Symbol('s')]: 1 }));
show('hidden name', Object.defineProperty([1, 2], 'a', { value: 1 }));
show('accessor element', Object.defineProperty([1, 2, 3], 1, { get() { return this.length; }, enumerable: true, configurable: true }));
show('hidden element', Object.defineProperty([1, 2, 3], 1, { value: 5, enumerable: false }));
show('read-only element', Object.defineProperty([1, 2, 3], 1, { value: 5, writable: false }));
show('frozen', Object.freeze([1, 2, 3]));
show('sealed', Object.seal([1.5, 2, 3]));
show('not extensible', Object.preventExtensions(['a', 'b']));
show('a class of Array', new (class A extends Array {})(1, 2, 3));
show('with a prototype', Object.setPrototypeOf([1, 2], { 0: 'no', 5: 'no' }));
show('a function', [1, () => {}]);
show('a symbol', [1, Symbol('x')]);
{
  const a = [1, 2]; a.push(a, [a]);
  const c = structuredClone(a);
  log('cycle', c[2] === c, c[3][0] === c, c !== a);
}
// Code that runs in the middle.
const run = (f) => ({ get x() { f(); return 'ran'; } });
const change = (name, make, f) => { let a; a = make(run(() => f(a))); show(name, a); };
const five = (g) => [1, g, 3, 'four', 5];
change('shorter', five, (a) => { a.length = 3; });
change('empty', five, (a) => { a.length = 0; });
change('longer', five, (a) => { a.push(6, 7); });
change('other values', five, (a) => { a[0] = 'late'; a[2] = 'new'; a[4] = 5.5; });
change('all doubles now', (g) => [g, 1, 2], (a) => { a[0] = 1; a[1] = 1.5; });
change('a hole now', five, (a) => { delete a[3]; });
change('an accessor now', five, (a) => { Object.defineProperty(a, 3, { get() { return 'got'; }, enumerable: true, configurable: true }); });
change('frozen now', five, (a) => { Object.freeze(a); });
change('a name more', five, (a) => { a.name = 'more'; });
change('a prototype element', five, (a) => { delete a[2]; Object.setPrototypeOf(a, { __proto__: Array.prototype, 2: 'proto' }); });
// Objects.
show('order', { b: 1, a: 2, 1: 'one', 0: 'zero' });
show('hidden', Object.defineProperty({ a: 1, c: 3 }, 'b', { value: 2 }));
show('accessor', { a: 1, get b() { return 2; }, c: 3 });
show('symbols', { a: 1, [Symbol('s')]: 2 });
show('no prototype', { __proto__: null, a: 1 });
show('__proto__ as a key', JSON.parse('{"__proto__": 1, "a": 2}'));
for (const count of [15, 16, 17, 40]) { const o = Object.fromEntries(n(count, (i) => ['k' + i, i])); const c = structuredClone(o); log(count, Object.keys(c).join() === Object.keys(o).join(), Object.values(c).join() === Object.values(o).join()); }
const obj = (g) => ({ a: 1, g, b: 2, c: 'c', d: 4 });
change('object: deleted', obj, (o) => { delete o.b; });
change('object: other values', obj, (o) => { o.a = 'late'; o.b = 'new'; o.d = [1]; });
change('object: added', obj, (o) => { o.e = 5; });
change('object: hidden now', obj, (o) => { Object.defineProperty(o, 'c', { enumerable: false }); });
change('object: accessor now', obj, (o) => { Object.defineProperty(o, 'b', { get() { delete this.c; return 'got'; } }); });
change('object: a key moved', obj, (o) => { delete o.b; o.b = 'last'; });
change('object: a key moved, then a getter', obj, (o) => { delete o.b; o.b = 'last'; Object.defineProperty(o, 'c', { get() { this.d = 'late'; return 'got'; } }); });
show('objects between', { a: {}, b: 1, c: [], d: 2, e: { f: { g: {} }, h: 3 }, i: 4 });
{ const o = { a: 1, b: { get x() { o.c = { late: 1 }; return 1; } }, c: 2, d: { get y() { delete o.e; o.f = 5; return 2; } }, e: 3, f: 4 }; show('two getters', o); }
show('private elements', new (class { #a = 1; b = 2; #c() {} get d() { return this.#a; } e = { f: 3 }; })());
show('a dictionary', (() => { const o = Object.fromEntries(n(60, (i) => ['k' + i, i])); for (let i = 3; i < 60; i++) delete o['k' + i]; o.o = {}; return o; })());
show('keys', { '1a': 1, '01': 2, '-1': 3, 'a b': 4, constructor: 5, length: 6, '-': 7, 1.5: 8, '4294967295': 9 });
for (const length of [1, 127, 128, 300]) log('a key of', length, Object.keys(structuredClone({ ['k'.repeat(length)]: { x: 1 } }))[0].length);
show('hidden, shown later', (() => { const o = { g: run(() => Object.defineProperty(o, 'h', { enumerable: true })) }; Object.defineProperty(o, 'h', { value: 1, configurable: true }); return o; })());
show('texts', { '': '', 'é': 'é', '€': '€', '𝒳': '𝒳𝒳', long: 'x'.repeat(50) + 'é', lone: '\ud800' });
