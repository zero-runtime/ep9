// A random walk over the object paths, from the seed SEED with STEPS steps: property gets, sets,
// deletes and defines at fixed (warm) sites, prototypes that change, proxies whose traps come
// and go, Map, Set and WeakMap keys. It prints the count of its log lines and their hash. To
// find the first line that differs from another engine: `var TRACE = 1` prints every line.
var out = [], h = 0, count = 0;
function rnd(n) { SEED = (SEED * 1103515245 + 12345) & 0x7fffffff; return (SEED >> 8) % n; }
function log(s) { s = String(s); count++; for (var i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0; if (typeof TRACE !== 'undefined') print(count + ' ' + s); }
var ids = new Map(), nid = 0;
function show(v) {
  if (typeof v === 'function') return 'f:' + idOf(v);
  if (v !== null && typeof v === 'object') return 'o:' + idOf(v);
  if (typeof v === 'symbol') return 's:' + v.toString();
  if (Object.is(v, -0)) return '-0';
  return typeof v + ':' + String(v);
}
function idOf(o) { if (!ids.has(o)) ids.set(o, ++nid); return ids.get(o); }
function T(f, a, b, c) { try { return show(f(a, b, c)); } catch (e) { return e && e.constructor ? e.constructor.name : 'thrown ' + show(e); } }
var S1 = Symbol('s1'), S2 = Symbol('s2');
var names = ['a', 'b', 'c', 'd', 'length', 'prototype', 'name', '0', '1', '7', 'get', 'set', 'has', 'x1', 'x2', 'x3', 'x4', 'constructor', S1, S2, Symbol.iterator, Symbol.toStringTag];
// fixed sites
var getters = {
  a: function (o) { return o.a; }, b: function (o) { return o.b; }, c: function (o) { return o.c; }, d: function (o) { return o.d; },
  length: function (o) { return o.length; }, prototype: function (o) { return o.prototype; }, name: function (o) { return o.name; },
  get: function (o) { return o.get; }, set: function (o) { return o.set; }, has: function (o) { return o.has; }, constructor: function (o) { return o.constructor; },
  x1: function (o) { return o.x1; }, x2: function (o) { return o.x2; }
};
var setters = {
  a: function (o, v) { 'use strict'; o.a = v; return 'ok'; }, b: function (o, v) { o.b = v; return 'ok'; }, c: function (o, v) { 'use strict'; o.c = v; return 'ok'; },
  d: function (o, v) { o.d = v; return 'ok'; }, length: function (o, v) { 'use strict'; o.length = v; return 'ok'; }, prototype: function (o, v) { 'use strict'; o.prototype = v; return 'ok'; },
  name: function (o, v) { 'use strict'; o.name = v; return 'ok'; }, get: function (o, v) { o.get = v; return 'ok'; }, set: function (o, v) { o.set = v; return 'ok'; }, has: function (o, v) { o.has = v; return 'ok'; },
  x1: function (o, v) { 'use strict'; o.x1 = v; return 'ok'; }, x2: function (o, v) { o.x2 = v; return 'ok'; }
};
function getK(o, k) { return o[k]; }
function getK2(o, k) { return o[k]; }
function setK(o, k, v) { 'use strict'; o[k] = v; return 'ok'; }
function hasK(o, k) { return k in o; }
function delK(o, k) { 'use strict'; return delete o[k]; }
var depth = 0;
function mkGetter(i) { return function () { log('g' + i + ' ' + show(this)); if (rnd(12) === 0 && depth < 3) { depth++; try { step(); } finally { depth--; } } if (rnd(20) === 0) throw new RangeError('g'); return i; }; }
function mkSetter(i) { return function (v) { log('s' + i + ' ' + show(this) + ' ' + show(v)); if (rnd(20) === 0) throw new RangeError('s'); }; }
var trapSrc = {
  get: function (t, k, r) { log('trap get ' + show(k)); return rnd(4) ? Reflect.get(t, k, r) : 5; },
  set: function (t, k, v, r) { log('trap set ' + show(k)); return rnd(4) ? Reflect.set(t, k, v, r) : rnd(2) === 0; },
  has: function (t, k) { log('trap has ' + show(k)); return rnd(4) ? Reflect.has(t, k) : rnd(2) === 0; },
  deleteProperty: function (t, k) { log('trap del ' + show(k)); return rnd(4) ? Reflect.deleteProperty(t, k) : rnd(2) === 0; },
  getOwnPropertyDescriptor: function (t, k) { log('trap gopd ' + show(k)); return Reflect.getOwnPropertyDescriptor(t, k); },
  defineProperty: function (t, k, d) { log('trap def ' + show(k)); return rnd(4) ? Reflect.defineProperty(t, k, d) : rnd(2) === 0; },
  ownKeys: function (t) { log('trap keys'); return Reflect.ownKeys(t); },
  getPrototypeOf: function (t) { log('trap gpo'); return Reflect.getPrototypeOf(t); }
};
var trapNames = Object.keys(trapSrc);
var pool = [], handlers = [], maps = [];
function mk() {
  switch (rnd(12)) {
    case 0: return {};
    case 1: return { a: 1, b: 2, c: 3 };
    case 2: return function (p, q) { 'use strict'; };
    case 3: return class K { static a = 1; };
    case 4: return [1, 2, , 4];
    case 5: return new String('str');
    case 6: return Object.create(pool.length ? pool[rnd(pool.length)] : null);
    case 7: return (() => { });
    case 8: { var hd = handlers[rnd(handlers.length)]; return new Proxy(pool.length ? pool[rnd(pool.length)] : {}, hd); }
    case 9: { var o = {}; for (var i = 0; i < 12; i++) o['x' + i] = i; for (i = 0; i < 40; i++) o['y' + i] = i; for (i = 0; i < 40; i++) delete o['y' + i]; delete o.x3; return o; }
    case 10: return (function () { return arguments; })(1, 2);
    default: return Object.create({ a: 9, get b() { return 'pb'; }, [S1]: 'ps' }, { q: { value: 1 } });
  }
}
for (var i = 0; i < 4; i++) handlers.push({});
handlers.push(Object.create({}));
handlers.push(Object.create(handlers[0]));
for (var i = 0; i < 24; i++) pool.push(mk());
for (var i = 0; i < 3; i++) maps.push(new Map());
var sets = [new Set(), new Set()], weak = new WeakMap();
function val() { switch (rnd(9)) { case 0: return undefined; case 1: return pool[rnd(pool.length)]; case 2: return rnd(5000); case 3: return -0; case 4: return 1.5; case 5: return 'v' + rnd(5); case 6: return NaN; case 7: return S1; default: return rnd(20) - 4; } }
function mkey() { switch (rnd(10)) { case 0: return pool[rnd(pool.length)]; case 1: return 'k' + rnd(20); case 2: return rnd(3) - 1.5; case 3: return -0; case 4: return NaN; case 5: return 4090 + rnd(12); case 6: return -rnd(5); case 7: return [S1, S2, undefined, null, true][rnd(5)]; case 8: return BigInt(rnd(5)); default: return rnd(40); } }
function step() {
  var o = pool[rnd(pool.length)], k = names[rnd(names.length)];
  switch (rnd(24)) {
    case 0: case 1: case 2: case 3: case 4: if (typeof k === 'string' && getters[k]) { log('get ' + String(k) + T(getters[k], o)); log(T(getters[k], o)); } break;
    case 5: case 6: log('getk ' + String(k) + T(getK, o, k)); break;
    case 7: { var s = [S1, S2, Symbol.iterator, Symbol.toStringTag][rnd(4)]; log('gets ' + T(getK2, o, s)); break; }
    case 8: case 9: if (typeof k === 'string' && setters[k]) log('set ' + k + T(setters[k], o, val())); break;
    case 10: log('setk ' + String(k) + T(setK, o, k, val())); break;
    case 11: case 12: log('del ' + String(k) + T(delK, o, k)); break;
    case 13: { var i = rnd(1000); log('acc ' + String(k) + T(function () { Object.defineProperty(o, k, { get: rnd(5) ? mkGetter(i) : undefined, set: rnd(3) ? mkSetter(i) : undefined, enumerable: rnd(2) === 0, configurable: rnd(8) !== 0 }); return 'ok'; })); break; }
    case 14: { var v = val(); log('dat ' + String(k) + T(function () { Object.defineProperty(o, k, { value: v, writable: rnd(3) !== 0, enumerable: rnd(2) === 0, configurable: rnd(8) !== 0 }); return 'ok'; })); break; }
    case 15: { var p = rnd(5) ? pool[rnd(pool.length)] : null; log('spo ' + T(function () { Object.setPrototypeOf(o, p); return 'ok'; })); break; }
    case 16: log('has ' + String(k) + T(hasK, o, k)); break;
    case 17: { var hd = handlers[rnd(handlers.length)], t = trapNames[rnd(trapNames.length)]; if (rnd(3)) { hd[t] = [trapSrc[t], undefined, trapSrc[t], null, trapSrc[t]][rnd(5)]; } else delete hd[t]; log('trap ' + t); break; }
    case 18: { var hd = handlers[rnd(handlers.length)], t = trapNames[rnd(3)]; var f = trapSrc[t]; if (rnd(3) === 0) Object.defineProperty(hd, t, { get: function () { log('hg ' + t); return f; }, configurable: true }); else if (rnd(10) === 0) hd[t] = 3; break; }
    case 19: { var t = trapNames[rnd(3)]; if (rnd(6) === 0) { Object.prototype[t] = trapSrc[t]; } else delete Object.prototype[t]; break; }
    case 20: pool[rnd(pool.length)] = mk(); break;
    case 21: { if (rnd(15) === 0) log('fr ' + T(rnd(2) ? Object.freeze : Object.preventExtensions, o)); else log('keys ' + T(function () { return Reflect.ownKeys(o).map(String).join(); })); break; }
    default: {
      var m = maps[rnd(3)], mk1 = mkey(), se = sets[rnd(2)];
      for (var j = 0; j < 6; j++) {
        switch (rnd(5)) {
          case 0: m.set(mk1, rnd(100)); break;
          case 1: log('mg ' + show(m.get(mk1)) + m.has(mk1)); break;
          case 2: log('md ' + m.delete(mk1) + m.size); break;
          case 3: se.add(mk1); log('sh ' + se.has(mkey()) + se.size); break;
          default: weak.set(o, rnd(9)); log('wm ' + show(weak.get(pool[rnd(pool.length)])));
        }
        mk1 = mkey();
      }
      if (rnd(60) === 0) { log(Array.from(m, show2).join()); m.clear(); }
    }
  }
}
function show2(e) { return show(e[0]) + show(e[1]); }
for (var n = 0; n < STEPS; n++) { try { step(); } catch (e) { log('step ' + (e && e.constructor ? e.constructor.name : show(e))); } }
for (var t of trapNames) delete Object.prototype[t];
print(count + ' ' + h);
