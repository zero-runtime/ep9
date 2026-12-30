// Each form of a call x each kind of callee x each receiver x each argument list. `STEP` (set by the
// test): 1 of `STEP` calls runs. `tests/t1_calls.rs` compares the tiers, and T0 with node.
for (var w = 0; w < 100; w++); // past the calls that T0 records
var o = { p: 1 }, map = new Map([[1, 'one']]), list = [4, 5, 6];
function show(v) {
  if (v === globalThis) return 'global';
  if (typeof v === 'symbol') return 'symbol';
  if (typeof v === 'function') return 'fn';
  if (Array.isArray(v)) return '[' + Array.from(v.slice(0, 20), show) + (v.length > 20 ? '..' + v.length : '') + ']';
  if (v instanceof Promise) return 'promise';
  if (v instanceof Map) return 'map' + v.size;
  if (typeof v === 'object' && v !== null) {
    if (typeof v.next === 'function') return 'it<' + show(v.next().value) + '>';
    if (Object.getPrototypeOf(v) === Object.prototype) return '{' + Object.keys(v) + '}';
    return 'obj<' + Object.keys(v) + '>' + (v instanceof String || v instanceof Number ? v : '');
  }
  return typeof v + ':' + v;
}
function sloppy(a, b) { return [show(this), show(a), show(b), arguments.length, new.target === undefined].join('|'); }
function strict(a, b, c) { 'use strict'; return [show(this), show(a), show(b), show(c), arguments.length].join('|'); }
function none() { return show(this); }
function rest(a, ...r) { return show(a) + r.length + show(r[r.length - 1]); }
function init(a = 'def', { length } = 'abc') { return show(a) + length; }
function many(a, b, c, d, e, f, g, h) { return show(h) + arguments.length + show(arguments[arguments.length - 1]); }
class C { constructor(a) { this.c = a; } static s(a) { return show(this) + show(a); } get g() { return 1; } }
var callees = {
  sloppy, strict, none, rest, init, many, C, Cs: C.s,
  arrow: (a, b) => show(a) + show(b),
  generator: function* (a) { yield show(this) + show(a) + arguments.length; },
  async: async function (a) { return a; },
  bound: sloppy.bind(o), bound1: strict.bind('T', 'b1'), bound3: sloppy.bind(null, 1, 2, 3), bound9: many.bind(o, 1, 2, 3, 4, 5, 6, 7, 8, 9),
  boundnumber: sloppy.bind(5, 1), boundbound: strict.bind(o, 1).bind(null, 2), boundclass: C.bind(null, 'k'), boundhost: Math.max.bind(null, 2),
  boundcall: Function.prototype.call.bind(strict, 'C'), boundapply: Function.prototype.apply.bind(strict, 'A', [7, 8]),
  uncurriedown: Function.prototype.call.bind(Object.prototype.hasOwnProperty), uncurriedjoin: Function.prototype.call.bind(Array.prototype.join, list),
  boundarrow: ((a, b) => show(a) + show(b)).bind(o, 'x'), boundgenerator: (function* (a, b) { yield show(this) + show(b); }).bind(o, 1),
  proxy: new Proxy(strict, {}), trap: new Proxy(strict, { apply: (t, s, l) => 'trap' + show(s) + l.length }), boundproxy: new Proxy(sloppy, {}).bind(o, 'p'),
  max: Math.max, code: String.prototype.charCodeAt, slice: Array.prototype.slice, call: Function.prototype.call, apply: Function.prototype.apply,
  get: Map.prototype.get, isArray: Array.isArray, String, Map, size: Object.getOwnPropertyDescriptor(Map.prototype, 'size').get,
  join: Array.prototype.join, own: Object.prototype.hasOwnProperty, values: Array.prototype.values, number: 5, object: o, nothing: undefined,
};
var forms = {
  u0: (f) => f(), u1: (f, t, a) => f(a[0]), u2: (f, t, a) => f(a[0], a[1]), u3: (f, t, a) => f(a[0], a[1], a[2]),
  u6: (f, t, a) => f(a[0], a[1], a[2], a[3], a[4], a[5]),
  p0: (f, t) => { t = Object(t ?? o); t.m = f; return t.m(); }, p1: (f, t, a) => { t = Object(t ?? o); t.m = f; return t.m(a[0]); },
  p2: (f, t, a) => { t = Object(t ?? o); t.m = f; return t.m(a[0], a[1]); }, p4: (f, t, a) => { t = Object(t ?? o); t.m = f; return t.m(a[0], a[1], a[2], a[3]); },
  c0: (f) => f.call(), c1: (f, t) => f.call(t), c2: (f, t, a) => f.call(t, a[0]), c3: (f, t, a) => f.call(t, a[0], a[1]), c6: (f, t, a) => f.call(t, a[0], a[1], a[2], a[3], a[4]),
  a0: (f) => f.apply(), a1: (f, t) => f.apply(t), a2: (f, t, a) => f.apply(t, a), a3: (f, t, a) => f.apply(t, null), a4: (f, t, a) => f.apply(t, { length: a.length, 0: a[0] }),
  a5: (f, t, a) => (function () { return f.apply(t, arguments); })(a[0], a[1], a[2]), a6: (f, t, a) => (function (x) { x = 'mapped'; return f.apply(this, arguments); }).call(t, a[0], a[1]),
  a7: (f, t, a) => f.apply(t, 'no list'),
  s0: (f, t, a) => f(...a), s1: (f, t, a) => f(a[0], ...a), s2: (f, t, a) => f(...a, 'end'), s3: (f, t, a) => { t = Object(t ?? o); t.m = f; return t.m(...a); },
  b0: (f, t, a) => f.bind(t)(a[0]), b1: (f, t, a) => f.bind(t, 'B')(a[0], a[1]), b2: (f, t, a) => f.bind(t, ...a)('e'), b3: (f, t, a) => f.bind(t, 1, 2, 3, 4, 5)(),
  r0: (f, t, a) => Reflect.apply(f, t, a), r1: (f, t, a) => Function.prototype.call.call(f, t, a[0]), r2: (f, t, a) => Function.prototype.apply.call(f, t, a),
  n0: (f) => new f(), n1: (f, t, a) => new f(a[0]), n2: (f, t, a) => new f(...a), n3: (f, t, a) => Reflect.construct(f, a, C),
  m0: (f, t) => list.map(f, t), m1: (f, t) => list.forEach(f, t), m2: (f) => list.reduce(f), m3: (f, t) => list.filter(f, t).length, m4: (f) => 'aXbXc'.replace(/X/g, f), m5: (f) => [3, 1, 2].sort(f),
};
var receivers = [undefined, null, o, 7, 'abc', list, map, true];
var many_ = (n) => Array.from({ length: n }, (_, i) => i);
var lists = [[], [1], [1, 2], ['x', o, 3.5], [, 'hole'], [sloppy, 'f'], many_(17), many_(255), many_(300)];
var n = 0;
for (var form in forms) {
  var run = forms[form];
  for (var name in callees) {
    var row = [];
    // No allocation for a call that does not run: a run with GC stress collects at each one.
    for (var i = 0; i < receivers.length * lists.length; i++) {
      if (n++ % STEP !== 0) continue;
      var t = receivers[i / lists.length | 0], a = lists[i % lists.length], r;
      try { r = show(run(callees[name], t, a)); } catch (e) { r = e.name; }
      row.push(r.length > 60 ? r.slice(0, 60) + r.length : r);
      delete o.m; delete list.m; delete map.m;
    }
    print(form, name, row.join(' '));
  }
}
