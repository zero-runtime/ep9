// stress-every: 5
// Getters, setters and class field initializers that run in a frame of their caller's loop: what the
// access does after the call (the value goes to a local, stays the value of the expression, or is the
// stored value again), a throw to each place that catches it, the lines of a stack, deep recursion, a
// collection in the callee, and callees and receivers that take another way. The counts are above the 8
// calls that a function runs with no feedback.
const N = 30;
const out = [];
const T = (f) => { try { const v = f(); return typeof v === 'object' && v ? JSON.stringify(v) : String(v); } catch (e) { return (e && e.name) + ': ' + (e && e.message); } };
const last = (f, ...a) => { let r; for (let i = 0; i < N; i++) r = T(() => f(...a, i)); print(r); };

class P {
  constructor(a) { this.a = a; this.log = 0; }
  get sum() { return this.a + this.log; }
  set sum(v) { this.a = v; this.log++; }
  set lost(v) { v = null; this.l = [1, 2, 3].map((x) => ({ x })).length; return { no: 1 }; }
  get bad() { throw new RangeError('get ' + this.a); }
  set bad(v) { throw new TypeError('set ' + v); }
}

// The value of a load: to a local, in an expression, as an argument, as the result, dropped.
last((i) => { const p = new P(i); const x = p.sum, y = p.sum; return [x, y, x + p.sum * 2, Math.max(p.sum, 3), `${p.sum}`]; });
last((i) => { const p = new P(i); p.sum; p.sum; return p.sum; });
last((i) => { let p = new P(i); p = p.sum; return p; });
// The value of a store is the stored value, whatever the setter does to its parameter and returns.
last((i) => { const p = new P(i); const x = (p.sum = i + 1), y = p.lost = 'v' + i; return [x, y, p.sum, p.l]; });
last((i) => { const p = new P(1), q = new P(2); return (p.sum = q.lost = q.sum = i) + p.sum + q.sum; });
last((i) => { const p = new P(i); p.sum = 5; p.lost = 6; const r = []; for (p.sum of [7, 8]) r.push(p.a); return r; });
last((i) => { const p = new P(i); return [p.sum++, ++p.sum, p.sum += 2, p.sum ||= 9, p.sum &&= 4, p.sum ??= 1, p.log]; });
last((i) => { const p = new P(i); if (p.sum = 0) return 'yes'; return (p.lost = 0) ? 'a' : (p.lost = 1) ? 'b' : 'c'; });
// Only the store holds the object while the setter runs a collection.
last((i) => { const p = new P(i); return (p.lost = { fresh: [i, 'x' + i] }).fresh; });
class G { set v(x) { x = 0; gc(); this.n = [x]; } get v() { gc(); return { o: this.n }; } }
{ const g = new G(); const f = (i) => (g.v = { deep: ['k' + i] }).deep[0] + JSON.stringify(g.v); let r; for (let i = 0; i < 12; i++) r = f(i); print(r); }

// A throw: a handler of the caller, a finally block, a handler above it, and the next access.
last((i) => { const p = new P(i); const r = []; try { r.push(p.bad); } catch (e) { r.push(e.message); } try { p.bad = i; r.push('no'); } catch (e) { r.push(e.message, p.sum); } return r; });
last((i) => { const p = new P(i); let r = ''; for (let k = 0; k < 3; k++) { try { r += k; if (k === 1) continue; r += p.bad; } catch { r += 'c'; } finally { r += p.sum = k; } } return r; });
const inner = (p) => { try { return p.bad; } finally { p.sum = 40; } };
last((i) => { const p = new P(i); try { inner(p); } catch (e) { return e.message + p.sum; } });
last((i) => new P(i).bad);
last((i) => { new P(i).bad = i; });

