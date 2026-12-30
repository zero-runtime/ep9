// A random walk over a pool of objects, from program FROM on, N programs: each step changes one object
// (delete, define, lock, prototype, copy, construct ...), then warm sites load, store, call and list.
// One line per program: its number, the count and the hash of its log. FULL = 1 prints the log.
(function () {
  "use strict";
  let x = 1; const r = (n) => { x ^= x << 13; x >>>= 0; x ^= x >>> 17; x ^= x << 5; x >>>= 0; return x % n; }; const pick = (a) => a[r(a.length)];
  const NAMES = ["a", "b", "c", "d", "e", "f", "g", "h", "m", "length", "name", "prototype", "constructor", "0", "1", "7", "toString", "z1", "z2", "z3"]; const SY = [Symbol("s0"), Symbol("s1"), Symbol.iterator, Symbol.toStringTag];
  const G = globalThis; let log, pool, FNS;
  const fnv = (s) => { let h = 0x811c9dc5; for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; } return h.toString(16); };
  const SHARED = new Map(); [[Object.prototype, "OP"], [Function.prototype, "FP"], [Array.prototype, "AP"], [Error.prototype, "EP"], [Map.prototype, "MP"]].forEach(([k, v]) => SHARED.set(k, v));
  const show = (v) => { if (v === null) return "null"; const t = typeof v; if (t === "object" || t === "function") { const i = pool.indexOf(v); if (i >= 0) return "#" + i; const s = SHARED.get(v); return s || (t === "function" ? "fn" : Array.isArray(v) ? "arr" : "obj"); } if (t === "symbol") return v.description; if (t === "string") return "'" + v + "'"; return Object.is(v, -0) ? "-0" : String(v); };
  const err = (e) => { if (!(e instanceof Error)) return "!" + show(e); return "!" + e.name + (G.MSG ? ":" + e.message : ""); };
  const t = (f) => { let s; try { s = show(f()); } catch (e) { s = err(e); } log.push(s); };
  const kname = (k) => typeof k === "symbol" ? k.description : k;
  const dump = (o) => { let s = Object.isExtensible(o) ? "E" : "N"; if (typeof o !== "function" && !Array.isArray(o) && Object.isFrozen(o)) s += "F"; else if (Object.isSealed(o)) s += "S"; s += "^" + show(Object.getPrototypeOf(o)); for (const k of Reflect.ownKeys(o)) { const d = Reflect.getOwnPropertyDescriptor(o, k); s += "," + kname(k) + (d.writable ? "w" : "") + (d.enumerable ? "e" : "") + (d.configurable ? "c" : "") + ("value" in d ? "=" + show(d.value) : "=" + (d.get ? "g" : "") + (d.set ? "s" : "")); } return s; };
  const list = (o) => { let s = Object.keys(o).join() + "|"; let n = 0; for (const k in o) { if (k === "length") continue; s += k + ";"; if (++n > 60) break; } return s; };
  const val = () => pick([0, 1, -5, 2.5, "s", "long text", null, undefined, true, 1e100, -0, 7, 42, pool.length ? pick(pool) : 3]);
  // fresh sites for each program: their feedback starts empty
  const sites = (names) => new Function("names", `"use strict"; const S = [];
    ${names.map((k) => { const p = /^[a-z]/.test(k) ? "." + k : "[" + k + "]"; return `S.push(o => o${p}, (o, v) => { o${p} = v; return 1 }, o => delete o${p}, o => "${k}" in o, o => { let s = ""; for (let i = 0; i < 3; i++) s += typeof o${p}; return s });`; }).join("\n")}
    S.push(o => { let n = 0; for (const k in o) { if (k === "length") continue; n += k.length; if (n > 200) break } return n }, o => ({ ...o }), o => { const { ${/^[a-z]/.test(names[0]) ? names[0] : "a"}: q, ...rest } = o; return rest }, o => o.m(2), (o, k) => o[k], (o, k, v) => { o[k] = v; return 1 }, (o, k) => delete o[k]);
    return S`)(names);
  const sloppy = new Function("k", "return { set: new Function('o', 'v', 'o.' + k + ' = v; return o.' + k), del: new Function('o', 'return delete o.' + k) }");
  const makers = new Function("note", "val", `"use strict"; return [
    () => ({ a: 1, b: 2, c: 3 }), () => ({ a: 1, b: "x", c: 3, d: null, e: 5.5 }), () => ({ m(i) { return i + (this.a | 0) }, a: 4 }), () => ({}), () => Object.create(null), () => ({ get a() { return this.b }, set a(v) { this.b = v }, b: 9, c: 1 }),
    () => { const o = {}; for (let i = 0; i < 12; i++) o["z" + i] = i; return o }, () => { const o = {}; for (let i = 0; i < 70; i++) o["y" + i] = i; o.a = 1; return o }, () => { const o = { q: 1 }; o[0] = 1; o[1] = 2; o.a = 3; return o }, () => [1, 2, 3], () => [],
    () => function f(a, b) { this.a = a; this.b = b }, () => (a) => a, () => class C { static a = 1; static b() { return 2 } #p = 5; c = 1; m(i) { return i + this.#p } set d(v) { this.#p = v } get d() { return this.#p } static has(o) { return #p in o } },
    () => new (class K { #q = 1; a = 1; b = 2; m(i) { this.#q += i; return this.#q } }), () => new Map([[1, 2]]), () => { const e = new Error("e"); delete e.stack; return e }, () => (function f() {}).bind(null), () => { function P(a) { this.a = a; this.c = 0 } P.prototype.m = function (i) { return this.a + i }; P.prototype.b = 7; return new P(3) }, () => { function P(a) { this.a = a; this.c = 0 } P.prototype.m = function (i) { return this.a + i }; P.s1 = 1; return P }]`)(null, null);
  const key = () => r(9) === 0 ? pick(SY) : pick(NAMES);
  const getter = function () { return this === undefined || this === null ? 0 : 11; }, setter = function (v) { log.push("set"); };
  const desc = () => { const d = {}; if (r(4) === 0) { if (r(3)) d.get = r(6) ? getter : undefined; if (r(3)) d.set = r(6) ? setter : undefined; } else { if (r(2)) d.value = val(); if (r(2)) d.writable = r(2) === 1; } if (r(2)) d.enumerable = r(2) === 1; if (r(2)) d.configurable = r(3) > 0; return d; };
  const add = (o) => { if (pool.length < 9) pool.push(o); else pool[r(9)] = o; };
  const isF = (o) => typeof o === "function";
  const STEPS = [
    (o) => { const k = key(); t(() => Reflect.deleteProperty(o, k)); }, (o) => { const k = key(); t(() => delete o[k]); }, (o) => { const ks = Reflect.ownKeys(o); if (ks.length) { const k = pick(ks); t(() => Reflect.deleteProperty(o, k)); } },
    (o) => { const ks = Reflect.ownKeys(o); if (ks.length > 1) { const k = ks[r(ks.length - 1)]; t(() => Reflect.deleteProperty(o, k)); t(() => { o[k] = val(); return 1; }); } },
    (o) => { const k = key(), d = desc(); t(() => Reflect.defineProperty(o, k, d)); }, (o) => { const ks = Reflect.ownKeys(o); if (ks.length) { const k = pick(ks), d = desc(); t(() => { Object.defineProperty(o, k, d); return 1; }); } },
    (o) => { const ks = Reflect.ownKeys(o); if (ks.length) { const k = pick(ks); t(() => Reflect.defineProperty(o, k, pick([{ writable: false }, { enumerable: false }, { writable: true }, { enumerable: true }, { configurable: false }]))); } },
    (o) => { const k = key(), v = val(); t(() => { o[k] = v; return 1; }); }, (o) => { const k = key(), v = val(); t(() => Reflect.set(o, k, v)); }, (o) => { const k = key(), v = val(), q = pick(pool); t(() => Reflect.set(o, k, v, q)); },
    (o) => { if (r(3) === 0) t(() => Object.freeze(o)); }, (o) => { if (r(3) === 0) t(() => Object.seal(o)); }, (o) => { if (r(3) === 0) t(() => Object.preventExtensions(o)); }, (o) => { for (let i = 0; i < 3; i++) { const c = { ...o }; Object.freeze(c); if (i === 0) add(c); } },
    (o) => { const p = r(7) === 0 ? null : pick(pool); t(() => Reflect.setPrototypeOf(o, p)); }, (o) => { const p = pick(pool); t(() => { Object.setPrototypeOf(o, p); return 1; }); }, (o) => { const p = pick(pool); t(() => { o.__proto__ = p; return 1; }); },
    (o) => { add({ ...o }); }, (o) => { t(() => { add(Object.assign({}, o)); return 1; }); }, (o) => { const q = pick(pool); t(() => Object.assign(o, q)); }, (o) => { t(() => { add(Object.create(o)); return 1; }); }, (o) => { t(() => { add(Object.create(o, { a: { value: 1, enumerable: true }, k2: { get: getter, configurable: true } })); return 1; }); },
    (o) => { if (isF(o)) t(() => { add(new o(r(5), val())); return 1; }); }, (o) => { if (isF(o)) t(() => { add(Reflect.construct(o, [1], pick(pool.filter(isF)))); return 1; }); }, (o) => { if (isF(o)) { const p = pick(pool); t(() => { o.prototype = p; return 1; }); } }, (o) => { if (isF(o)) { t(() => { const D = class extends o { constructor(...a) { super(...a); this.dd = 1; } m(i) { return i; } }; add(D); return 1; }); } },
    (o) => { if (isF(o)) { t(() => { const D = function (v) { return o.call(this, v) || this; }; const q = pick(pool); Object.setPrototypeOf(D, o); D.prototype = Object.create(o.prototype, { constructor: { value: D, writable: true, configurable: true } }); if (r(2)) Object.defineProperty(D, "prototype", { writable: false }); D.st = 1; add(D); return 1; }); } },
    (o) => { t(() => { let s = ""; for (const k in o) { if (k === "length") continue; s += k; if (r(3) === 0) Reflect.deleteProperty(o, k); if (r(5) === 0) Reflect.deleteProperty(o, pick(NAMES)); if (s.length > 90) break; } return s; }); }, (o) => { t(() => { let s = ""; for (const k in o) { if (k === "length") continue; s += k; if (r(4) === 0) Reflect.defineProperty(o, pick(NAMES), { enumerable: r(2) === 1, configurable: true }); if (s.length > 90) break; } return s; }); },
    (o) => { t(() => JSON.stringify(o, (k, v) => typeof v === "bigint" ? 0 : k === "" || typeof v !== "object" ? v : null)); }, (o) => { t(() => Object.entries(o).length); t(() => Object.values(o).length); }, (o) => { const q = pick(pool); t(() => o instanceof q); }, (o) => { t(() => { add(makers[r(makers.length)]()); return 1; }); },
    (o) => { for (let i = 0; i < 9; i++) { const k = "z" + r(5); if (r(2)) Reflect.deleteProperty(o, k); else Reflect.set(o, k, i); } }, (o) => { const p = new Proxy(o, r(2) ? {} : { get(a, k, q) { return Reflect.get(a, k, q); } }); const k = key(), d = desc(); t(() => Reflect.defineProperty(p, k, d)); t(() => Reflect.deleteProperty(p, key())); t(() => p[k]); if (r(4) === 0) t(() => Object.freeze(p) === p); },
    (o) => { const M = [{}, [], () => 1][r(3)]; }, (o) => { if (Array.isArray(o)) { t(() => o.push(1)); t(() => { o.length = r(4); return o.length; }); } }, (o) => { const k = pick(["a", "b", "c", "length"]), f = sloppy(k); t(() => f.set(o, r(9))); t(() => f.del(o)); }, (o) => { const c = o.has; if (isF(c)) t(() => c(pick(pool))); },
    (o) => { t(() => { const e = Object.getOwnPropertyDescriptors(o); add(Object.create(Object.getPrototypeOf(o), e)); return 1; }); }, (o) => { t(() => { add(Object.fromEntries(Object.entries(o).slice(0, 9))); return 1; }); } ];
  function program(seed) {
    x = (Math.imul(seed, 2654435761) >>> 0) || 1; for (let i = 0; i < 4; i++) r(2); log = []; pool = []; const names = []; for (let i = 0; i < 4; i++) names.push(pick(NAMES)); const S = sites(names), np = 3 + r(4); for (let i = 0; i < np; i++) pool.push(pick(makers)());
    // twins: the same steps on objects of one shape
    const twin = r(3) === 0 ? pick(makers) : null; if (twin) for (let i = 0; i < 3; i++) pool.push(twin()); const mode = r(4), steps = 8 + r(22);
    for (let i = 0; i < steps; i++) {
      const o = pick(pool), st = pick(STEPS); if (twin && r(2) === 0) { const sx = x; for (const q of pool.slice(np, np + 3)) { x = sx; st(q); } } else st(o);
      for (let w = 0; w < (mode === 0 ? 1 : 3); w++) for (const q of pool) { for (let j = 0; j < S.length - 7; j += 5) { t(() => S[j](q)); if (r(5) === 0) t(() => S[j + 1](q, val())); if (r(25) === 0) t(() => S[j + 2](q)); if (r(4) === 0) t(() => S[j + 3](q)); } if (r(3) === 0) t(() => S[S.length - 7](q)); if (r(9) === 0) t(() => dump(S[S.length - 6](q))); if (r(9) === 0) t(() => dump(S[S.length - 5](q))); if (r(4) === 0) t(() => S[S.length - 4](q)); const k = key(); t(() => S[S.length - 3](q, k)); if (r(9) === 0) t(() => S[S.length - 2](q, k, 6)); }
      if (r(3) === 0) for (const q of pool) { log.push(dump(q)); t(() => list(q)); } else { log.push(dump(o)); }
    }
    for (const q of pool) log.push(dump(q), list(q)); return log;
  }
  for (let s = G.FROM; s < G.FROM + G.N; s++) { let l; try { l = program(s); } catch (e) { l = log.concat("OUT " + (e && e.name) + (e && e.message)); } if (G.FULL) for (const a of l) print(a); print(s + " " + l.length + " " + fnv(l.join("\n"))); }
})();
