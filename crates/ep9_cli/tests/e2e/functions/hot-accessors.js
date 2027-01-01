// stress-every: 60
// Getters and setters of every kind, each at a site that is hot, with its result, its errors and its stack.
const out = [];
const log = (n, v) => out.push(n + ': ' + (typeof v === 'object' && v ? JSON.stringify(v) : String(v)));
const N = 40;
// The message, then the function and the line of the first frames: no path, no column.
const frame = (l) => (/at (?:new |get |set |Object\.)?([\w$]+) \(/.exec(l)?.[1] ?? '') + '@' + /:(\d+):\d+\)?$/.exec(l)?.[1];
const stackOf = (e) => e.name + ': ' + e.message + ' ' + e.stack.split('\n').filter((l) => /^ +at .*hot-/.test(l)).slice(0, 3).map(frame).join(' ');
function rep(n, f) { let r; for (let i = 0; i < N; i++) r = f(i); log(n, r); }
function reps(n, f) { let r; for (let i = 0; i < N; i++) { try { r = 'ok ' + String(f(i)); } catch (e) { r = e && e.stack ? stackOf(e) : 'threw ' + String(e); } } log(n, r); }
{ const o = { n: 1, get g() { return this.n + arguments.length; }, set g(v) { this.n = v * 2; } };
  rep('own', () => o.g); rep('own set', (i) => { const r = (o.g = i); return r + ',' + o.n; }); }
{ class A { #p = 3; constructor() { this.z = 1; } get a() { const t = this.z; return t + 1; } set a(v) { v = v + 1; this.z = v; v = 'gone'; } get p() { return this.#p; } set p(v) { this.#p = v; } get f() { return this.z; } static get s() { return this.name; } }
  class B extends A { w = 7; q = [1]; get a() { return super.a * 2; } set a(v) { super.a = v; } }
  const x = new A(), y = new B();
  rep('proto get', () => x.a); rep('proto set', (i) => { const r = (x.a = i); return r + ',' + x.z; });
  rep('super get', () => y.a); rep('super set', (i) => { const r = (y.a = i); return r + ',' + y.z; });
  rep('private', () => x.p + y.p); rep('private set', (i) => (x.p = i) + x.p); rep('field', () => x.f + y.f); rep('static', () => A.s + B.s); rep('fields', () => new B().w + new B().q.length); }
{ const big = {}; for (let i = 0; i < 40; i++) big['k' + i] = i; Object.defineProperty(big, 'far', { get() { const t = this.k3; return t + 1; }, set(v) { this.k3 = v; }, configurable: true, enumerable: true });
  rep('out of line', () => big.far); rep('out of line set', (i) => (big.far = i) + big.k3);
  const d = Object.create(big); rep('out of line proto', () => d.far); rep('out of line proto set', (i) => (d.far = i) + d.k3); }
{ const os = []; for (let i = 0; i < 9; i++) { const o = { get g() { const v = i; return v * 10; }, set g(v) { this.r = v + i; } }; o['x' + i] = 1; os.push(o); }
  rep('mega get', (i) => { let s = 0; for (const o of os) s += o.g; return s; }); rep('mega set', (i) => { let s = 0; for (const o of os) { s += (o.g = i); s += o.r; } return s; });
  rep('poly get', () => { let s = 0; for (let k = 0; k < 4; k++) s += os[k].g; return s; }); }
{ Object.defineProperty(String.prototype, 'len2', { get() { 'use strict'; return typeof this + this.length; }, configurable: true }); Object.defineProperty(String.prototype, 'len3', { get: Function('return typeof this + this.length'), set: Function('v', 'this.u = v'), configurable: true });
  rep('string strict', () => 'abc'.len2); rep('string sloppy', () => 'abc'.len3); rep('string set', () => { 'abc'.len3 = 4; return 1; });
  Object.defineProperty(Number.prototype, 'dbl', { get() { return this * 2; }, configurable: true }); rep('number', (i) => (i).dbl + (0.5).dbl);
  Object.defineProperty(Symbol.prototype, 'len2', { get() { return 'sym'; }, configurable: true }); const sy = Symbol('q'); rep('symbol and string', (i) => { let r = ''; for (const v of ['ab', sy, 'cd', 3n]) r += v.len2; return r; });
  delete String.prototype.len2; delete String.prototype.len3; delete Number.prototype.dbl; delete Symbol.prototype.len2; }
{ const o = { get t() { throw new Error('in getter'); }, set t(v) { throw new TypeError('in setter ' + v); }, get only() { return 5; }, set sonly(v) { this.v = v; } };
  reps('getter throws', function hot() { return o.t; }); reps('setter throws', function hot2(i) { o.t = 3; });
  reps('no setter sloppy', () => { o.only = 3; return o.only; }); reps('no setter strict', () => { 'use strict'; o.only = 3; }); reps('no getter', () => o.sonly);
  reps('caught inside', () => { try { return o.t; } catch (e) { return 'c ' + e.message; } finally { o.v = 1; } }); }
{ class K { constructor() { this.a = 1; } } const o = {}; Object.defineProperty(o, 'k', { get: K, set: K }); reps('class as getter', () => o.k); reps('class as setter', () => { o.k = 1; });
  const h = {}; Object.defineProperty(h, 'b', { get: function () { return this === undefined ? 'u' : typeof this.x + this.x; }.bind({ x: 5 }), set: function (v) { this.y = v; }.bind({ x: 6 }) }); rep('bound getter', () => h.b); rep('bound setter', (i) => (h.b = i));
  const p = { get px() { return 1; } }; Object.defineProperty(p, 'px', { get: new Proxy(function () { return 'proxy ' + typeof this; }, {}) }); rep('proxy getter', () => p.px);
  const e = {}; Object.defineProperty(e, 'p2', { get: function (a, b) { return a === undefined && b === undefined && arguments.length === 0; } }); rep('getter with parameters', () => e.p2);
  Object.defineProperty(e, 'p0', { set: function () { this.n = arguments.length + arguments[0]; } }); rep('setter with none', (i) => { e.p0 = i; return e.n; });
  Object.defineProperty(e, 'p3', { set: function (a, b, c) { this.n = [a, b, c]; } }); rep('setter with 3', (i) => { e.p3 = i; return JSON.stringify(e.n); });
  Object.defineProperty(e, 'gen', { get: function* () { yield 4; } }); rep('generator getter', () => e.gen.next().value); Object.defineProperty(e, 'as', { get: async function () { return 4; } }); rep('async getter', () => typeof e.as.then); }
{ const m = new Map([[1, 2]]), s = new Set([1]), u = new Uint8Array(5), r = /a/gi; rep('host getters', () => m.size + s.size + u.length + u.byteLength + r.flags + r.global); rep('proto', () => (m.__proto__ === Map.prototype)); rep('set proto', () => { const o = {}; o.__proto__ = m; return Object.getPrototypeOf(o) === m; });
  reps('host getter wrong', () => Object.create(Map.prototype).size); reps('regexp', () => RegExp.prototype.global); }
{ class P { get v() { const t = 1; return t; } } class Q extends P {} const q = new Q(); let r = ''; for (let i = 0; i < 400; i++) { if (i === 200) Object.defineProperty(P.prototype, 'v', { get() { const t = 2; return t; } }); if (i === 300) Object.defineProperty(Q.prototype, 'v', { value: 3 }); r = String(q.v); if (i === 199 || i === 200 || i === 299 || i === 300 || i === 399) log('changed ' + i, r); }
  const o = { get a() { return 1 + 1; } }; let z = []; for (let i = 0; i < 400; i++) { if (i === 100) delete o.a; if (i === 200) o.a = 5; z.push(o.a); } log('deleted', [z[99], z[100], z[199], z[200], z[399]]);
  const f = { get a() { Object.defineProperty(this, 'a', { value: 9, configurable: true, writable: true }); const k = 8; return k; } }; const all = []; for (let i = 0; i < 300; i++) { const g = Object.defineProperty({}, 'a', Object.getOwnPropertyDescriptor(f, 'a')); all.push(g.a, g.a); } log('self change', all.slice(-4)); }
{ let depth = 0, stop = 5; const o = { get deep() { depth++; if (depth === stop) return 0; return o.deep + 1; }, set deep(v) { depth++; o.deep = v; } }; let r = ''; for (let i = 0; i < 200; i++) { depth = 0; r = o.deep; } log('warm', r); stop = 0; for (let i = 0; i < 3; i++) { depth = 0; try { o.deep; } catch (e) { r = e.constructor.name + ' ' + (depth > 100); } log('deep get', r); depth = 0; try { o.deep = 1; } catch (e) { r = e.constructor.name + ' ' + (depth > 100); } log('deep set', r); } }
{ const trace = []; const o = { get a() { trace.push('a'); return { set b(v) { trace.push('b' + v); }, get b() { trace.push('gb'); return 2; } }; } }; const v = () => { trace.push('v'); return 7; }; for (let i = 0; i < N; i++) { trace.length = 0; o.a.b = v(); o.a.b += v(); } log('order', trace); }
{ class F { a = Math.max(1, 2); ['b' + 1] = this.a; #c = () => this.b1; get c() { return this.#c(); } static { this.st = 4; } } class G extends F { d = super.c; e = this.d + 1; } rep('initializers', () => { const g = new G(); return [g.a, g.b1, g.c, g.d, g.e, F.st].join(); });
  class T { x = (() => { throw new RangeError('field'); })(); } reps('initializer throws', function mk() { return new T(); }); class E1 { x = 1; y = 'k'; z = null; } rep('constant fields', () => JSON.stringify(new E1())); class E2 extends E1 { w = 2; } rep('constant fields derived', () => JSON.stringify(new E2())); }
{ function gsum(o) { let s = 0; for (let i = 0; i < 50; i++) { const { a, b } = o; s += a + b; } return s; } const o = { get a() { const t = 1; return t; }, get b() { const t = [1, 2, 3]; return t.length; } }; rep('destructure', () => gsum(o)); const w = { get v() { let s = 0; for (let i = 0; i < 20; i++) s += i; return s; } }; rep('getter with loop', () => w.v);
  let acc = 0; const cb = { set v(x) { acc += x; if (acc > 1e6) acc = 0; } }; rep('setter chain', (i) => { let a, b; a = cb.v = b = i; return a + b + (cb.v = 3); }); }
{ class K { constructor(i) { this.a = i; if (i & 1) this.b = 2; if (i & 2) this.c = 3; } get own() { return this.a; } get none() { return this.nothing; } get up() { return this.shared; } get chain() { return this.own; } get secret() { return this.#s; } #s = 8; static make(i) { const k = new K(i); for (let j = 0; j < 30; j++) k['p' + j] = j; return k; } get far() { return this.p29; } }
  K.prototype.shared = 'up'; const k = new K(0), far = K.make(0); rep('field of this', (i) => { k.a = i; return k.own; }); rep('field out of line', (i) => { far.p29 = i; return far.far; }); rep('no such field', () => k.none); rep('field of the prototype', () => k.up); rep('getter of a getter', () => k.chain); rep('private field', () => k.secret + far.secret);
  const four = [0, 1, 2, 3].map((i) => new K(i)); rep('field, 4 shapes', () => { let s = 0; for (const o of four) s += o.own; return s; }); const many = []; for (let i = 0; i < 12; i++) { const o = new K(i); o['q' + i] = 1; many.push(o); } rep('field, 12 shapes', () => { let s = 0; for (const o of many) s += o.own; return s; });
  rep('field of each type', (i) => { k.a = [1, 0.5, 'x', null, undefined, true, -0, NaN][i & 7]; return String(k.own) + Object.is(k.own, -0); }); delete far.p3; rep('field after a delete', () => far.far); reps('private of another object', () => Object.getOwnPropertyDescriptor(K.prototype, 'secret').get.call({}));
  const plain = { a: 5 }; Object.setPrototypeOf(plain, K.prototype); rep('another object', () => plain.own); Object.defineProperty(plain, 'a', { get() { return 'now a getter'; } }); rep('a field that is a getter now', () => plain.own); const px = new Proxy(new K(4), {}); rep('field of a proxy', () => px.own); rep('own field of a prototype', () => Object.create(k).own === k.own); }
print(out.join('\n'));
