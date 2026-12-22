// A random walk over Arrays, Maps, Sets, bound functions and descriptors, from the seed SEED with
// STEPS steps. Every result goes into a hash of the log. The Array steps are also run on an
// array-like object with the same elements, which takes the steps of the spec in each engine: a
// difference is a line of its own. `var TRACE = 1` prints every line.
var h = 0, count = 0;
function rnd(n) { SEED = (SEED * 1103515245 + 12345) & 0x7fffffff; return (SEED >> 8) % n; }
function log(s) { s = String(s); count++; for (var i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; if (typeof TRACE !== 'undefined') print(count + ' ' + s); }
var objs = [{ a: 1 }, { b: 2 }, function f(x, y) {}, [1, 2], Symbol('s'), Object.freeze({ z: 1 })], ids = new Map(objs.map((o, i) => [o, 'o' + i]));
function show(v) { return ids.has(v) ? ids.get(v) : Object.is(v, -0) ? '-0' : typeof v === 'object' && v ? 'obj' : typeof v === 'string' ? '"' + v + '"' : typeof v === 'bigint' ? v + 'n' : String(v); }
function val() { switch (rnd(12)) { case 0: case 1: case 2: return rnd(9); case 3: return rnd(9) + 0.5; case 4: return -0; case 5: return NaN; case 6: return 's' + rnd(4); case 7: return ['s', rnd(4)].join(''); case 8: return objs[rnd(objs.length)]; case 9: return [undefined, null, true, false][rnd(4)]; case 10: return BigInt(rnd(3)); default: return rnd(2) ? 1e10 : -7; } }
function dump(a) { var r = a.length + ':'; for (var i = 0; i < a.length; i++) r += (i in a ? show(a[i]) : '_') + ','; return r; }
function like(a) { var o = { length: a.length }; for (var i = 0; i < a.length; i++) if (i in a) o[i] = a[i]; return o; }
var A = Array.prototype, arrays = [[], [1, 2, 3], [0.5], ['a'], [1, , 3]], maps = [new Map(), new Map()], sets = [new Set(), new Set()], weak = new WeakMap();
function T2(f) { try { var r = f(); return Array.isArray(r) ? dump(r) : show(r); } catch (e) { return e.constructor.name; } }
function both(name, a, args) {
  var o = like(a), x = T2(() => A[name].apply(a, args)), y = T2(() => { var r = A[name].apply(o, args); return Array.isArray(r) || r !== o ? r : a; });
  if (x !== y || dump(a) !== dump(o)) print('DIFF ' + name + ' ' + args.map(show).join() + ' | ' + x + ' | ' + y + ' | ' + dump(a) + ' | ' + dump(o));
  log(name + ' ' + x + ' ' + dump(a));
}
function pos(a) { return [0, 0, 1, rnd(a.length + 2), -rnd(a.length + 2), undefined][rnd(6)]; }
function cb(n) { return [(x, i) => i % 2 === 0, function (x) { return x; }, (x, i, o) => o.length > n, function (x) { return typeof x === 'number'; }.bind(null), (x, i) => i === n][rnd(5)]; }
for (var step = 0; step < STEPS; step++) {
  var i = rnd(arrays.length), a = arrays[i];
  switch (rnd(24)) {
    case 0: case 1: both('unshift', a, [val()]); break;
    case 2: both('unshift', a, [val(), val(), val()].slice(rnd(3))); break;
    case 3: case 4: both('push', a, [val()]); break;
    case 5: both('push', a, [val(), val()]); break;
    case 6: both('pop', a, []); break;
    case 7: both('shift', a, []); break;
    case 8: both('splice', a, [pos(a), rnd(4)].concat([val(), val(), val()].slice(rnd(4)))); break;
    case 9: case 10: both(['indexOf', 'lastIndexOf', 'includes'][rnd(3)], a, rnd(2) ? [val()] : [val(), rnd(a.length + 3) - 1]); break;
    case 11: var v = a.length ? a[rnd(a.length)] : val(); both(['indexOf', 'lastIndexOf', 'includes'][rnd(3)], a, [v]); break;
    case 12: case 13: both(['map', 'filter', 'some', 'every', 'find', 'findIndex', 'findLast', 'forEach'][rnd(8)], a, [cb(rnd(5))]); break;
    case 14: both(['reduce', 'reduceRight'][rnd(2)], a, [(p, x, j) => j % 5 ? show(p).slice(-9) + j : x].concat(rnd(2) ? [val()] : [])); break;
    case 15: arrays[i] = [[], [rnd(5), rnd(5)], [rnd(5) + 0.5, 1], ['q', val()], [1, , val()], Array.from(sets[rnd(2)]), Array.from(maps[rnd(2)].keys()), Array.from(a), a.map(x => x), a.filter(x => x), a.concat(arrays[rnd(arrays.length)]).slice(0, 60)][rnd(11)]; log('new ' + dump(arrays[i])); break;
    case 16: if (a.length) { if (rnd(2)) delete a[rnd(a.length)]; else a[rnd(a.length)] = val(); } if (a.length > 70) a.length = 20; log(dump(a)); break;
    case 17: a[a.length + rnd(3)] = val(); log(dump(a)); break;
    case 18: case 19: var m = maps[rnd(2)], k = val(), v = val(); log([m.has(k), show(m.get(k)), m.set(k, v) === m, show(m.get(k)), m.size, rnd(3) ? '' : m.delete(k), rnd(40) ? '' : m.clear(), m.size].join()); break;
    case 20: var s = sets[rnd(2)], k = val(); log([s.has(k), s.add(k) === s, s.size, rnd(3) ? '' : s.delete(k), s.has(k), [...s].map(show).join()].join()); break;
    case 21: var it = [a, sets[0], maps[0].keys(), sets[1].values(), maps[1].values()][rnd(5)]; var j = rnd(2); sets[j] = new Set(it); log([...sets[j]].map(show).join()); if (rnd(4) === 0) maps[j] = new Map(rnd(2) ? maps[1 - j] : a.filter(() => true).map(x => [x, show(x)])); log(dump(Array.from(maps[j], e => show(e[0]) + show(e[1])))); break;
    case 22: var f = objs[2].bind(val(), val()); log(f.name + f.length + Reflect.ownKeys(f).map(String).join()); var o = objs[rnd(2)]; o['p' + rnd(6)] = val(); if (!rnd(6)) delete o['p' + rnd(6)]; weak.set(o, step); log(Object.keys(o).join() + Object.values(o).map(show).join() + show(weak.get(o)) + maps[0].has(o) + Object.keys(Object.assign({}, o, objs[1])).join()); break;
    default: var d = { value: val(), writable: !rnd(2), configurable: true }; if (rnd(2)) d.enumerable = !rnd(2); if (!rnd(5)) d.get = objs[2]; var t = {}; log(T2(() => { Object.defineProperty(t, 'p', d); var g = Object.getOwnPropertyDescriptor(t, 'p'); return Object.keys(g).join() + show(g.value) + g.writable + g.enumerable; }));
  }
}
print(count + ' ' + h);
