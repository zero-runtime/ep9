// JSON.stringify on many objects of one shape, against node: where toJSON can be, keys and their
// escapes, shapes that change during a walk, getters, proxies, gaps, replacers, numbers.
// ep9_builtins/tests/json_stringify_fast.rs runs each case below ("// ==== name") alone, after
// the text above the first one, with the fast paths on and off and with and without GC stress.
// A name that ends with "[a b]" names the fast paths that its run must take (FASTDIFF rows).

// 4 values of one form: the second object of a shape can be read another way than the first.
function many(f) { return [f(0), f(1), f(2), f(3)]; }
// The text (with a gap: each line feed as "|"), or the name of the error.
function j(v, r, g) {
  try {
    var s = String(JSON.stringify(v, r, g));
    return g === undefined ? s : s.split('\n').join('|');
  } catch (e) { return e instanceof Error ? e.name : 'threw ' + String(e); }
}

// ==== toJSON on the object: a method, a value that is not callable, a getter [json-members json-key-text json-no-tojson]
print('== own toJSON');
(function () {
  print(j(many(function (i) { return { a: i, toJSON: function (k) { return k + '/' + this.a; } }; })));
  print(j(many(function (i) { return { a: i, toJSON: 5 }; })));
  print(j(many(function (i) { return { a: i, toJSON: undefined }; })));
  var n = 0;
  print(j(many(function (i) { return { a: i, get toJSON() { n++; return undefined; } }; })), n);
  print(j(many(function (i) { return { x: { toJSON: function (k) { return { k: k, i: i }; } } }; })));
  print(j({ toJSON: function () { return undefined; } }), j([{ toJSON: function () { return undefined; } }]), j({ a: 1, toJSON: function (k) { return [typeof k, k.length, arguments.length]; } }));
  var o = { a: 1, toJSON: function () { return this; } };
  print(j([o, o, o]));
  print(j(many(function (i) { var o = { a: i }; Object.defineProperty(o, 'toJSON', { value: function () { return 'hidden ' + i; }, enumerable: false }); return o; })));
})();

// ==== toJSON on a class prototype: there from the start, added and deleted between calls [json-members json-key-text json-no-tojson]
print('== toJSON on a class prototype');
(function () {
  class A { constructor(i) { this.i = i; } }
  class B extends A { constructor(i) { super(i); this.b = i; } }
  var v = many(function (i) { return i % 2 ? new B(i) : new A(i); });
  print(j(v), j(v));
  B.prototype.toJSON = function (k) { return 'B' + k; };
  print(j(v), j(v));
  A.prototype.toJSON = function (k) { return 'A' + k; };
  print(j(v), j(v));
  delete B.prototype.toJSON;
  print(j(v), j(v));
  delete A.prototype.toJSON;
  print(j(v), j(v));
  Object.setPrototypeOf(A.prototype, { toJSON: function () { return 'above'; } });
  print(j(v), j(v));
  Object.setPrototypeOf(A.prototype, null);
  print(j(v), j(v));
  A.prototype.toJSON = null;
  print(j(v), j(v));
  Object.defineProperty(A.prototype, 'toJSON', { get: function () { return function () { return this.i * 2; }; }, configurable: true });
  print(j(v), j(v));
})();

// ==== toJSON on Object.prototype and Array.prototype, with a getter that counts its reads [json-members json-key-text json-no-tojson]
print('== toJSON on Object.prototype and Array.prototype');
(function () {
  var v = { o: many(function (i) { return { a: i, b: [i] }; }), n: [1, 'x', null, true] };
  print(j(v));
  var reads = 0;
  Object.defineProperty(Object.prototype, 'toJSON', { get: function () { reads++; return undefined; }, configurable: true });
  print(j(v), reads);
  delete Object.prototype.toJSON;
  print(j(v), reads);
  Object.prototype.toJSON = function (k) { return Array.isArray(this) ? this.length : k; };
  print(j(v), j(5), j('s'), j([1, null]));
  delete Object.prototype.toJSON;
  Array.prototype.toJSON = function (k) { return 'array ' + k; };
  print(j(v), j([]), j({ a: {} }));
  delete Array.prototype.toJSON;
  Object.prototype.toJSON = 7;
  print(j(many(function (i) { return { a: i }; })));
  delete Object.prototype.toJSON;
  print(j(v));
})();

