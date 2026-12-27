// Functions and prototypes that change: the classes of TypeScript and Babel, statics, the site of a
// `new` while the function loses properties, methods that go away under a warm call.
// (node has `arguments` and `caller` on a sloppy function, this engine does not)
function names(f) { return Object.getOwnPropertyNames(f).filter(function (k) { return k !== 'arguments' && k !== 'caller'; }).join(); }
var extendStatics = Object.setPrototypeOf;
function __extends(d, b) {
  extendStatics(d, b); function Ctor() { this.constructor = d; }
  d.prototype = b === null ? Object.create(b) : (Ctor.prototype = b.prototype, new Ctor());
}
function Shape(x) { this.x = x; } Shape.kinds = 1; Shape.prototype.area = function () { return this.x; }; Shape.make = function (x) { return new this(x); };
var Square = (function (_super) {
  __extends(Square, _super);
  function Square(x) { var _this = _super.call(this, x) || this; _this.y = 2; return _this; }
  Square.prototype.area = function () { return _super.prototype.area.call(this) * this.x; };
  Object.defineProperty(Square.prototype, 'size', { get: function () { return this.x + this.y; }, enumerable: false, configurable: true });
  Square.sides = 4; return Square;
})(Shape);
function run(n) { var s = 0; for (var i = 0; i < n; i++) { var q = new Square(3); s = q.area() + q.size + Square.kinds + Square.sides + Square.make(5).area() + (q instanceof Shape ? 100 : 0); } return s; }
print(run(N), names(Square), Object.keys(new Square(1)).join());
Shape.kinds = 7; print(run(N)); delete Shape.kinds; print(run(N)); Shape.prototype.area = function () { return 10; }; print(run(N));

// Babel: _createClass makes the prototype read-only.
function _createClass(C, protos, statics) {
  protos.forEach(function (d) { d.configurable = true; if ('value' in d) d.writable = true; Object.defineProperty(C.prototype, d.key, d); });
  (statics || []).forEach(function (d) { d.configurable = true; if ('value' in d) d.writable = true; Object.defineProperty(C, d.key, d); });
  Object.defineProperty(C, 'prototype', { writable: false }); return C;
}
var Animal = (function () { function Animal(n) { this.n = n; } return _createClass(Animal, [{ key: 'name', get: function () { return 'an ' + this.n; } }, { key: 'say', value: function () { return this.name + '!'; } }], [{ key: 'count', value: 3 }]); })();
var Cat = (function (_A) {
  function Cat(n) { var t = _A.call(this, n) || this; t.lives = 9; return t; }
  Cat.prototype = Object.create(_A && _A.prototype, { constructor: { value: Cat, writable: true, configurable: true } }); Object.defineProperty(Cat, 'prototype', { writable: false }); Object.setPrototypeOf(Cat, _A);
  return _createClass(Cat, [{ key: 'say', value: function () { return _A.prototype.say.call(this) + this.lives; } }]);
})(Animal);
function babel(n) { var s; for (var i = 0; i < n; i++) { var c = new Cat('x'); s = c.say() + new Animal('y').say() + Cat.count + (c instanceof Animal); } return s; }
print(babel(N), T(function () { 'use strict'; Cat.prototype = {}; }).slice(0, 9)); Cat.prototype = 1; print(babel(N));
Object.freeze(Cat); Object.freeze(Cat.prototype); print(babel(N), Object.isFrozen(Cat.prototype), names(Cat));

// The site of a `new` keeps where the function has its `prototype`: a delete of an older property must
// not put another object there.
[['length'], ['name'], ['length', 'name'], ['after'], ['before'], ['before', 'after']].forEach(function (gone) {
  function F() { this.v = 1; }
  F.before = 1; F.prototype.m = function () { return 'old'; }; F.after = 2; F.old = F.prototype; F.older = F.prototype; F.oldest = F.prototype;
  function make() { return new F(); }
  for (var i = 0; i < N; i++) make();
  var out = [make().m()];
  gone.forEach(function (k) { delete F[k]; }); out.push(make().m());
  F.prototype = { m: function () { return 'new'; } };
  for (i = 0; i < 3; i++) out.push(make().m());
  Object.setPrototypeOf(F, Shape); out.push(make().m(), F.make === Shape.make);
  Object.freeze(F); for (i = 0; i < N; i++) make(); out.push(make().m(), Object.keys(F).join());
  print(gone.join('+') + ': ' + out.join());
});
// The same with a `prototype` that the first read makes: a freeze and a seal have it too.
[Object.freeze, Object.seal, Object.preventExtensions].forEach(function (lock) {
  function G() {} G.s = 1; lock(G); var d = Object.getOwnPropertyDescriptor(G, 'prototype');
  print(names(G), d.writable, d.configurable, Object.isFrozen(G), Object.isSealed(G), new G() instanceof G);
});

