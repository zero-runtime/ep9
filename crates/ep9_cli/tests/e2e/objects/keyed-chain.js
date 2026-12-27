// stress-every: 7
// Loads with a key that is a string and names a property of a prototype, or one that no object of the
// chain has. Their case in the stub cache comes after some loads, so each step has many of them, then a
// change of the chain, then many again. `t1_shared.rs` of ep9_tier runs this program too.
let out = '';
const sym = Symbol('s');
function get(o, k) { return o[k]; }
function show(v) {
    if (typeof v === 'function') return 'function';
    if (typeof v === 'object' && v !== null) return 'object';
    return typeof v + ' ' + v;
}
function run(o, k) { try { return show(get(o, k)); } catch (e) { return 'throws ' + (typeof e === 'number' ? e : e.name); } }
const table = {};
for (let i = 0; i < 200; i++) table['k' + i] = i;
delete table.k3;
function lots(o, k) {
    const first = run(o, k);
    let other = 0;
    for (let i = 0; i < 150; i++) if (run(o, k) !== first) other++;
    return first + (other ? ' then another ' + other : '');
}
function chain(name, o, keys) { out += name + ': ' + keys.map(k => (typeof k === 'symbol' ? 'symbol' : k) + ' ' + lots(o, k)).join(' | ') + '\n'; }
class Base { constructor() { this.own = 1; } base() { return 1; } both() { return 2; } }
class Mid extends Base { both() { return 3; } get got() { return this.own; } }
class Leaf extends Mid { leaf() { return 4; } }
const leaf = new Leaf(), leaf2 = new Leaf();
const all = ['own', 'base', 'both', 'got', 'leaf', 'none', 'toString', 'constructor', '0', 'length', sym];
chain('a class', leaf, all);
Base.prototype.base = 'a new value'; chain('a method changes', leaf, ['base']);
Base.prototype.none = 5; chain('a name comes', leaf, ['none', 'nope']);
delete Base.prototype.none; chain('a name goes', leaf, ['none', 'base']);
Leaf.prototype.base = 6; chain('a name is hidden', leaf, ['base']);
leaf.base = 7; chain('an own name hides it', leaf, ['base']); chain('not on the other', leaf2, ['base']);
delete leaf.base; chain('the own name goes', leaf, ['base', 'own', 'none']);
Object.defineProperty(Leaf.prototype, 'base', { get() { return 'got ' + this.own; }, configurable: true }); chain('a getter', leaf2, ['base']);
Object.defineProperty(Leaf.prototype, 'base', { get() { throw 8; }, configurable: true }); chain('a getter that throws', leaf2, ['base']);
delete Leaf.prototype.base; chain('the getter goes', leaf2, ['base']);
Object.setPrototypeOf(Mid.prototype, { base: 9 }); chain('another prototype', leaf2, ['base', 'both', 'none', 'toString']);
Object.prototype.none = 10; chain('Object.prototype', leaf2, ['none']); chain('Object.prototype, a literal', { a: 1 }, ['none', 'nope']);
delete Object.prototype.none; chain('and gone', leaf2, ['none']);
Object.setPrototypeOf(leaf2, null); chain('no prototype', leaf2, ['own', 'base', 'none', 'toString']);
const bare = Object.create(null); bare.a = 1; chain('a bare object', bare, ['a', 'none', '__proto__']);
bare.none = 2; chain('and its new name', bare, ['none']);
const tableChild = Object.create(table); tableChild.a = 1; chain('a dictionary above', tableChild, ['k0', 'k3', 'none']);
delete table.k0; chain('and less in it', tableChild, ['k0', 'k199']);
chain('a table', table, ['none', 'k199', 'toString']);
Object.defineProperty(table, 'got', { get() { return this.k1 + 1; }, configurable: true }); chain('its getter', table, ['got', 'k1']);
Object.defineProperty(table, 'got', { get() { throw 11; } }); chain('its getter throws', table, ['got']); chain('and below', tableChild, ['got']);
const map = Object.create(null); for (let i = 0; i < 40; i++) map['m' + i] = i; delete map.m5; for (let i = 6; i < 40; i++) delete map['m' + i]; chain('a map', map, ['m4', 'm5', 'none', 'toString']);
map.m5 = 12; chain('and its new name', map, ['m5', 'none']);
const slow = [1, 2]; for (let i = 0; i < 40; i++) slow['x' + i] = i; delete slow.x1; for (let i = 3; i < 40; i++) delete slow['x' + i]; chain('an array with a dictionary', slow, ['length', '1', '5', 'x1', 'x2', 'push', 'none']);
slow.push(3); chain('and longer', slow, ['length', '2']);
const list = [1, 2]; chain('an array above', Object.create(list), ['length', '0', '5', 'push', 'none']);
chain('an array', list, ['length', '0', '5', 'push', 'none']); list[2] = 3; chain('a longer array', list, ['length', '2']);
chain('a function', function (a, b) {}, ['prototype', 'length', 'name', 'call', 'none']);
// (The isolate of `t1_shared.rs` has no builtins.)
if (typeof Uint8Array === 'function') {
    const wrapped = (function () { return this; }).call('abc');
    chain('a wrapper', wrapped, ['length', '1', '5', 'none', 'slice']);
    chain('a wrapper above', Object.create(wrapped), ['length', '1', '5', 'none']);
    chain('a typed array', new Uint8Array(2), ['length', '0', '5', '-0', '1.5', 'none', 'fill']);
    chain('a typed array above', Object.create(new Uint8Array(2)), ['length', '0', '5', '-0', '1.5', 'none']);
}
chain('arguments above', Object.create((function () { return arguments; })(4)), ['0', 'length', 'none']);
chain('a proxy above', Object.create(new Proxy({}, { get(t, k) { return k; } })), ['a', 'none']);
const frozen = Object.create({ up: 1 }); frozen.a = 2; Object.freeze(frozen); chain('frozen', frozen, ['a', 'up', 'none']);
const shapes = []; for (let i = 0; i < 40; i++) { const o = new Mid(); o['s' + i] = i; shapes.push(o); }
let sum = 0;
for (let r = 0; r < 30; r++) for (const o of shapes) for (const k of ['both', 'own', 'none', 's7', 'constructor']) { const v = get(o, k); sum += typeof v === 'number' ? v : typeof v === 'function' ? 100 : 1; }
out += 'many shapes ' + sum + '\n';
print(out.trimEnd());
