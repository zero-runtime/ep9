// The typed arrays and DataView as a program uses them: each element type, views with an offset, of a resizable,
// a detached and a shared buffer, a subclass, a species, and arguments that run code.
function put() {
  var s = Array.prototype.join.call(arguments, ' '), h = 0;
  for (var i = 160; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  print(s.length > 180 ? s.slice(0, 160) + ' ..' + s.length + ':' + h : s);
}
function show(a) { return ArrayBuffer.isView(a) && !(a instanceof DataView) ? a.constructor.name + '(' + T(function () { return Array.prototype.map.call(a, function (x) { return Object.is(x, -0) ? '-0' : String(x); }).join(); }) + ')' + a.length + '@' + a.byteOffset + '/' + a.buffer.byteLength : Array.isArray(a) ? '[' + a.map(show) + ']' : typeof a === 'bigint' ? a + 'n' : Object.is(a, -0) ? '-0' : String(a); }
function method(name, n) { return new Function('o', 'a', 'b', 'c', 'return o.' + name + '(' + ['a', 'b', 'c'].slice(0, n) + ')'); }
var types = [Uint8Array, Int8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array];
var big = function (C) { return /Big/.test(C.name); }, data = function (C) { return big(C) ? [1n, 2n, 200n, -1n, 5n, 6n] : [1, 2, 200, -1, 5.5, 6]; };
function buffer(C, how) { var n = C.BYTES_PER_ELEMENT, b = how === 'shared' ? new SharedArrayBuffer(8 * n) : how === 'resizable' ? new ArrayBuffer(8 * n, { maxByteLength: 16 * n }) : new ArrayBuffer(8 * n); new C(b).set(data(C), 1); return b; }
var views = {
  own: function (C) { return new C(data(C)); }, zero: function (C) { return new C(0); }, whole: function (C) { return new C(buffer(C)); }, part: function (C) { return new C(buffer(C), C.BYTES_PER_ELEMENT, 5); }, tail: function (C) { return new C(buffer(C), 2 * C.BYTES_PER_ELEMENT); },
  shared: function (C) { return new C(buffer(C, 'shared')); }, tracking: function (C) { return new C(buffer(C, 'resizable'), C.BYTES_PER_ELEMENT); }, shrunk: function (C) { var a = new C(buffer(C, 'resizable'), C.BYTES_PER_ELEMENT, 6); a.buffer.resize(C.BYTES_PER_ELEMENT); return a; }, detached: function (C) { var a = new C(buffer(C)); a.buffer.transfer(); return a; },
  sub: function (C) { return new (class S extends C { })(data(C)); }, species: function (C) { var a = new C(data(C)); a.constructor = { [Symbol.species]: big(C) ? BigInt64Array : Uint8Array }; return a; }
};
var one = [[], [0], [1], [-2], [99], [1.5], [undefined]], two = one.concat([[1, 3], [3, 1], [-3, -1], [0, undefined]]);
var calls = { slice: two, subarray: two, fill: [['w'], ['w', 9], ['v'], ['v', 1], ['v', 1, 3], ['v', -2], ['x']], indexOf: [['w'], ['v'], ['v', 3], ['v', -1], ['x'], []], lastIndexOf: [['v'], ['v', 1], ['x']], includes: [['w'], ['v'], ['v', 3], [undefined], []], set: [['list'], ['list', 1], ['list', 9], ['view'], ['self', 1], ['other'], [5], ['like']], copyWithin: [[0, 1], [1, 0], [2, 0, 3], [-2, 1], [0]], at: one, reverse: [[]], toReversed: [[]], sort: [[]], toSorted: [[]], with: [[0, 'w'], [0, 'v'], [-1, 'v'], [9, 'v'], [1]], join: [[], ['-']], keys: [[]], entries: [[]], values: [[]] };
for (var name in calls) for (var v in views) {
  var line = [];
  for (var C of types) for (var a of calls[name]) {
    var f = method(name, a.length), r, n = 0, o;
    do {
      o = null; r = T(function () {
        o = views[v](C); var x = a.map(function (k) { return k === 'v' ? big(C) ? 200n : 200 : k === 'w' ? big(C) ? 200 : 200n : k === 'list' ? data(C).slice(0, 2) : k === 'view' ? new C(data(C)).subarray(1, 3) : k === 'self' ? o.subarray(0, 2) : k === 'other' ? big(C) ? new BigInt64Array([7n, -7n]) : new Float64Array([1.9, -300]) : k === 'like' ? { length: 2, 0: data(C)[2], 1: data(C)[3] } : k; });
        var r = f(o, x[0], x[1], x[2]); return r && typeof r.next === 'function' ? show([...r]) : r === o ? 'same' : show(r) + (ArrayBuffer.isView(r) && r.buffer === o.buffer ? 'B' : '');
      });
    } while (++n < 2);
    line.push(r + '~' + (o ? show(o) : ''));
  }
  put(name, v, line.join('|'));
}
// Constructors: a length, a list, a view of each type, a buffer with an offset and a length, and bad values.
for (C of types) {
  var make = [new Function('C', 'a', 'return new C(a)'), new Function('C', 'a', 'b', 'return new C(a, b)'), new Function('C', 'a', 'b', 'c', 'return new C(a, b, c)')], b = buffer(C), s = C.BYTES_PER_ELEMENT, d = data(C); line = [];
  for (n = 0; n < 2; n++) for (a of [[0], [3], [-1], [1.7], ['2'], [null], [undefined], [d], [new Set(d)], [{ length: 2, 0: d[0] }], [new C(d)], [big(C) ? new BigUint64Array(d) : new Float32Array(d)], [big(C) ? [1] : [1n]], [b], [b, s], [b, s, 2], [b, 0, 0], [b, 8 * s], [b, 8 * s, 1], [b, 9 * s], [b, 1], [b, -1], [b, 0, 9], [b, undefined, 2], [b, s, undefined], [buffer(C, 'shared'), s, 3], [buffer(C, 'resizable'), s], [buffer(C, 'resizable'), s, 3], [new ArrayBuffer(s * 2 + 1)], [new ArrayBuffer(0)], [{ valueOf: function () { return 2; } }]]) line.push(T(function () { return show(make[a.length - 1](C, a[0], a[1], a[2])); }));
  b.transfer(); line.push(T(function () { return new C(b); }), T(function () { return C(1); }), C.of().length, T(function () { return show(C.of(d[0], d[1], d[2])); }), T(function () { return show(C.from(d)); }), T(function () { return show(C.from(new Set(d))); }), T(function () { return show(C.from({ length: 2, 0: d[0], 1: d[1] })); }), T(function () { return show(C.from(d, function (x, i) { return big(C) ? x + BigInt(i) : x + i; })); }), T(function () { return show(C.from.call(Array, [1, 2])); }));
  put(C.name, line.join('|'));
}
// DataView: each type, order of bytes, offsets, too few arguments, and buffers that change.
var get = { Uint8: 1, Int8: 1, Uint16: 2, Int16: 2, Uint32: 4, Int32: 4, Float32: 4, Float64: 8, BigInt64: 8, BigUint64: 8 };
for (var k in get) for (var how of ['plain', 'resizable', 'shared', 'detached', 'offset']) {
  b = how === 'shared' ? new SharedArrayBuffer(24) : how === 'resizable' ? new ArrayBuffer(24, { maxByteLength: 48 }) : new ArrayBuffer(24); var u = new Uint8Array(b), dv = how === 'offset' ? new DataView(b, 3, 17) : new DataView(b); if (how === 'detached') b.transfer(); line = [];
  var set2 = method('set' + k, 2), set3 = method('set' + k, 3), set1 = method('set' + k, 1), get1 = method('get' + k, 1), get2 = method('get' + k, 2), values = /Big/.test(k) ? [1n, -2n, 2n ** 63n, 5, undefined] : [1, -2, 1.5, 3e9, NaN, '7', undefined, null, 5n];
  for (n = 0; n < 2; n++) for (var at of [0, 1, 3, 16, 17, 23, 24, -1, 1.5, '2', undefined, NaN]) for (var x of values) line.push(T(function () { return [set2(dv, at, x), show(get1(dv, at)), set3(dv, at, x, true), show(get1(dv, at)), show(get2(dv, at, true)), set3(dv, at, x, 0), show(get2(dv, at, 1)), set3(dv, at, x, undefined), show(get2(dv, at))]; }));
  line.push(T(function () { return set1(dv, 0); }), T(function () { return show(get1(dv)); }), T(function () { return DataView.prototype['get' + k].call({}, 0); }), T(function () { return DataView.prototype['set' + k].call(new Uint8Array(9), 0, 1); }), T(function () { return set2(dv, { valueOf: function () { throw new Error('get'); } }, 1); }), T(function () { return set2(dv, 0, { valueOf: function () { throw new Error('two'); } }); }), T(function () { return dv.byteLength + ',' + dv.byteOffset; }), how === 'detached' ? '' : Array.from(u).join()); put(k, how, line.join('|'));
}
b = new ArrayBuffer(16, { maxByteLength: 32 }); dv = new DataView(b); var fixed = new DataView(b, 8, 8); line = []; for (var size of [16, 12, 32, 0]) { b.resize(size); line.push(size, T(function () { return dv.byteLength; }), T(function () { return fixed.byteLength; }), T(function () { return dv.getInt8(11); }), T(function () { return fixed.setInt8(0, 5); }), T(function () { return dv.setInt32(size - 4, 7); })); } print(line.join(' '));
// Methods whose arguments change the buffer.
for (name of ['slice', 'subarray', 'fill', 'indexOf', 'includes', 'at', 'copyWithin', 'with', 'set', 'lastIndexOf']) {
  line = [];
  for (var act of ['resize', 'transfer', 'write']) for (var place of [0, 1]) { b = new ArrayBuffer(8, { maxByteLength: 16 }); a = new Uint8Array(b); a.set([1, 2, 3, 4, 5, 6, 7, 8]); var evil = { valueOf: function () { if (act === 'write') a[2] = 99; else if (act === 'resize') b.resize(4); else b.transfer(); return 2; } }; f = method(name, 2); line.push(T(function () { return show(name === 'set' ? f(a, place ? [1, evil, 3] : [9], place ? 0 : evil) : place ? f(a, 1, evil) : f(a, evil, 6)); }) + '~' + show(a)); }
  put('changes', name, line.join('|'));
}
a = new Uint8Array([3, 1, 2]); line = []; for (x of a) { line.push(x); if (x === 1) a[2] = 50; } print(line, [...a.entries()].join(';'), [...a.keys()], Math.max(...a), ArrayBuffer.isView(a), ArrayBuffer.isView({}), ArrayBuffer.isView(), ArrayBuffer.isView(new DataView(new ArrayBuffer(1))), a.length, a.byteLength, a.byteOffset, T(function () { return Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), 'length').get.call([]); }), Object.prototype.toString.call(a));
b = new ArrayBuffer(8, { maxByteLength: 16 }); a = new Uint8Array(b); line = []; n = 0; for (x of a) { line.push(x); if (++n === 2) b.resize(3); } print(line); a = new Uint8Array(b); T(function () { for (x of a) { b.transfer(); } }); print(T(function () { for (x of new Uint8Array(new ArrayBuffer(4))) { x.y; } return 'ok'; }), T(function () { var q = new Uint8Array(4); for (x of q) q.buffer.transfer(); }));
