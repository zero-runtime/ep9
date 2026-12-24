// Loads with a key that is a string, a symbol or a character index: the hits of the stub cache (an
// own data property of a fast object) and each way out of them. 1 line per step, each load 3 times.
// `t1_shared.rs` of ep9_tier runs this program too.
let out = '';
const sym = Symbol('s');
function get(o, k) { return o[k]; }
function pick(o, k) { const { [k]: v } = o; return v; }
function show(v) {
    if (typeof v === 'function') return 'function';
    if (typeof v === 'object' && v !== null) return 'object';
    return typeof v + ' ' + (typeof v === 'symbol' ? '' : v);
}
function run(f, o, k) { try { return show(f(o, k)); } catch (e) { return 'throws ' + (typeof e === 'number' ? e : e.name); } }
function step(name, o, keys) {
    for (const k of keys) {
        const r = [];
        for (let i = 0; i < 3; i++) r.push(run(get, o, k), run(pick, o, k));
        out += name + ' ' + (typeof k === 'object' ? 'object' : typeof k === 'symbol' ? 'symbol' : typeof k + ' ' + k) + ': ' + r.join(' | ') + '\n';
    }
}
const cat = (a, b) => a + b;
const plain = { a: 1, b: 'two', c: 3.5, d: null, e: undefined, [sym]: 'sym' };
const names = ['a', 'b', 'c', 'd', 'e', 'zz', sym, cat('', 'a'), 'toString', '__proto__', 0, '0', 1.5, -1, true, null, undefined];
step('plain', plain, names);
step('a key with toString', plain, [{ toString() { return 'b'; } }, { toString() { throw 7; } }]);
const wide = {};
for (let i = 0; i < 30; i++) wide['f' + i] = i;
step('out of line', wide, ['f0', 'f1', 'f12', 'f29', 'f30']);
const table = {};
for (let i = 0; i < 200; i++) table['k' + i] = i;
delete table.k3;
step('a dictionary', table, ['k0', 'k3', 'k199']);
const child = Object.create(plain); child.own = 5;
step('inherited', child, ['a', 'own', 'zz']);
plain.a = 'new'; step('a new value', child, ['a']);
child.a = 'mine'; step('shadowed', child, ['a']);
delete child.a; step('deleted', child, ['a', 'own']);
let calls = 0;
const got = { x: 1, y: 2 };
step('before the getter', got, ['x', 'y']);
Object.defineProperty(got, 'x', { get() { calls++; return calls > 8 ? this.y : 'g'; }, configurable: true });
step('a getter', got, ['x', 'y']);
step('an inherited getter', Object.create(got), ['x', 'y']);
Object.defineProperty(got, 'x', { get() { throw 9; }, configurable: true });
step('a getter that throws', got, ['x', 'y']);
Object.defineProperty(got, 'x', { value: 'v', configurable: true });
step('a value again', got, ['x', 'y']);
const arr = [10, 20, 30]; arr.name = 'n';
step('an array', arr, ['length', 'name', '1', '3', 1, 3, '01', '-0', 'x']);
arr.length = 1; step('a shorter array', arr, ['length', '1']);
step('a function', function f(p, q) {}, ['length', 'name', 'prototype', 'x']);
step('arguments', (function () { return arguments; })(4, 5), ['length', '0', '1', '2', 'callee', 0]);
step('elements', { 0: 'zero', 7: 'seven', a: 1 }, ['0', '7', '00', 'a', 0, 7, 8]);
const word = cat('abcdefghijklmnop', 'qrstuvwxyz0123456789');
step('a string', 'abc', [0, 2, 3, -1, '0', '1', 'length', 'x', 1.5, 0.0]);
step('a rope', word, [0, 35, 36, 'length']);
// (The low byte of the second character is an `a`.)
step('two-byte', 'a\u1261\u00e9', [0, 1, 2, 3]);
step('a number', 5, ['a', 0, 'toString']);
step('null', null, ['a', 0, sym]);
step('undefined', undefined, ['a', 0, sym]);
// The object of a `with` (`ToObject`): an object is itself, a primitive value gets its wrapper.
function strictly() { 'use strict'; return typeof this === 'object' ? 'object' + (this === plain) : typeof this; }
String.prototype.whose = Number.prototype.whose = plain.whose = strictly;
function inWith(o) { with (o) { return whose(); } }
for (const o of [plain, 'abc', 5, child, null, undefined, { whose: 1 }]) {
    const r = [];
    for (let i = 0; i < 3; i++) r.push(run(inWith, o));
    out += 'with ' + r.join(' | ') + '\n';
}
const seen = [];
const px = new Proxy({ a: 1 }, { get(t, k) { seen.push(typeof k === 'symbol' ? 'symbol' : k); return k === 'bad' ? t.x.y : k; } });
step('a proxy', px, ['a', 'zz', '0', 'bad']);
out += 'traps ' + seen.join() + '\n';
class K { constructor(v) { this.a = v; this.b = v + 1; } }
const keys = ['a', 'b', 'a', 'c', sym, 'b'], many = [new K(1), new K(2), { b: 1, a: 2 }, { a: 3 }, plain, [7], 'str', child];
for (let i = 0; i < 48; i++) out += run(get, many[i % 8], keys[i % 6]) + ',';
print(out.trimEnd());