// ==== toJSON on the prototypes of primitives: not read for a primitive, read for a wrapper [json-members json-key-text json-no-tojson]
print('== toJSON on the prototypes of primitives');
(function () {
  var v = { n: many(function (i) { return { i: i, d: i / 4, s: 's' + i, b: true }; }), w: [new Number(1), new String('s'), new Boolean(false), Object(Symbol())] };
  [Number, String, Boolean, Symbol, BigInt].forEach(function (c) {
    c.prototype.toJSON = function (k) { return c.name + k + typeof this; };
    print(j(v), j(1), j('s'), j([1n]), j([Object(1n)]));
    delete c.prototype.toJSON;
  });
  BigInt.prototype.toJSON = function () { return String(this); };
  print(j({ a: 1n, b: [2n, { c: 3n }] }));
  delete BigInt.prototype.toJSON;
  print(j({ a: 1n }));
})();

// ==== toJSON that comes or goes during the walk [json-members json-key-text json-no-tojson]
print('== toJSON added during the walk');
(function () {
  function drop() { delete Object.prototype.toJSON; delete Array.prototype.toJSON; }
  var add = function () { Object.prototype.toJSON = function (k) { return 'O' + k; }; return 1; };
  print(j([{ a: 1 }, { a: 2 }, { a: 3 }, { get x() { return add(); } }, { a: 4 }, [5], 6])); drop();
  print(j({ a: { b: 1 }, b: { b: 2 }, c: { get x() { return add(); }, y: {} }, d: { b: 3 }, e: [] })); drop();
  print(j(many(function (i) { return { i: i, get g() { if (i === 2) add(); if (i === 3) drop(); return { i: i }; } }; }))); drop();
  print(j(many(function (i) { return { i: i, g: { toJSON: function () { if (i === 1) Array.prototype.toJSON = function () { return 'A'; }; return [i]; } }, h: [i] }; }))); drop();
  var v = many(function (i) { return { i: i }; });
  Object.defineProperty(v, 1, { get: function () { v[3].toJSON = function () { return 'own'; }; return { i: 'getter' }; } });
  print(j(v), j(v));
  function P(i) { this.i = i; }
  var w = many(function (i) { return new P(i); });
  Object.defineProperty(w[2], 'i', { get: function () { P.prototype.toJSON = function () { return 'P' + typeof this; }; return 2; }, enumerable: true });
  print(j(w), j(w));
  Object.defineProperty(P.prototype, 'toJSON', { get: function () { delete P.prototype.toJSON; return function () { return 'once'; }; }, configurable: true });
  print(j(w), j(w));
})();

// ==== chains: dictionary prototypes, long chains, null, exotic objects on the chain [json-members json-key-text json-no-tojson]
print('== chains');
(function () {
  function on(p) { return many(function (i) { var o = Object.create(p); o.i = i; return o; }); }
  var dict = { a: 1, b: 2, c: 3 };
  delete dict.a;
  var v = on(dict);
  print(j(v), j(v));
  dict.toJSON = function () { return 'dict'; };
  print(j(v));
  delete dict.toJSON;
  print(j(v), j(v));
  var p = null, i;
  for (i = 0; i < 70; i++) p = Object.create(p);
  v = on(p);
  print(j(v), j(v));
  for (; Object.getPrototypeOf(p); p = Object.getPrototypeOf(p));
  p.toJSON = function () { return 'deep'; };
  print(j(v));
  print(j(on(null)));
  var log = [];
  v = on(new Proxy({}, { get: function (t, k) { log.push(String(k)); return undefined; } }));
  print(j(v), log.join());
  (function () { print(j(on(arguments))); arguments.toJSON = function () { return 'arguments'; }; print(j(on(arguments))); })(1);
  print(j(on(new Uint8Array(2))), j(on([1, 2])), j(on(function () {})), j(on(new Map())), j(on(new Date(0))), j(on(new String('s'))));
  var frozen = Object.freeze({ z: 1 });
  print(j(on(frozen)), j(on(Object.freeze({ toJSON: function () { return 'frozen'; } }))));
})();

// ==== a prototype that changes again and again [json-members json-key-text json-no-tojson]
print('== a prototype that changes again and again');
(function () {
  function P(i) { this.i = i; }
  var v = many(function (i) { return new P(i); }), out = [];
  for (var r = 0; r < 12; r++) {
    P.prototype['p' + r] = r;
    if (r % 5 === 4) P.prototype.toJSON = function () { return 'r' + r; };
    out.push(j(v), j(v));
    delete P.prototype.toJSON;
  }
  print(out.join(' '));
})();

