// Each step (a delete, a define, a new prototype, a lock) at sites that are warm on the shape before
// it and on the shape after it, for objects with in-object fields and with out-of-line ones.
'use strict';
function show(o) {
  return Reflect.ownKeys(o).map(function (k) {
    var d = Reflect.getOwnPropertyDescriptor(o, k);
    return String(k) + (d.writable ? 'w' : '') + (d.enumerable ? 'e' : '') + (d.configurable ? 'c' : '') +
      ('value' in d ? '=' + String(d.value) : (d.get ? 'g' : '') + (d.set ? 's' : ''));
  }).join() + (Object.isExtensible(o) ? '' : ' locked') + (Object.isSealed(o) ? ' sealed' : '') + (Object.isFrozen(o) ? ' frozen' : '');
}
function list(o) { var s = ''; for (var k in o) s += k + ';'; return s; }
function small() { return { a: 1, b: 2, c: 3, d: 4, e: 5 }; }
function large() { var o = { a: 1 }; for (var i = 0; i < 9; i++) o['x' + i] = i; o.b = 2; o.c = 3; o.d = 4; o.e = 5; return o; }
var getB = { get: function () { return this.a * 10; }, set: function (v) { this.a = v; }, configurable: true, enumerable: true };
var steps = {
  none: function (o) {},
  'delete a': function (o) { delete o.a; },
  'delete b': function (o) { delete o.b; },
  'delete e': function (o) { delete o.e; },
  'delete b, add b': function (o) { delete o.b; o.b = 20; },
  'delete a, c': function (o) { delete o.a; delete o.c; },
  'b read-only': function (o) { Object.defineProperty(o, 'b', { writable: false }); },
  'b hidden': function (o) { Object.defineProperty(o, 'b', { enumerable: false }); },
  'b fixed': function (o) { Object.defineProperty(o, 'b', { configurable: false }); },
  'b accessor': function (o) { Object.defineProperty(o, 'b', getB); },
  'b text': function (o) { Object.defineProperty(o, 'b', { value: 'text', writable: false }); },
  'b accessor and back': function (o) { Object.defineProperty(o, 'b', getB); Object.defineProperty(o, 'b', { value: 0.5, writable: true }); },
  'prototype': function (o) { Object.setPrototypeOf(o, proto); },
  'prototype null': function (o) { Object.setPrototypeOf(o, null); },
  'prototype, delete b': function (o) { Object.setPrototypeOf(o, proto); delete o.b; },
  'preventExtensions': function (o) { Object.preventExtensions(o); },
  'seal': function (o) { Object.seal(o); },
  'freeze': function (o) { Object.freeze(o); },
  'delete a, freeze': function (o) { delete o.a; Object.freeze(o); },
  'accessor, freeze': function (o) { Object.defineProperty(o, 'b', getB); Object.freeze(o); },
  'preventExtensions, delete a, seal': function (o) { Object.preventExtensions(o); delete o.a; Object.seal(o); }
};
var proto = { b: 'proto b', z: 26, m: function () { return 'm' + this.c; } };
Object.keys(steps).forEach(function (name) {
  [small, large].forEach(function (make) {
    // Sites of this step only: warm on `make()` first, then on the changed objects.
    var sites = new Function('"use strict"; return {' +
      'getA: function (o) { return o.a; }, getB: function (o) { return o.b; }, getC: function (o) { return o.c; }, getE: function (o) { return o.e; }, getZ: function (o) { return o.z; },' +
      'hasB: function (o) { return "b" in o; }, setB: function (o, v) { o.b = v; }, setC: function (o, v) { o.c = v; }, add: function (o, v) { o.z = v; },' +
      'del: function (o) { return delete o.c; }, copy: function (o) { return { ...o }; }, rest: function (o) { var { c, ...r } = o; return r; }, call: function (o) { return o.m(); } }')();
    var log;
    function all(o) {
      log = [T(function () { return sites.getA(o); }), T(function () { return sites.getB(o); }), T(function () { return sites.getC(o); }), T(function () { return sites.getE(o); }), T(function () { return sites.getZ(o); }),
        T(function () { return sites.hasB(o); }), show(o), list(o), Object.keys(o).join(), JSON.stringify(o), show(sites.copy(o)), show(sites.rest(o)), T(function () { return sites.call(o); }).slice(0, 9),
        T(function () { sites.setB(o, 7); return o.b; }).slice(0, 9), T(function () { sites.setC(o, 8.5); return o.c; }).slice(0, 9), T(function () { sites.add(o, 9); return o.z; }).slice(0, 9), T(function () { return sites.del(o); }).slice(0, 9), show(o)].join(' | ');
      return log;
    }
    for (var i = 0; i < N; i++) all(make());
    var first, same = true;
    for (i = 0; i < N; i++) { var o = make(); steps[name](o); var l = all(o); if (first === undefined) first = l; else if (l !== first) same = false; }
    print(name + ' ' + make.name + ': ' + first + (same ? '' : ' NOT THE SAME'));
    for (i = 0; i < N; i++) all(make());
    print(log === all(make()));
  });
});
// Two ways to one shape, and values of each representation in a shape that others made.
function read(o) { return o.b + ':' + o.c; }
for (var i = 0; i < N; i++) read({ b: 1, c: 2 });
[1, 0.5, 'x', null, undefined, -0, 1e300].forEach(function (v) {
  var o = { a: 0, b: v, c: v }; delete o.a; var p = { b: 1, c: 2 }; p.b = v;
  print(read(o), read(p), read({ b: 1, c: 2 }), Object.is(o.b, v));
});
// Elements do not get into a locked object, by a store or a define, at a warm site.
function put(o, i, v) { o[i] = v; return o[i]; }
for (i = 0; i < N; i++) put({ q: 1 }, i % 5, i);
['preventExtensions', 'seal', 'freeze'].forEach(function (f) {
  var o = { q: 1 }, e = { q: 1, 3: 3 }; Object[f](o); Object[f](e);
  for (var i = 0; i < 3; i++) print(f, T(function () { return put(o, 3, 1); }).slice(0, 9), T(function () { return put(e, 3, 1); }).slice(0, 9), T(function () { return put(e, 4, 1); }).slice(0, 9), show(o), show(e));
  print(Reflect.defineProperty(o, 5, { value: 1 }), Reflect.set(o, 5, 1), Reflect.setPrototypeOf(o, {}), Reflect.setPrototypeOf(o, Object.prototype), 5 in o);
});
// Private names: not listed and not frozen.
class Base { constructor(o) { return o; } }
class Tag extends Base { #t = 1; static bump(o) { return ++o.#t; } static has(o) { return #t in o; } }
var tagged = { a: 1, b: 2 }; new Tag(tagged); Object.freeze(tagged);
for (i = 0; i < 3; i++) print(Tag.bump(tagged), Tag.has(tagged), show(tagged));
// Other kinds of objects: a lock, then a property, an element and a push that must not get in.
var kinds = [function () { return []; }, function () { return [1, 2]; }, function () { return (function () { return arguments; })(); }, function () { return (function () { 'use strict'; return arguments; })(1); }, function () { return new String('ab'); }, function () { return new Number(1); },
  function () { return new Map([[1, 2]]); }, function () { return /a/g; }, function () { return new Date(0); }, function () { return new Uint8Array(0); }, function () { return Object.create(null); }, function () { return function () {}.bind(null); }, function () { return Math.max.bind(1); }];
kinds.forEach(function (make, n) {
  ['preventExtensions', 'seal', 'freeze'].forEach(function (f) {
    for (var i = 0; i < N; i++) put(make(), 7, 1), put(make(), 'q', 1);
    var o = make(), r = T(function () { Object[f](o); return 'done'; }).slice(0, 9), was = Reflect.ownKeys(o).length;
    var end = [7, 'q', Symbol.iterator].map(function (k) { return T(function () { return put(o, k, 1); }).slice(0, 9) + Reflect.has(Object.getOwnPropertyDescriptors(o), k); });
    if (Array.isArray(o)) end.push(T(function () { return o.push(5); }).slice(0, 9));
    print(n, f, r, end.join(), Reflect.ownKeys(o).length - was, Object.isExtensible(o), Object.isSealed(o), Reflect.deleteProperty(o, 'length'));
    delete o.lastIndex; o = make(); o.p1 = 1; o.p2 = 2; o.p3 = 3; delete o.p1; Object.defineProperty(o, 'p2', { enumerable: false }); Object.setPrototypeOf(o, proto); print(o.z, o.p1, o.p2, o.p3, Object.keys(o).join());
  });
});
