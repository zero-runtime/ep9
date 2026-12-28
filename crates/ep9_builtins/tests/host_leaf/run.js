// The one-run forms (`ep9_vm/src/abi/dense/run.rs`): a copy of a part of an Array, and a change of one in place. Each
// elements kind, each length around a step of the block copy, items that change the kind, and each guard.
function show(a) { var t = a.length + ':'; for (var i = 0; i < a.length && i < 40; i++) t += (i in a ? Object.is(a[i], -0) ? '-0' : typeof a[i] == 'object' ? 'o' : typeof a[i] == 'symbol' ? 'y' : String(a[i]) : '_') + ','; return t + Object.keys(a).length + (Object.getPrototypeOf(a) === Array.prototype) + (a.constructor === Array); }
function more(a) { a.push(1); a.push(1.5); a.push('m'); a[a.length + 2] = {}; return show(a); }
var o = {}, y = Symbol();
var kinds = { ints: (i) => i, doubles: (i) => i + 0.5, mixed: (i) => i % 2 ? i : -i / 2, texts: (i) => 't' + i, objects: () => o, all: (i) => [i, 1.5, 'x', null, undefined, y, -0, NaN][i % 8] };
function make(kind, n) { var a = []; for (var i = 0; i < n; i++) a.push(kinds[kind](i)); return a; }
var calls = {
  slice: (a) => a.slice(), part: (a) => a.slice(1, -1), end: (a) => a.slice(-3), none: (a) => a.slice(2, 2), past: (a) => a.slice(9, 99),
  spread: (a) => [...a], from: (a) => Array.from(a), with_: (a) => a.with(0, 7), withText: (a) => a.with(-1, 'w'), withDouble: (a) => a.with(0, 2.5), withLast: (a) => a.with(a.length - 1, undefined),
  spliced: (a) => a.toSpliced(1, 1), splicedIn: (a) => a.toSpliced(1, 0, 3, 4), splicedKind: (a) => a.toSpliced(0, 2, 'k', 0.5), reversed: (a) => a.toReversed(), concat: (a) => a.concat(a),
  splice: (a) => a.splice(1, 2), spliceIn: (a) => a.splice(1, 1, 8), spliceOne: (a) => a.splice(0, 1, 8, 9), spliceKind: (a) => a.splice(1, 1, 'k'), spliceDouble: (a) => a.splice(1, 1, 0.25), spliceEnd: (a) => a.splice(-1), spliceAll: (a) => a.splice(0), spliceNone: (a) => a.splice(1, 0),
  shift: (a) => [a.shift()], unshift: (a) => [a.unshift(5)], unshiftKind: (a) => [a.unshift('u')], unshiftDouble: (a) => [a.unshift(-0)], unshiftObject: (a) => [a.unshift(o)], reverse: (a) => a.reverse(),
};
function all(name, get) { for (var c in calls) for (var k = 0; k < R; k++) { var a = get(), r; try { r = calls[c](a); } catch (e) { r = [e.name + ' ' + e.message]; } if (k == 0 || k == R - 1) print(name, c, show(r), show(a), r === a, r === a ? '' : more(r)); if (k == R - 1 && Object.isExtensible(a)) try { print(more(a)); } catch (e) { print(e.name, e.message); } } }
// (R is 1 for the run with a collection at each allocation: a part of the lengths and of the kinds)
var few = R == 1;
for (var kind of few ? ['doubles', 'all'] : Object.keys(kinds)) for (var n of few ? [3] : [0, 1, 2, 3, 5, 17, 33]) all(kind + n, () => make(kind, n));
// Room at the end, and none.
for (var kind of few ? [] : ['ints', 'doubles', 'texts']) all(kind + ' room', () => { var a = make(kind, 9); a.pop(); a.pop(); return a; });
all('holes', () => [1, , 3, , 5]); if (!few) guards(); function guards() { all('double holes', () => [1.5, , 3.5, , 5.5]); all('text holes', () => ['a', , 'c', , 'e']); all('only holes', () => new Array(4)); all('shorter store', () => { var a = [1, 2]; a.length = 6; return a; });
all('named', () => { var a = [1, 2, 3]; a.name = 'n'; return a; }); all('own constructor', () => { var a = [1, 2, 3]; a.constructor = undefined; return a; });
all('sparse', () => { var a = [1, 2, 3]; a[3000000] = 4; a.length = 4; return a; });
all('frozen', () => Object.freeze([1, 2, 3])); all('sealed', () => Object.seal([1, 2, 3])); all('closed', () => Object.preventExtensions([1, 2, 3])); all('fixed length', () => Object.defineProperty([1, 2, 3], 'length', { writable: false })); all('accessor', () => Object.defineProperty([1, 2, 3], 1, { get: () => 'g', configurable: true })); }
class Sub extends Array { } all('subclass', () => Sub.of(1, 2, 3)); if (!few) { all('other prototype', () => Object.setPrototypeOf([1, 2, 3], { __proto__: Array.prototype })); all('no prototype', () => Object.setPrototypeOf([1, 2, 3], null)); }
var OtherArray = createRealm().Array; if (!few) all('other realm', () => OtherArray.of(1, 2, 3));
// An Array that is a prototype: a change of it is seen through the object below it.
var proto = [1, 2, 3], kid = Object.create(proto); for (var i = 0; i < R; i++) { proto.unshift(i); print(kid[0], kid.length); proto.splice(1, 1, 'p'); print(kid[1]); proto.shift(); print(kid[0], show(proto)); }
// An index key on a prototype: each way out, and back.
Array.prototype[1] = 'P'; all('index on the prototype', () => [1, , 3]); if (!few) all('index on the prototype, no hole', () => [1, 2, 3]); delete Array.prototype[1];
var set = ''; Object.defineProperty(Array.prototype, 3, { set(v) { set += v; }, get() { return 'G'; }, configurable: true }); all('setter past the end', () => { var a = [1, 2, 3, 4]; a.pop(); return a; }); delete Array.prototype[3]; print(set);
// A changed species, constructor and iterator.
var was = Object.getOwnPropertyDescriptor(Array, Symbol.species); Object.defineProperty(Array, Symbol.species, { get: () => Sub, configurable: true }); all('species', () => [1, 2, 3]); Object.defineProperty(Array, Symbol.species, was); if (!few) all('species back', () => [1, 2, 3]);
Array.prototype.constructor = Sub; if (!few) all('constructor', () => [1, 2, 3]); Array.prototype.constructor = Array;
var values = Array.prototype[Symbol.iterator]; Array.prototype[Symbol.iterator] = function* () { yield 'it'; }; all('iterator', () => [1, 2, 3]); Array.prototype[Symbol.iterator] = values;
var steps = Object.getPrototypeOf([][Symbol.iterator]()), next = steps.next; steps.next = function () { var r = next.call(this); return r.done ? r : { done: false, value: 'n' + r.value }; }; all('next', () => [1, 2, 3]); steps.next = next; if (!few) all('next back', () => [1, 2, 3]);
// The lists of own keys are copies: a change of one shows in no other.
function P() { this.a = 1; this.b = 2.5; this.c = 'c'; } for (var i = 0; i < 4 * R; i++) { var p = new P(), k = Object.keys(p), n = Object.getOwnPropertyNames(p), e = Object.entries(p), v = Object.values(p); print(k.join(), n.join(), e.join(';'), v.join()); k[0] = 'x'; k.push(1); n.length = 1; e[0][0] = 'y'; e[1].push(3); v[2] = null; }
// flat and flatMap: each kind into each kind, room and none, and the elements that stay closed.
var parts = { ints: [1, 2], doubles: [1.5, 2.5], texts: ['a', 'b'], holes: [1, , 3], none: [], deep: [[1], [2, [3]]], sparse: (() => { var a = [1]; a[2000000] = 2; a.length = 3; return a; })(), named: Object.assign([1, 2], { n: 1 }), sub: Sub.of(1, 2), typed: new Int8Array(2), frozen: Object.freeze([1, 2]) };
var names = few ? ['ints', 'texts', 'holes', 'none', 'deep'] : Object.keys(parts); for (var p1 of names) for (var p2 of names) { var out = []; for (var i = 0; i < R; i++) out.push(show([parts[p1], parts[p2], 5, parts[p1]].flat())); print(p1, p2, out[0], out[R - 1] === out[0], show([0, 1, 2, 3, 4, 5, 6, 7, 8].flatMap((x) => x % 2 ? parts[p1] : parts[p2])), show([parts[p1], parts[p2]].flat(2)), more([parts[p1], [parts[p2]]].flat(Infinity))); }
Array.prototype[1] = 'P'; print(show([[1, , 3], [4, 5]].flat())); delete Array.prototype[1]; print([[1, 2]].flat.call({ length: 2, 0: [1, 2], 1: [3] }).join()); var nested = [1]; for (var i = 0; i < 300; i++) nested = [nested, i]; print(nested.flat(300).length, nested.flat(299).length, nested.flat(Infinity).length);