// ==== arrays: named properties, a subclass, another prototype, own toJSON, holes [json-members json-key-text json-no-tojson]
print('== arrays');
(function () {
  class L extends Array { toJSON() { return 'L' + this.length; } }
  class M extends Array {}
  var a = [1, 2]; a.x = 3;
  var b = [1]; b.toJSON = function () { return 'own'; };
  var c = [1, 2]; Object.setPrototypeOf(c, null);
  var d = [3]; Object.setPrototypeOf(d, { toJSON: function () { return 'proto'; } });
  print(j([a, b, c, d, L.of(1, 2), M.of(3), [, 1, undefined], new Array(3)]), j([a, b, c, d, L.of(1), M.of(3), [], [[]]]));
  var e = [1, { get x() { e.length = 2; return 1; } }, 2, 3]; print(j(e), j(e));
  var f = [1, { get x() { f.push(9); return 1; } }, 2]; print(j(f), j(f));
})();

// ==== keys that need an escape, lone surrogates, two-byte keys, the empty key, __proto__ [json-members json-key-text json-no-tojson]
print('== keys');
(function () {
  var names = ['', ' ', 'q"q', 'b\\s', '\b\f\n\r\t', '\u0000\u001f\u007f', '/', '\u00e9\u00ff', '\ud800', '\udc00\ud800', 'x\udbffy', '\u2028\u2029', '\ud83d\ude00', '\u4e2d\u6587', '__proto__', 'constructor',
    'k'.repeat(15), 'k'.repeat(16), 'k'.repeat(17), 'k'.repeat(300), '-1', '01', '4294967295', '1.5'];
  names.forEach(function (n) {
    var v = many(function (i) { var o = { a: i }; Object.defineProperty(o, n, { value: i, writable: true, enumerable: true, configurable: true }); o.z = -i; return o; });
    print(j(v));
  });
  print(j(many(function (i) { return { a: i, 'q"q': i, '\u4e2d': i, '': i }; }), null, 1));
  var all = many(function (i) { var o = {}; names.forEach(function (n, k) { Object.defineProperty(o, n, { value: i * k, writable: true, enumerable: true, configurable: true }); }); return o; });
  var s = JSON.stringify(all), back = JSON.parse(s);
  print(s.length, JSON.stringify(back) === s, Object.keys(back[3]).length);
  print(j(many(function (i) { return { first: '\u4e2d', a: i, '\u00e9': i, b: 'x' }; })));
  print(j(many(function (i) { return { a: i, b: i === 2 ? '\u2603' : 'x', c: i / 8 }; })));
})();