// The lines of a stack: the callee, the caller at the access, and the one above. (No columns: the entry
// of a load or a store with its receiver begins at the receiver.)
class S { get where() { return new Error('w').stack; } set where(v) { this.w = new Error(v).stack; } get next() { const s = this.where; return s; } }
const lines = (s) => s.split('\n').slice(0, 4).map((l) => l.replace(/\(?[^( ]*[/\\]/, '(').replace(/:\d+\)?$/, '')).join(' | ');
const at = (s) => {
  const x = s.where;
  s.where = 'z';
  return [x,
    s.w, s.next];
};
{ const s = new S(); let r; for (let i = 0; i < N; i++) r = at(s); for (const l of r) print(lines(l).replaceAll('Object.<anonymous>', '')); }

// Recursion through a getter: a RangeError that is caught, then the same code again.
class R { constructor(d) { this.d = d; } get down() { return this.d === 0 ? 0 : new R(this.d - 1).down + 1; } get ever() { return this.ever + 1; } set ever(v) { this.ever = v + 1; } }
last(() => new R(50).down);
for (let k = 0; k < 3; k++) { try { print(new R(1).ever); } catch (e) { print(e instanceof RangeError); } }
try { new R(1).ever = 1; } catch (e) { print(e instanceof RangeError); }
last(() => new R(20).down);

// Other callees and other receivers.
const acc = (get, set) => Object.defineProperty({ q: 3 }, 'p', { get, set, configurable: true });
const kinds = {
  sloppy: acc(function () { return typeof this + this.q; }, function (v) { this.q = v; }),
  none: acc(undefined, undefined), bound: acc(function () { return this.b; }.bind({ b: 'B' }), function (v) { out.push(v); }.bind(null)),
  proxy: acc(new Proxy(function () { return 'P' + this.q; }, {}), new Proxy(function (v) { this.q = v; }, {})),
  arrow: acc(() => 'arrow', (v) => { out.push(v); }), klass: acc(class Kg { }, class Ks { }),
  generator: acc(function* () { yield this.q; }, function* (v) { this.q = v; }), async: acc(async function () { return 1; }, async function (v) { this.q = v; }),
  built: acc(class Bg { constructor() { return { q: 1 }; } }, class Bs { constructor(v) { out.push(v); } }),
  host: acc(Object.prototype.valueOf, Object.prototype.hasOwnProperty),
};
// Each kind has functions of its own. An object of the same shape with plain accessors makes their sites
// warm first, so the kind meets a case that names its accessors.
const plain = acc(function () { return 'w'; }, function (v) { out.last = v; });
const own = (k) => [`const x = o.p; return x;`, `return (o.p = v);`, `o.p = v; return o.p;`].map((text) => new Function('o', 'v', `/* ${k} */ ${text}`));
for (const k in kinds) { const o = kinds[k], [get, put, drop] = own(k); let r = []; for (let i = 0; i < N; i++) { get(plain); put(plain, i); drop(plain, i); } for (let i = 0; i < N; i++) r = [T(() => typeof get(o)), T(() => put(o, i)), T(() => typeof drop(o, i)), T(() => get(Object.create(o)))]; print(k, r.join(' '), o.q, out.length); }
Object.defineProperty(String.prototype, 'me', { get() { 'use strict'; return typeof this; }, configurable: true });
Object.defineProperty(String.prototype, 'it', { get() { return typeof this; }, set(v) { out.push(typeof this); }, configurable: true });
last((i) => { const s = 'text' + i; s.it = 1; return [s.me, s.it, out.at(-1)]; });
// An object between the receiver and the holder gets the property after the site is warm; the holder loses
// its setter; the receiver gets a property of its own. (Sites of their own, which see one shape.)
{
  const get = (o) => { const v = o.p; return v; }, put = (o, v) => (o.p = v);
  const log = [], top = Object.defineProperty({}, 'p', { set(v) { log.push('top' + v); }, get() { return 't'; }, configurable: true });
  const mid = Object.create(top), o = Object.create(mid), r = [];
  const twice = (v) => { for (let i = 0; i < N; i++) put(o, v); r.push(log.at(-1), log.length, get(o)); };
  twice(1);
  Object.defineProperty(mid, 'p', { set(v) { log.push('mid' + v); }, get() { return 'm'; }, configurable: true }); twice(2);
  delete mid.p; twice(3);
  Object.defineProperty(top, 'p', { set: undefined }); r.push(T(() => put(o, 4)), T(() => (() => { 'use strict'; o.p = 4; })()), log.length, get(o));
  Object.defineProperty(top, 'p', { set(v) { log.push('new' + v); } }); twice(5);
  Object.defineProperty(o, 'p', { value: 'own', writable: true }); twice(6);
  print(r.join());
}
// The property goes away while its getter runs.
class L { get once() { Object.defineProperty(this, 'once', { value: 'kept', writable: true, configurable: true }); return 'made'; } }
last(() => { const l = new L(); const a = l.once, b = l.once; return [a, b]; });
// In a generator, in an async function, below apply and in a callback.
function* gen(p) { while (p.sum < 4) { yield p.sum; p.sum = p.sum + 1; } return p.sum; }
last(() => { const g = gen(new P(0)), r = []; for (let x; !(x = g.next()).done;) r.push(x.value); return r; });
last((i) => [3, 4].map(function (x) { this.sum = x; return this.sum; }, new P(i)).concat((function () { return this.sum; }).apply(new P(9))));
(async () => { const p = new P(1); let r; for (let i = 0; i < N; i++) { r = await p.sum; p.sum = await i; } print('async', r, p.sum); })();

// Class field initializers.
let order = [];
class A { x = order.push('x'); y = this.x + 1; ['c' + 1] = () => this.y; }
class B extends A { z = this.y + 1; w = super.toString === Object.prototype.toString; #p = this.z; p() { return this.#p; } }
class C extends B { constructor(...a) { const r = super(...a); this.same = r === this; } n = new A().x > 0; }
last(() => { order = []; const c = new C(); return [c.x, c.y, c.c1(), c.z, c.w, c.p(), c.n, c.same, order.length, Object.keys(c).join()]; });
class E { a = 1; b = (() => { if (E.stop) throw new Error('field ' + this.a); return 2; })(); c = 3; }
last((i) => { E.stop = i % 3 === 2; try { return new E(); } catch (e) { return e.message; } });
class F { self = F.depth++ < 3 ? new F() : null; }
last(() => { F.depth = 0; return new F(); });
class H { constructor() { return kept; } } const kept = {};
class I extends H { stamp = 1; get g() { return 1; } }
last(() => { delete kept.stamp; return new I() === kept && kept.stamp; });
class V { [Symbol.toPrimitive] = () => this.k; k = 5; static s = new V().k; }
last(() => new V() + V.s);

// The arguments that an accessor sees: none for a getter, the value for a setter. With a parameter that is
// joined to `arguments` (sloppy code), with one that is not, and with a rest list; on an object in
// dictionary mode too.
const args = () => Object.defineProperty({
  z: 0,
  get p() { return arguments.length; }, set p(v) { const n = arguments.length; v = 'new'; this.a = [n, arguments[0]]; },
  get q() { 'use strict'; return arguments.length; }, set q(v) { 'use strict'; const n = arguments.length; v = 'new'; this.b = [n, arguments[0]]; },
}, 'r', { get: function (...l) { return l.length; }, set: function (...l) { this.c = l; } });
{
  const usual = args(), table = args(); delete table.z;
  for (let i = 0; i < 40; i++) table['t' + i] = i;
  for (let i = 0; i < 40; i++) delete table['t' + i];
  for (const o of [usual, table]) last((i) => { o.p = i; o.q = i; o.r = i; return [o.p, o.q, o.r, o.a, o.b, o.c]; });
}
