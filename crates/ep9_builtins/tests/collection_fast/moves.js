// unshift, splice, pop, push and shift: each kind of store, each guard, and the state of the
// Array after a step that throws. `show` prints the holes, the length and the own keys.
function show(a) {
  var r = '';
  for (var i = 0; i < Math.min(a.length, 40); i++) r += (i ? ',' : '') + (i in a ? (Object.is(a[i], -0) ? '-0' : a[i] !== null && typeof a[i] === 'object' ? '{' + a[i].i + a[i].v + a[i].a + '}' : String(a[i])) : '_');
  return '[' + r + ']' + a.length + '/' + Object.getOwnPropertyNames(a).length;
}
function fill(n, f) { var a = []; for (var i = 0; i < n; i++) a.push(f(i)); return a; }
var makers = {
  ints: function (n) { return fill(n, function (i) { return i; }); },
  doubles: function (n) { return fill(n, function (i) { return i + 0.5; }); },
  objects: function (n) { return fill(n, function (i) { return { i: i }; }); },
  strings: function (n) { return fill(n, function (i) { return 's' + i; }); },
  mixed: function (n) { return fill(n, function (i) { return [i, i + 0.25, 'x' + i, null, undefined, NaN, -0][i % 7]; }); },
  holey: function (n) { var a = fill(n, function (i) { return i; }); if (n > 2) delete a[n - 2]; return a; },
  front: function (n) { var a = fill(n, function (i) { return i; }); if (n > 0) delete a[0]; return a; },
  trimmed: function (n) { var a = fill(n + 5, function (i) { return i; }); a.length = n; return a; }
};
var values = { int: 7, double: 1.5, string: 'v', object: { v: 1 }, undef: undefined, nan: NaN, minus: -0 };
for (var m in makers) for (var n of [0, 1, 2, 3, 4, 5, 9, 17]) {
  var line = [m + n];
  for (var v in values) {
    var a = makers[m](n); line.push(a.unshift(values[v]), show(a));
  }
  var a = makers[m](n); line.push(a.unshift(1, 'two', 3.5), show(a), a.unshift(), show(a));
  a = makers[m](n); line.push(show(a), String(a.pop()), show(a), String(a.pop()), show(a), a.push(1), a.push('p'), a.push(0.5), show(a));
  a = makers[m](n); line.push(String(a.shift()), show(a));
  print(line.join(' '));
}
for (var m in makers) for (var n of [0, 1, 5, 9]) for (var s of [0, 1, 4, -1]) for (var d of [0, 1, 3]) {
  var line = [m + n, s, d], a, r;
  for (var items of [[], ['a'], [0.5, 1], [1, 2, 3, 4, 5]]) {
    a = makers[m](n); r = a.splice.apply(a, [s, d].concat(items)); line.push(show(a) + '<' + show(r));
  }
  print(line.join(' '));
}
// growth by many small steps, and a move by less than one step of the block copy
var g = []; for (var i = 0; i < 200; i++) g.unshift(i); print(g.length, g[0], g[100], g[199], g.indexOf(150));
for (var i = 0; i < 150; i++) g.pop(); print(show(g)); for (var i = 0; i < 50; i++) g.shift(); print(show(g), g.pop(), g.shift(), show(g));
var o1 = { a: 1 }; g = [o1]; for (var i = 0; i < 100; i++) { g.unshift({ i: i }); g.splice(1, 0, i); } print(g.length, g[g.length - 1] === o1, g[0].i, g[1]);
// a frozen, sealed, non-extensible Array; a read-only length; a prototype; a proxy; an array-like
var W = {
  frozen: function (a) { return Object.freeze(a); }, sealed: function (a) { return Object.seal(a); },
  fixed: function (a) { return Object.preventExtensions(a); },
  readonly: function (a) { return Object.defineProperty(a, 'length', { writable: false }); },
  proto: function (a) { Object.create(a); return a; },
  accessor: function (a) { return Object.defineProperty(a, 1, { get: function () { return 'got'; }, configurable: true }); },
  constant: function (a) { return Object.defineProperty(a, 1, { value: 'c', writable: false, configurable: true }); },
  stuck: function (a) { return Object.defineProperty(a, 1, { value: 'k', configurable: false }); },
  named: function (a) { a.extra = 1; return a; },
  far: function (a) { a[100000] = 1; a.length = 3; return a; },
  sub: function (a) { class S extends Array {} return S.from(a); }
};
var ops = {
  unshift: function (a) { return a.unshift('n'); }, unshift2: function (a) { return a.unshift(1, 2); }, pop: function (a) { return a.pop(); },
  push: function (a) { return a.push('n'); }, shift: function (a) { return a.shift(); }, cut: function (a) { return a.splice(0, 1).join(); },
  put: function (a) { return a.splice(1, 0, 'n').join(); }, swap: function (a) { return a.splice(1, 1, 'n').join(); }
};
for (var w in W) for (var op in ops) for (var src of [[1, 2, 3], ['x'], []]) {
  var a = W[w](src.slice()); print(w, op, T(function () { return ops[op](a); }), show(a), a instanceof Array);
}
var log = [];
function tr(t) { return new Proxy(t, { get: function (t, k, r) { log.push('get ' + String(k)); return Reflect.get(t, k, r); }, set: function (t, k, v, r) { log.push('set ' + String(k)); return Reflect.set(t, k, v, r); }, has: function (t, k) { log.push('has ' + String(k)); return Reflect.has(t, k); }, deleteProperty: function (t, k) { log.push('del ' + String(k)); return Reflect.deleteProperty(t, k); } }); }
for (var op in ops) { log = []; var t = [1, 2, 3]; print(op, T(function () { return ops[op](tr(t)); }), show(t), log.join()); }
for (var op in ops) { var t = { length: 2, 0: 'a', 1: 'b', __proto__: Array.prototype }; print(op, T(function () { return ops[op](t); }), JSON.stringify(t)); }
for (var bad of [undefined, null, 1, 'str']) for (var op of ['unshift', 'pop', 'push', 'splice']) print(op, T(function () { return Array.prototype[op].call(bad, 1); }));
// an index setter, a read-only index and a value on the prototype chain
Object.defineProperty(Array.prototype, 3, { set: function (v) { log += 'setter ' + v; }, get: function () { return 'P'; }, configurable: true });
for (var op in ops) { log = ''; var a = [1, 2, 3]; print(op, T(function () { return ops[op](a); }), show(a), log); a = [1, 2, , ]; log = ''; print(op, T(function () { return ops[op](a); }), show(a), log); }
delete Array.prototype[3];
Object.defineProperty(Object.prototype, 2, { value: 'ro', writable: false, configurable: true });
for (var op in ops) { var a = [1, 2]; print(op, T(function () { return ops[op](a); }), show(a)); a = [1, 2, , ]; print(op, T(function () { return ops[op](a); }), show(a)); }
delete Object.prototype[2];
// a species constructor that changes the receiver, and one that gives the receiver
var a = [1, 2, 3, 4]; a.constructor = { [Symbol.species]: function (n) { a.length = 2; return []; } }; print(T(function () { return a.splice(0, 1, 'x', 'y'); }), show(a));
a = [1, 2, 3, 4]; a.constructor = { [Symbol.species]: function (n) { return a; } }; print(T(function () { return a.splice(1, 2, 'x').length; }), show(a));
a = [1, 2, 3, 4]; print(a.splice(1, { valueOf: function () { a.length = 1; return 2; } }, 'q').join(), show(a));
a = [1, 2, 3, 4]; print(a.splice(1, { valueOf: function () { a.push(9); return 2; } }, 'q').join(), show(a));
a = [1, 2, 3]; print(a.unshift(a) === 4, a[0] === a, a.splice(0, 1, a, a)[0] === a, a.length);
// slice and concat: runs with holes, and each property that the short paths read, changed
var hs = [[1, , 3, 4, 5, , , 8, 9], [, 1, 2], [1, 2, ,], [0.5, , 1, 2.5], ['a', , { i: 1 }, 'b'], [, , ,], [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]];
for (var h of hs) print(show(h.slice()), show(h.slice(1)), show(h.slice(2, -1)), show(h.concat(h)), show([0].concat(h, 7, [h.length])), show(h.map(function (x) { return x; })), show(h.filter(function () { return true; })), show(h.slice().splice(1, 4)));
function joins(tag) { for (var x of [[1, 2], [], { length: 1, 0: 'like' }, new Proxy([1], {}), Object.freeze([3]), 'str', Object.assign([5], { extra: 1 })]) print(tag, T(function () { return show([0].concat(x, x)); }), T(function () { return Array.prototype.concat.call(x, 1).length; })); }
var SP = Symbol.isConcatSpreadable; joins('plain');
for (var P of [Array.prototype, Object.prototype]) for (var v of [false, true, undefined, 0]) { P[SP] = v; joins(P === Object.prototype ? 'O ' + v : 'A ' + v); delete P[SP]; }
Object.defineProperty(Array.prototype, SP, { get: function () { return this.length > 1; }, configurable: true }); joins('getter'); delete Array.prototype[SP]; joins('back');
var no = [1, 2]; no[SP] = false; print([].concat(no, [3]).length, no.concat([3]).length); var bare = [1, 2]; Object.setPrototypeOf(bare, null); print([0].concat(bare).length);
function made(tag) { var a = [1, 2, 3], f = function (x) { return x; }, all = [a.slice(1), a.map(f), a.filter(f), a.concat(4), a.splice(0, 1)], text = tag; for (var i = 0; i < 5; i++) text += ' ' + (all[i].constructor === Array) + (all[i].tag || '') + all[i].length + JSON.stringify(all[i]); print(text); }
function Tagged(n) { this.tag = 'T' + arguments.length + n; this.length = 0; } var spec = Object.getOwnPropertyDescriptor(Array, Symbol.species);
made('plain'); Object.defineProperty(Array, Symbol.species, { value: Tagged, configurable: true }); made('species value'); Object.defineProperty(Array, Symbol.species, { get: function () { return Tagged; }, configurable: true }); made('species getter');
Object.defineProperty(Array, Symbol.species, spec); made('back'); Array.prototype.constructor = { [Symbol.species]: Tagged }; made('constructor'); Array.prototype.constructor = Array; made('back'); delete Array.prototype.constructor; made('none'); Object.defineProperty(Array.prototype, 'constructor', { value: Array, writable: true, configurable: true }); made('back');