// ==== symbol keys, keys that are not enumerable, private names, accessors [json-members json-key-text json-no-tojson]
print('== keys that are not members');
(function () {
  var s = Symbol('s');
  print(j(many(function (i) { var o = { a: i }; o[s] = 1; Object.defineProperty(o, 'h', { value: 2, enumerable: false }); o.b = i; return o; })));
  class C { #p = 1; constructor(i) { this.x = i; this.y = this.#p; } get g() { return 1; } static s = 1; }
  print(j(many(function (i) { return new C(i); })));
  print(j(many(function (i) { return { u: undefined, a: i, f: function () {}, s: Symbol(), b: null }; })), j(many(function () { return { u: undefined }; })), j(many(function () { return {}; })));
  var n = 0;
  print(j(many(function (i) { return { a: 1, get b() { n++; return i; }, set c(v) {}, d: 2 }; })), n);
  var first = {}; Object.defineProperty(first, 'a', { value: 1, enumerable: false, configurable: true }); first.b = 2;
  print(j([first, first, first]));
})();

// ==== index keys and their order [json-members json-key-text json-no-tojson]
print('== index keys');
(function () {
  print(j(many(function (i) { var o = { b: i }; o[2] = 2; o[0] = 0; o.a = 1; return o; })));
  var v = many(function (i) { return { b: i, a: 1 }; });
  print(j(v)); v[2][1] = 'one'; v[3]['4294967294'] = 'max'; print(j(v), j(v));
})();

// ==== one shape, then one of its objects changes [json-members json-key-text json-no-tojson]
print('== objects that leave a shape');
(function () {
  function set() { return many(function (i) { return { a: i, b: i + 1, c: i + 2 }; }); }
  [
    function (o) { o.d = 'new'; }, function (o) { delete o.c; }, function (o) { delete o.c; o.e = 'other'; }, function (o) { delete o.c; o.c = 'back'; }, function (o) { delete o.a; }, function (o) { delete o.b; o.b = 'last'; },
    function (o) { Object.defineProperty(o, 'b', { enumerable: false }); }, function (o) { Object.defineProperty(o, 'b', { get: function () { return 'getter'; } }); }, function (o) { Object.defineProperty(o, 'b', { writable: false }); },
    function (o) { Object.freeze(o); }, function (o) { Object.seal(o); }, function (o) { Object.preventExtensions(o); }, function (o) { Object.setPrototypeOf(o, { b: 1, toJSON: function () { return 'moved'; } }); }, function (o) { Object.setPrototypeOf(o, null); },
    function (o) { o.b = 2.5; }, function (o) { o.b = 'text'; }, function (o) { o.b = undefined; }, function (o) { o.a = { b: [] }; }, function (o) { o[Symbol()] = 1; },
  ].forEach(function (f) { var v = set(); var x = j(v); f(v[2]); print(j(v), j(v), x === j(set())); });
})();

// ==== a getter or a toJSON that changes the object that is walked [json-members json-key-text json-no-tojson]
print('== changes during the walk');
(function () {
  [
    function (o) { o.c = 'changed'; }, function (o) { delete o.c; }, function (o) { delete o.d; }, function (o) { o.e = 'new'; }, function (o) { Object.defineProperty(o, 'c', { enumerable: false }); },
    function (o) { Object.defineProperty(o, 'c', { get: function () { return 'getter'; } }); }, function (o) { o.z = 1; delete o.z; o.d = 'd2'; }, function (o) { Object.freeze(o); }, function (o) { delete o.a; }, function (o) { Object.setPrototypeOf(o, { c: 'proto' }); delete o.c; },
    function (o) { o[0] = 'index'; }, function (o) { o.c = 1.5; }, function (o) { o.c = o.d = undefined; }, function (o) { JSON.stringify(many(function (i) { return { b: i, a: o.c }; })); }, function (o) { o.c = o; },
  ].forEach(function (f) {
    var v = many(function (i) { return { a: i, get b() { if (i !== 1) f(this); return i; }, c: 3, d: 4 }; });
    print(j(v), j(v));
    v = many(function (i) { var o = { a: i, b: { toJSON: function () { if (i !== 1) f(o); return i; } }, c: 3, d: 4 }; return o; });
    print(j(v), j(v));
  });
})();

// ==== a proxy as the value, as a member, as an element, and a proxy of an array [json-members json-key-text json-no-tojson]
print('== proxies');
(function () {
  var log = [];
  function trap(t) {
    return new Proxy(t, {
      get: function (t, k, r) { log.push('get ' + String(k)); return Reflect.get(t, k, r); },
      ownKeys: function (t) { log.push('ownKeys'); return Reflect.ownKeys(t); },
      getOwnPropertyDescriptor: function (t, k) { log.push('gopd ' + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); },
    });
  }
  print(j(trap({ a: 1, b: 2.5 })), log.join()); log = [];
  print(j(many(function (i) { return { i: i, p: i === 2 ? trap({ i: i }) : { i: i } }; })), log.join()); log = [];
  print(j([trap([1, { a: 1 }]), [1, { a: 1 }]]), log.join()); log = [];
  print(j(new Proxy(many(function (i) { return { i: i }; }), {})), j(new Proxy(function () {}, {})));
  var p = Proxy.revocable({}, {}); p.revoke(); print(j([{ a: 1 }, p.proxy]));
})();

// ==== indents: a number, a string, more than 10 units, two-byte, members that have no text [json-members json-key-text json-no-tojson json-number]
print('== gaps');
(function () {
  var v = many(function (i) { return i < 2 ? { u: undefined, a: i, 'q"q': { b: [i, {}] }, e: [], '\u00e9': null } : { a: i, b: i }; });
  v.push(v[0]);
  [0, 1, 2, 11, '', ' ', '\t', '123456789012', '\u4e2d', '\u00e9', new Number(2), new String('--'), true].forEach(function (g) { print(j(v, null, g)); });
  print(j(many(function () { return { u: undefined }; }), null, 2), j({}, null, 2), j([], null, 2), j(1, null, 2));
})();

// ==== replacers: a function (its this, its key and its value), a list of keys [json-members json-key-text json-no-tojson json-number]
print('== replacers');
(function () {
  var v = many(function (i) { return { a: i, b: i / 2, c: { a: 's' } }; });
  print(j(v, function (k, x) { return typeof x === 'number' ? x + 0.5 : x; }));
  var log = [];
  print(j({ a: [1] }, function (k, x) { log.push(typeof k, k, Array.isArray(this), Object.keys(this).join('/'), Object.getPrototypeOf(this) === Object.prototype); return x; }), log.join());
  print(j(v, ['c', 'a']), j(v, [0, 1, 'a']), j(v, []), j(v, ['a', 'a', new String('b')], 1));
  print(j(5, function (k, x) { return k === '' ? { q: 1, k: 2 } : x; }), j(5, function () {}), j({ a: 1 }, function (k, x) { return k === '' ? 7 : x; }));
  var r = 0; Object.defineProperty(Object.prototype, '', { get: function () { r++; return 'bad'; }, set: function () { r++; }, configurable: true });
  print(j({ a: 1 }), j(1), j({ a: 1 }, function (k, x) { return x; }), r); delete Object.prototype[''];
})();

// ==== integers at each power of 10 and at the int32 edges [json-members json-key-text json-no-tojson json-number]
print('== integers');
(function () {
  var v = [0, -0, 2147483647, 2147483648, 2147483646, -2147483648, -2147483649, -2147483647, 4294967295, 4294967296, 9007199254740991, 9007199254740992, -9007199254740991];
  for (var e = 1; e < 1e22; e *= 10) v.push(e - 1, e, e + 1, -e + 1, -e, -e - 1);
  print(j(v));
  print(j(v.map(function (x) { return { x: x, '\u4e2d': x }; })));
})();

// ==== doubles: the edges of each text form, the shortest digits, doubles that repeat [json-members json-key-text json-no-tojson json-number]
print('== doubles');
(function () {
  var v = [NaN, Infinity, -Infinity, 0.1, -0.1, 0.5, 1e21, 1e20, 123456789012345680000, 1.5e300, 1e-6, 1e-7, 1.5e-7, 0.000001234, 5e-324, 2.2250738585072014e-308, 1.7976931348623157e308, -1.7976931348623157e308, 900719925474099.25, -0.18521499633789062, 1 / 3, 2 / 3, 1e100, 4.35, 0.000012345678901234567, -0.0000012345678901234567, 123456.789];
  print(j(v), j(v));
  print(j(v.map(function (x) { return { x: x, '\u4e2d': x }; })));
  print(j(many(function (i) { return { id: i, price: 19.99, tax: 0.25 * i }; })));
})();

// ==== wrappers, BigInt, dates and other objects among plain ones [json-members json-key-text json-no-tojson json-number]
print('== other values');
(function () {
  var n = new Number(3); n.valueOf = function () { return 4.5; };
  var s = new String('a'); s.toString = function () { return 'b"'; };
  print(j(many(function (i) { return { n: n, s: s, b: new Boolean(i > 2), d: new Date(i * 1000), o: Object(Symbol()) }; })));
  print(j([new Error('m'), new Map([[1, 2]]), new Set([1]), /x/g, new Uint8Array([1, 2]), new ArrayBuffer(2), (function () { return arguments; })(7), Math, function () {}, Symbol(), undefined]));
  print(j(many(function (i) { return { i: i, b: i === 3 ? 1n : 1 }; })), j(Object(1n)), j(1n));
  print(j(many(function (i) { return { i: i, r: JSON.rawJSON('1e1000') }; })));
})();

// ==== cycles and throws after the shape is known [json-members json-key-text json-no-tojson]
print('== cycles and throws');
(function () {
  var v = many(function (i) { return { i: i, o: null }; });
  print(j(v)); v[3].o = v; print(j(v)); v[3].o = v[3]; print(j(v)); v[3].o = v[2]; print(j(v));
  print(j(many(function (i) { return { i: i, get g() { if (i === 2) throw 'g' + i; return i; } }; })));
  print(j(many(function (i) { return { i: i, g: { toJSON: function () { if (i === 3) throw new RangeError('t'); return i; } } }; })));
})();

// ==== a walk that starts another walk of the same shape [json-members json-key-text json-no-tojson]
print('== a walk in a walk');
(function () {
  var depth = 0;
  function make(i) { return { i: i, get in() { if (depth > 2) return depth; depth++; var s = JSON.stringify(many(make)); depth--; return s.length; }, z: i / 8 }; }
  print(j(many(make)));
  var v = many(function (i) { return { i: i, o: { i: i, o: { i: i } } }; }); print(j(v), j(v));
})();
