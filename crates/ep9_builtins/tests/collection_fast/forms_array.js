// The Array methods as a program calls them (`o.slice(1)`), with 0 to 4 arguments: each kind of store, frozen
// and sealed Arrays, a subclass, a species, an Array of another realm, a proxy, an object with a length, and
// holes with an index key on the prototype.
// A long line ends in the hash of its rest.
function put() {
  var s = Array.prototype.join.call(arguments, ' '), h = 0;
  for (var i = 160; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(s.length > 180 ? s.slice(0, 160) + ' ..' + s.length + ':' + h : s);
}
function show(a, d) {
  if (a === null || typeof a !== 'object') return Object.is(a, -0) ? '-0' : typeof a === 'string' ? '"' + a + '"' : typeof a === 'function' ? 'fn' : String(a);
  if (d > 2) return '..';
  if (!Array.isArray(a)) return '{' + Reflect.ownKeys(a).map(function (k) { return String(k) + ':' + show(a[k], (d || 0) + 1); }) + '}';
  var r = '';
  for (var i = 0; i < a.length && i < 14; i++) r += (i ? ' ' : '') + (i in a ? (Object.hasOwn(a, i) ? '' : '^') + show(a[i], (d || 0) + 1) : '_');
  return '[' + r + ']' + a.length + (a.constructor === Array ? '' : 'c') + (a.length && Object.isFrozen(a) ? 'F' : Object.isSealed(a) ? 'S' : Object.isExtensible(a) ? '' : 'X');
}
function method(name, n) { return new Function('o', 'a', 'b', 'c', 'd', 'return o.' + name + '(' + ['a', 'b', 'c', 'd'].slice(0, n) + ')'); }
class Sub extends Array { }
var other = createRealm();
function withSpecies(a) { a.constructor = { [Symbol.species]: function (n) { this.length = n; } }; return a; }
var make = {
  none: function () { return []; }, one: function () { return [7]; }, int: function () { return [5, 3, 9, 1, 3]; },
  double: function () { return [0.5, NaN, -0, 1e21, 2.5]; }, any: function () { return ['b', null, undefined, 'a', 4]; },
  holes: function () { return [1, , 3, , 5]; }, doubleHoles: function () { return [0.5, , 1.5, , 2.5]; }, anyHoles: function () { return ['x', , 'y', , 'z']; },
  frozen: function () { return Object.freeze([1, 2, 3]); }, frozenOne: function () { return Object.freeze(['q']); }, sealed: function () { return Object.seal([1, 2, 3]); },
  fixed: function () { return Object.preventExtensions([1, 2, 3]); }, dict: function () { var a = [1, 2, 3]; a[5000] = 4; a.length = 4; return a; },
  sub: function () { return Sub.from([1, 2, 3]); }, species: function () { return withSpecies([1, 2, 3]); }, other: function () { return other.Array.of(1, 2, 3); },
  like: function () { return { length: 3, 0: 'a', 2: 'c' }; }, proxy: function () { return new Proxy([1, 2, 3], {}); },
  named: function () { var a = [1, 2, 3]; a.x = 1; return a; }, accessor: function () { var a = [1, 2, 3]; Object.defineProperty(a, 1, { get: function () { return 'g'; }, configurable: true }); return a; }
};
var args = [[], [0], [1], [-1], [2], [99], [-99], [1.5], ['1'], [NaN], [undefined], [0, 1], [1, 1], [1, 0], [0, 2, 'n'], [1, 1, 0.5], [1, 0, 'n', 'm'], [-1, 1, 7], [undefined, 1], [0, undefined, 3], [2, Infinity, 1, 2]];
var names = ['slice', 'splice', 'concat', 'shift', 'unshift', 'push', 'pop', 'with', 'toSpliced', 'toReversed', 'reverse', 'fill', 'copyWithin', 'indexOf', 'lastIndexOf', 'includes', 'at', 'join', 'flat', 'keys', 'entries', 'values', 'toSorted', 'sort'];
function all(tag) {
  for (var name of names) for (var p in make) {
    // (node takes a sort of one read-only element)
    if (name === 'sort' && p === 'frozenOne') continue;
    var line = [];
    for (var a of args) {
      if (/ort/.test(name) && a.length && a[0] !== undefined) continue;
      var f = method(name, a.length), o, r, n = 0;
      if (p === 'like' || p === 'proxy' && 0) f = new Function('o', 'a', 'b', 'c', 'd', 'return Array.prototype.' + name + '.call(o' + ',a,b,c,d'.slice(0, 2 * a.length) + ')');
      do { o = make[p](); r = T(function () { var r = f(o, a[0], a[1], a[2], a[3]); return r && typeof r.next === 'function' ? show([...r]) : show(r); }); } while (++n < 3);
      line.push(r + (/slice$|^at|Of$|^to|^with|incl|join|flat|keys|entr|values|concat/.test(name) ? '' : '~' + show(o)));
    }
    put(tag, name, p, line.join(' | '));
  }
}
all('plain');
Array.prototype[1] = 'P';
names = ['slice', 'splice', 'concat', 'shift', 'unshift', 'toSpliced', 'toReversed', 'with', 'indexOf', 'includes', 'reverse', 'flat'];
args = [[], [0], [1, 1], [0, 2, 'n']];
all('proto');
delete Array.prototype[1];
// The arguments run code that changes the Array.
for (var name of ['slice', 'splice', 'with', 'fill', 'toSpliced', 'at', 'indexOf', 'copyWithin', 'includes']) {
  var line = [];
  for (var act of [function (a) { a.length = 1; }, function (a) { a.push(0.5, 'p'); }, function (a) { Object.freeze(a); }, function (a) { a.constructor = Sub; }, function (a) { delete a[2]; }])
    for (var at of [0, 1]) {
      var a = [1, 2, 3, 4], v = { valueOf: function () { act(a); return 1; } }, f = method(name, 2);
      line.push(T(function () { return show(f(a, at ? 1 : v, at ? v : 2)); }) + '~' + show(a));
    }
  put('changes', name, line.join(' | '));
}
// Array.from and Array.of, and the ways out of a copy.
var from = method('from', 1), from2 = method('from', 2), of = method('of', 3);
for (var p in make) put('from', p, T(function () { return show(from(Array, make[p]())); }), T(function () { return show(from(Sub, make[p]())); }), T(function () { return show(from2(Array, make[p](), function (x, i) { return i; })); }), T(function () { return show(from2(Array, make[p](), 1)); }));
print('of', show(of(Array, 1, 2.5, 'x')), show(of(Sub, 1, 2, 3)), T(function () { return show(of(Object, 1, 2, 3)); }));
var values = Array.prototype[Symbol.iterator], step = Object.getPrototypeOf([][Symbol.iterator]()), next = step.next;
Array.prototype[Symbol.iterator] = function* () { yield 'own'; };
print('own values', show(from(Array, [1, 2])), show([...[1, 2]]), show([0].concat([1, 2])));
Array.prototype[Symbol.iterator] = values;
step.next = function () { var r = next.call(this); if (!r.done) r.value = [r.value]; return r; };
print('own next', show(from(Array, [1, 2])), show([...[1, 2]]));
step.next = next;
print('again', show(from(Array, [1, 2])), show([...[1, 2]]));
Array.prototype.concat[Symbol.isConcatSpreadable] = 1; [].concat([1]);
var flat = [1, 2]; flat[Symbol.isConcatSpreadable] = false;
print('spreadable', show([0].concat(flat)), show([0].concat({ length: 2, 0: 'a', [Symbol.isConcatSpreadable]: true })));
// A sort of texts whose first units are equal, with units of zero, two-byte units and undefined.
var texts = ['b', 'a\0', 'a', '', '\0', 'abcdefgh', 'abcdefghi', 'abcdefg', 'abcdefgh\0', '\u0416', '\uD83D\uDE00', '\uFFFF', 'abcdefg\u0416', undefined, 'Z', '10', '9', 'abcdefghz', 'abcdefgha'], many = [];
for (var i = 0; i < 120; i++) many.push(texts[(i * 7) % texts.length], 'k' + (i * 7919) % 1000);
print('texts', texts.slice().sort().map(escape), many.sort().map(function (x) { return escape(x); }).join());
print('numbers', [10, 9, 1, -1, -10, 1e21, 0.5, 100, 2, '10', true, null, undefined].sort().join());
// Moves of 14 to 70 elements up and down by 1 to 9 places, against a copy by hand.
var kinds = { int: function (i) { return i * 3; }, double: function (i) { return i + 0.25; }, text: function (i) { return 't' + i; }, holes: function (i) { return i; } };
for (var kind in kinds) {
  var wrong = 0, moved = 0;
  for (var n of [14, 15, 16, 17, 23, 24, 25, 32, 33, 70]) for (var by of [1, 2, 7, 8, 9]) for (var from of [0, 1, 5]) {
    var a = [], put9 = [];
    for (var i = 0; i < n; i++) if (kind !== 'holes' || i % 5 !== 3) a[i] = kinds[kind](i);
    a.length = n;
    for (var i = 0; i < by; i++) put9.push(kinds[kind](100 + i));
    var plain = function (at, out, more) {
      var r = [];
      for (var i = 0; i < n; i++) { if (i === at) for (var m of more) r.push(m); if (i < at || i >= at + out) { if (i in a) r[r.length] = a[i]; else r.length++; } }
      return r;
    };
    var same = function (x, y) { moved++; for (var i = 0; i < y.length; i++) if (!Object.is(x[i], y[i]) || (i in x) !== (i in y)) { wrong++; return; } if (x.length !== y.length) wrong++; };
    var b = a.slice(); b.splice(from, by); same(b, plain(from, by, []));
    b = a.slice(); b.splice(from, 0, ...put9); same(b, plain(from, 0, put9));
    b = a.slice(); b.splice(from, 1, ...put9); same(b, plain(from, 1, put9));
    b = a.slice(); b.unshift(...put9); same(b, plain(0, 0, put9));
    b = a.slice(); b.shift(); same(b, plain(0, 1, []));
    var up = a.slice(), down = a.slice(), c = a.slice(), d = a.slice();
    for (var i = n - 1; i >= from + by; i--) if (i - by in a) c[i] = a[i - by]; else delete c[i];
    for (var i = from; i < n - by; i++) if (i + by in a) d[i] = a[i + by]; else delete d[i];
    up.copyWithin(from + by, from); same(up, c);
    down.copyWithin(from, from + by); same(down, d);
  }
  print('moves of', kind, moved, wrong);
}
// The arguments object as the receiver of `slice`: as the call made it, with another length, with a deleted index.
function part(how, from, to) { how(arguments); return Array.prototype.slice.call(arguments, from, to); }
var hows = { plain: function () { }, first: function (a) { a[0] = 'new'; }, long: function (a) { a.length = 9007199254740991; }, big: function (a) { a.length = 4294967299; }, short: function (a) { a.length = 1; }, text: function (a) { a.length = '2'; }, hole: function (a) { delete a[1]; }, ctor: function (a) { a.constructor = { [Symbol.species]: function () { throw new Error('two'); } }; } };
for (var how in hows) print('arguments', how, [[0, 3], [1, undefined], [-2, undefined], [2, 1], [4294967290, 4294967299], [4294967295, 4294967298], [9007199254740985, 9007199254740990]].map(function (r) {
  if (r[1] === undefined && (how === 'long' || how === 'big') && r[0] === 1) return '-';
  return T(function () { var a = part(hows[how], r[0], r[1]); return Array.isArray(a) + ':' + a.length + ':' + a.map(function (x) { return typeof x === 'function' ? 'fn' : x; }).join(); });
}).join(' '));