[Object.freeze, Object.seal, Object.preventExtensions].forEach(function (lock) {
  function H() {} class C { static s = 1; m() { return 'm'; } } lock(H); lock(C); lock(C.prototype); var h = Object.getOwnPropertyDescriptor(H, 'prototype');
  print(h.writable, h.configurable, names(H), new H() instanceof H, T(function () { 'use strict'; H.prototype = 1; return H.prototype; }).slice(0, 9), Object.isFrozen(C), Object.isFrozen(C.prototype), new C().m());
});

// A prototype that changes under warm calls and warm misses.
function P() {} P.prototype.a = function () { return 'a'; }; P.prototype.b = function () { return 'b'; }; P.prototype.c = 3; P.prototype.toString = function () { return 'P'; };
var under = Object.create(P.prototype), objs = [new P(), new P(), under]; objs[1].own = 1;
function use(o) { return (o.a ? o.a() : '-') + (o.b ? o.b() : '-') + o.c + o.gone + String(o); }
function warm() { var s; for (var i = 0; i < N; i++) for (var j = 0; j < 3; j++) s = use(objs[j]); return s; }
print(warm()); delete P.prototype.a; print(warm()); P.prototype.a = function () { return 'A'; }; print(warm());
Object.defineProperty(P.prototype, 'c', { get: function () { return 'getter'; } }); print(warm());
delete P.prototype.b; Object.defineProperty(P.prototype, 'a', { value: function () { return 'fixed'; }, writable: false }); print(warm()); objs[0].a = 1; print(typeof objs[0].a);
Object.prototype.gone = 'top'; print(warm()); delete Object.prototype.gone; print(warm());
Object.setPrototypeOf(P.prototype, { gone: 'middle', b: function () { return 'mb'; } }); print(warm());
Object.freeze(P.prototype); P.prototype.b = 1; print(warm(), T(function () { 'use strict'; P.prototype.n = 1; }).slice(0, 9)); objs[0].toString = 1; print(typeof objs[0].toString);
// A walk over the keys of a chain while its objects change.
function walk(o, f) { var s = ''; for (var k in o) { s += k + ';'; f(k, o); } return s; }
for (var i = 0; i < 3; i++) {
  var low = Object.create({ p1: 1, p2: 2, p3: 3 }); low.l1 = 1; low.l2 = 2; low.l3 = 3;
  print(walk(low, function (k, o) { if (k === 'l1') { delete o.l2; delete Object.getPrototypeOf(o).p1; } if (k === 'l3') Object.defineProperty(Object.getPrototypeOf(o), 'p3', { enumerable: false }); }), walk(low, function () {}));
}
// Constructors whose objects come with the constant fields of a class, and constructors with a known
// first shape: the function changes and stays fast, and so do its objects.
function look(o) { return Object.keys(o).join('') + ' ' + JSON.stringify(o) + (o.p ? T(function () { return o.p(); }).slice(0, 9) : '') + (o.up || '') + (Object.isFrozen(o) ? 'F' : '') + (Object.isExtensible(o) ? '' : 'N'); }
function alter(o, how) {
  if (how === 1) delete o.a; if (how === 2) Object.freeze(o); if (how === 3) Object.defineProperty(o, 'b', { value: 7, enumerable: false });
  if (how === 4) Object.setPrototypeOf(o, { up: 'up' }); if (how === 5) Object.preventExtensions(o);
}
[function () {}, function (C) { Object.freeze(C); }, function (C) { Object.defineProperty(C, 'name', { value: 'R' }); delete C.s1; C.s1 = 3; }, function (C) { Object.setPrototypeOf(C, Shape); },
  function (C) { Object.freeze(C.prototype); }, function (C) { delete C.prototype.q; }, function (C) { Object.setPrototypeOf(C.prototype, { up: 'new' }); }, function (C) { delete C.length; }].forEach(function (change, i) {
  class C { a = 1; b = 'x'; #p = null; static s1 = 1; static s2 = 2; constructor(how, v) { this.v = v; alter(this, how); } q() {} p() { return this.#p; } }
  class D extends C { c = 5; constructor(how, v) { super(how, v); this.w = this.a; } }
  function E(how, v) { this.a = 1; this.b = 'x'; this.v = v; alter(this, how); } E.s = 1; E.prototype.q = 0; E.prototype.p = function () { return 'E'; };
  class G extends E { constructor(how, v) { super(how, v); } }
  [C, D, E, G].forEach(function (K, j) {
    function make(how, v) { return new K(how, v); }
    function round() { var s = []; for (var n = 0; n < N; n++) for (var how = 0; how < 6; how++) { if (how && K === D && how !== 3 && how !== 4) continue; s[how] = look(make(how, how)); } return s.join('|'); }
    var out = [round()]; change(K); out.push(round() === out[0] ? 'same' : round(), look(Reflect.construct(K, [0, 9], C)), look(Reflect.construct(C, [0, 9], K)), names(K));
    change(K === D ? C : K === G ? E : K); out.push(round() === out[0] ? 'same' : round());
    print(i, j, out.join(' ## '));
  });
});
