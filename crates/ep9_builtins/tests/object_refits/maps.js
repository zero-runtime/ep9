// Objects that are used as maps, records that lose fields, objects that change again and again: past
// the limits of the fast mode too. The keys, their order and the values are the same in each form.
'use strict';
var seed = 1; function rnd(n) { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return (seed >> 8) % n; }
function hash(s) { var h = 0; for (var i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; return h; }
function text(o) { var s = Object.keys(o).join() + '|'; for (var k in o) s += k + '=' + o[k] + ';'; return s; }
// Against an array of pairs, which is the model.
function Model() { this.k = []; this.v = []; }
Model.prototype.set = function (k, v) { var i = this.k.indexOf(k); if (i < 0) { this.k.push(k); this.v.push(v); } else this.v[i] = v; };
Model.prototype.del = function (k) { var i = this.k.indexOf(k); if (i >= 0) { this.k.splice(i, 1); this.v.splice(i, 1); } };
Model.prototype.text = function () { var s = this.k.join() + '|'; for (var i = 0; i < this.k.length; i++) s += this.k[i] + '=' + this.v[i] + ';'; return s; };
[3, 10, 40, 90].forEach(function (size) {
  var bad = 0, last;
  for (var round = 0; round < 6; round++) {
    var o = {}, m = new Model(), steps = 5 + round * 40;
    for (var i = 0; i < steps; i++) {
      var k = 'k' + rnd(size);
      if (rnd(3) === 0) { delete o[k]; m.del(k); } else { var v = rnd(4) === 0 ? 'v' + i : i; o[k] = v; m.set(k, v); }
      if (rnd(5) === 0 && text(o) !== m.text()) bad++;
    }
    if (text(o) !== m.text()) bad++;
    last = hash(m.text());
  }
  print(size, bad, last);
});
// One field goes away before a record is used, in many objects of one shape and of many shapes.
function total(r) { return r.id + r.b + r.c + r.d; }
var t = 0; for (var i = 0; i < N * 4; i++) { var r = { id: i % 7, secret: 'x', b: 1, c: 2.5, d: 3 }; delete r.secret; t = total(r) + Object.keys(r).length; if ('secret' in r) t = -1; } print(t - total(r));
var seen = {}; for (i = 0; i < 90; i++) { var q = {}; q['f' + i] = 1; q.x = i; q.y = 2; delete q['f' + i]; seen[Object.keys(q).join() + (q.x === i) + q.y] = 1; } print(Object.keys(seen).join());
// Each object changes in a way of its own: more ways than there is credit for.
var ways = 0; for (i = 0; i < N * 8; i++) { var w = {}; for (var j = 0; j < 6; j++) w['w' + ((i * 7 + j * (i % 5 + 1)) % 97) + '_' + j] = j; delete w[Object.keys(w)[i % 6]]; w.z = i; if (Object.keys(w).length === 6 && w.z === i) ways++; } print(ways === N * 8);
// Attributes that change again and again, on an object, a function and a prototype.
[{ a: 1, b: 2, c: 3 }, Object.assign(function () {}, { a: 1, b: 2, c: 3 }), Object.getPrototypeOf(Object.create({ a: 1, b: 2, c: 3 }))].forEach(function (o) {
  for (var i = 0; i < 45; i++) { Object.defineProperty(o, 'b', { enumerable: i % 2 === 0, value: i }); if (Object.keys(o).join() !== (i % 2 === 0 ? 'a,b,c' : 'a,c') || o.b !== i) print('wrong at', i); }
  for (i = 0; i < 45; i++) { Object.setPrototypeOf(o, i % 3 ? { p: i } : null); if (o.p !== (i % 3 ? i : undefined) || o.b !== 44) print('wrong prototype at', i); }
  Object.freeze(o); print(Object.isFrozen(o), Object.keys(o).join(), o.b);
});
// Large objects: past the number of steps, and past the number of fields.
[63, 64, 65, 66, 129, 1019, 1020, 1021].forEach(function (n) {
  var make = function () { var o = {}; for (var i = 0; i < n; i++) o['p' + i] = i; return o; }, out = [];
  [function (o) { delete o.p0; }, function (o) { delete o['p' + (n - 2)]; }, function (o) { Object.defineProperty(o, 'p1', { enumerable: false }); }, function (o) { Object.setPrototypeOf(o, { q: 1 }); }, Object.preventExtensions, Object.freeze].forEach(function (f) {
    var o = make(); f(o); var ok = true, keys = Object.getOwnPropertyNames(o); keys.forEach(function (k) { if (o[k] !== +k.slice(1)) ok = false; });
    out.push(keys.length, ok, Object.keys(o).length, o.q, Object.isExtensible(o));
  });
  print(n, out.join());
});
