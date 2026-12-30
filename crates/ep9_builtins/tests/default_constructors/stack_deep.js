// Chains of 16, 17 and 20 default constructors: 1 construct passes 16 at most, and classes with fields lie between.
const names = (s) => s.split('\n').slice(1).map((l) => l.trim().replace(/^at (new )?/, '').replace(/ ?\(?test.js:.*/, '')).filter((l) => /^[A-Z]$/.test(l)).join('');
class A { constructor(x) { this.x = x; this.t = new.target.name; this.s = new Error('e').stack; } } class V extends A { constructor() { return 1; } }
const chain = (top, n, fields) => { for (let i = 0; i < n; i++) top = fields(i) ? class F extends top { f = (this.f ?? 0) + 1; } : class L extends top {}; return top; };
for (const n of [16, 17, 20]) for (const fields of [() => false, (i) => i % 7 === 3]) {
  const T = chain(A, n, fields), U = chain(V, n, fields); class S extends T { constructor(x) { super(x); } }
  const ways = [() => new T(1), () => new T(...[2]), () => new S(3), () => Reflect.construct(T, [4], A), () => new (T.bind(null, 5))(), () => new U()];
  const row = () => ways.map((f) => { try { const o = f(); return o.x + o.t + (o.f ?? '') + ' ' + names(o.s); } catch (e) { return e.name + ' ' + names(e.stack); } }).join(', ');
  const first = row(); print(n, first, row() === first);
}
