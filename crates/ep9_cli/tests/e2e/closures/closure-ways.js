// stress-every: 3
// Functions and scopes that the instruction makes at once: their own properties, their kinds, the scope
// they keep, in code that runs once and in code that runs often.
const T = (f) => { try { return String(f()); } catch (e) { return e.name; } };
// (`arguments` and `caller` of a sloppy function are own properties in node only: Annex B leaves it open.)
const own = (f) => Reflect.ownKeys(f).filter((k) => k !== 'arguments' && k !== 'caller').map((k) => { const d = Reflect.getOwnPropertyDescriptor(f, k); return k + ':' + (typeof d.value === 'object' ? 'object' : String(d.value)) + (d.writable ? 'w' : '') + (d.enumerable ? 'e' : '') + (d.configurable ? 'c' : ''); }).join(' ');
const kinds = (i) => [
  function () { return i; }, function named(a, b) { return i + named.length; }, (x, y, z) => i, function rest(a, b = 1, ...c) {},
  async () => i, async function af(a) { return i; }, function* gen(a) { yield i; }, async function* agen() { yield i; },
  class { }, class K { constructor(a, b) { this.i = i; } static s() { return i; } m(a) { return i; } get g() { return i; } },
  { method(a) { return i; } }.method, Object.getOwnPropertyDescriptor({ get x() { return i; } }, 'x').get, { ['co' + 'mputed'](a, b) {} }.computed, new Function('a', 'return a'),
];
const line = (f) => [f.name, f.length, own(f), Object.getPrototypeOf(f) === Function.prototype, T(() => typeof new f()), T(() => f.prototype && Reflect.ownKeys(f.prototype).join() + (f.prototype.constructor === f))].join(' / ');
for (const f of kinds(0)) print(line(f));
let same = 0;
const first = kinds(0).map(line).join('\n');
for (let i = 0; i < 30; i++) same += kinds(i).map(line).join('\n') === first;
print(same);
// Each run makes a new function with its own properties.
const make = (n) => { const f = () => n; f.tag = n; return f; };
const all = Array.from({ length: 30 }, (_, i) => make(i));
print(new Set(all).size, all.map((f) => f() + f.tag).join());
const lazy = (n) => { function F() { this.n = n; } if (n % 3 === 0) F.prototype.up = n; if (n % 5 === 0) F.prototype = { up: 'own' }; return F; };
print(Array.from({ length: 16 }, (_, i) => { const F = lazy(i), o = new F(); return o.n + String(o.up) + (o instanceof F) + (o.constructor === F); }).join());
const named = (n) => { const f = function () {}; if (n % 2) Object.defineProperty(f, 'name', { value: 'n' + n }); else delete f.length; return f.name + f.length; };
print(Array.from({ length: 12 }, (_, i) => named(i)).join());

// Scopes: a function scope, one for each turn of a loop, a block, a parameter scope, a catch scope.
const scopes = (n) => {
  const out = [];
  for (let i = 0; i < 3; i++) out.push(() => i + n);
  for (let i = 0; i < 2; i++) { let j = i * 2; const k = j + 1; out.push(() => (i += 10, j += k, i + j)); }
  for (const x of [7, 8]) { let y = x; out.push(() => x + y++); }
  { let a = n; { let a = 1, b = 2, c = 3; out.push(() => a + b + c); } out.push(() => a); }
  try { throw n; } catch (e) { let q = e; out.push(() => (q = q + e)); }
  { function inner() { return typeof later; } let later = 1; out.push(inner); }
  return out;
};
let r; for (let i = 0; i < 20; i++) r = scopes(i); print(r.map((f) => f()).join(), r.map((f) => f()).join());
const params = (a, b = () => a, c = () => (a = a + 1)) => { var a2 = a; c(); return [b(), a, a2].join('-'); };
for (let i = 0; i < 12; i++) r = params(i); print(r);
const hole = () => { const f = () => v; const early = T(f); let v = 1; return early + '|' + f(); };
for (let i = 0; i < 12; i++) r = hole(); print(r);
print(T(() => { const g = () => w; g(); let w = 1; }));
const wide = new Function('n', Array.from({ length: 300 }, (_, i) => `let v${i} = n + ${i};`).join('') + 'return [' + Array.from({ length: 300 }, (_, i) => `() => v${i}++`).join() + '];');
for (let i = 0; i < 10; i++) r = wide(i); print(r.length, r[0](), r[0](), r[299](), r.reduce((s, f) => s + f(), 0));
const counter = () => { let n = 0; return { up: () => ++n, get n() { return n; }, reset() { n = 0; } }; };
const c1 = counter(), c2 = counter(); for (let i = 0; i < 20; i++) { c1.up(); if (i % 4 === 0) c2.up(); } c2.reset(); c2.up(); print(c1.n, c2.n);
var evaled = (n) => { let x = n; eval('var y = x + 1'); const f = () => x + y; { let x = 5; eval('y += x'); } return f(); };
for (let i = 0; i < 10; i++) r = evaled(i); print(r);
const withed = new Function('o', 'with (o) { let p = 1; return () => a + p; }');
for (let i = 0; i < 10; i++) r = withed({ a: i })(); print(r);
function* g(n) { for (let i = 0; i < n; i++) yield () => i * n; } print([...g(4)].map((f) => f()).join());
// What only a scope keeps lives as long as the function.
const keep = (n) => { let big = { text: 'k'.repeat(n) }; return () => big.text.length; };
const kept = Array.from({ length: 12 }, (_, i) => keep(i)); gc(); print(kept.map((f) => f()).join());
