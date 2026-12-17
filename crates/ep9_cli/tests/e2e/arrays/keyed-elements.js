// Keyed loads and stores at 1 site (the inline array paths of T1 S6 head 2): arrays of each
// elements kind, holes, each bound, keys and receivers that miss, frozen and dictionary arrays,
// kinds that change. `t1_ic.rs` of ep9_tier runs this program too. 1 line per case.
function get(a, k) { return a[k]; }
function set(a, k, v) { return a[k] = v; }
// 1 receiver shape at each site.
function setInts(a, k, v) { a[k] = v; return a; }
function setDoubles(a, k, v) { a[k] = v; return a; }
function rmw(a, k, v) { return a[k] += v; }
function sum(a) { let s = 0; for (let i = 0; i < a.length; i++) s = s + a[i]; return s; }
function fill(a, n, v) { for (let i = 0; i < n; i++) a[i] = v; return a; }
function refill(a, n, v) { a.length = n; for (let i = 0; i < n; i++) a[i] = v; return a; }
function copy(a, b) { for (let i = 0; i < b.length; i++) a[i] = b[i]; return a; }
function swap(a, i, j) { const t = a[i]; a[i] = a[j]; a[j] = t; return a; }
function past(a) { return a[a.length] === undefined && a[a.length - 1] !== undefined; }
function show(v) {
  if (typeof v === 'number') return Object.is(v, -0) ? '-0' : String(v);
  if (v !== null && typeof v === 'object' && v.length !== undefined) {
    const r = []; for (let i = 0; i < v.length && i < 12; i++) r.push(show(v[i])); return '[' + r.join() + ']';
  }
  return v === undefined ? 'u' : v === null ? 'null' : typeof v === 'object' ? 'object' : typeof v === 'string' ? '"' + v + '"' : String(v);
}
let out = '';
function row(name, f) {
  const r = [];
  const t = (g) => { try { r.push(show(g())); } catch (e) { r.push('throws ' + e.name); } };
  f(t);
  out += name + ': ' + r.join(' ') + '\n';
}
const KEYS = [0, 1, 3, 4, -1, 2147483647, -2147483648, 0.5, -0, NaN, '1', 'length', 'x', null, undefined, true];
const MAKE = {
  ints: () => [1, 2, 3, -4],
  doubles: () => [0.5, -0, NaN, 1e300],
  mixedNumbers: () => [1, 2.5, 3, 4],
  strings: () => ['a', 'b', 'c', 'd'],
  mixed: () => [1, 'b', null, undefined],
  holeyInts: () => [1, , 3, 4],
  holeyDoubles: () => [0.5, , 2.5, 3.5],
  holey: () => ['a', , , 'd'],
  empty: () => [],
  grown: () => { const a = []; for (let i = 0; i < 9; i++) a.push(i); a.length = 4; return a; },
  shrunk: () => { const a = [0.5, 1.5, 2.5, 3.5, 4.5]; a.length = 4; return a; },
  far: () => { const a = [1, 2]; a[100000000] = 5; return a; },
  // A length that grows leaves the elements as they are: fewer of them, or none.
  raised: () => { const a = [1, 2]; a.length = 10; return a; },
  unset: () => { const a = []; a.length = 3; return a; },
  long: () => { const a = [1, 2, 3, 4]; a.length = 3000000000; return a; },
  frozen: () => Object.freeze([1, 2, 3, 4]),
  frozenDoubles: () => Object.freeze([0.5, 1.5, 2.5, 3.5]),
  object: () => ({ 0: 'zero', 1: 'one', x: 'ex', length: 2 }),
  string: () => 'text',
  number: () => 5,
};
for (const name in MAKE) row('get ' + name, (t) => { const a = MAKE[name](); for (const k of KEYS) t(() => get(a, k)); });
for (const bad of [null, undefined]) row('get of ' + bad, (t) => { t(() => get(bad, 0)); t(() => set(bad, 0, 1)); });
const VALUES = [7, -0, NaN, 'v', null];
for (const name in MAKE) row('set ' + name, (t) => {
  for (const v of VALUES) for (const k of [0, 1, 4, -1, 'x']) {
    const a = MAKE[name]();
    t(() => set(a, k, 5)); t(() => set(a, k, v)); t(() => a); t(() => a[k]);
  }
});
row('ints and doubles', (t) => {
  for (const v of [7, -2147483648, 0.25, -0, NaN, 1e999, 'v']) for (const k of [0, 3, 4, -1, 0.5]) {
    t(() => setInts([1, 2, 3, -4], k, v)); t(() => setDoubles([0.5, -0, NaN, 1e300], k, v));
  }
});
// The same array through kinds that change: ints, doubles, values, holes, frozen.
row('kinds', (t) => {
  const a = [1, 2, 3, 4];
  for (const v of [5, 6, 0.5, 7, -0, 'x', 8, null, 9.5]) { t(() => set(a, 2, v)); t(() => get(a, 2)); t(() => rmw(a, 1, 1)); }
  delete a[2]; t(() => get(a, 2)); t(() => set(a, 2, 1)); t(() => get(a, 2));
  Object.freeze(a); t(() => set(a, 2, 5)); t(() => get(a, 2)); t(() => a);
});
// An index key on a prototype: a hole reads it, a store of a hole does not.
row('prototype', (t) => {
  const p = []; const a = [1, , 3]; Object.setPrototypeOf(a, { 1: 'up' });
  t(() => get(a, 1)); t(() => set(a, 1, 2)); t(() => get(a, 1)); t(() => a);
  Object.setPrototypeOf(p, { get 0() { return 'got'; }, set 0(v) { out += 'setter '; } });
  t(() => get(p, 0)); t(() => set(p, 0, 1)); t(() => p.length);
});
row('accessor', (t) => {
  const a = [1, 2]; let n = 0;
  Object.defineProperty(a, 1, { get() { n++; return n; }, set(v) { n = v; }, configurable: true, enumerable: true });
  t(() => get(a, 1)); t(() => set(a, 1, 9)); t(() => get(a, 1)); t(() => rmw(a, 0, 1));
});
row('loops', (t) => {
  for (const name of ['ints', 'doubles', 'mixedNumbers', 'strings', 'holeyInts', 'grown', 'shrunk', 'empty']) {
    const a = MAKE[name](); t(() => sum(a)); t(() => past(a)); t(() => copy([0, 0, 0, 0, 0], a)); t(() => copy([0.5, 0.5], a));
  }
  t(() => fill([], 10, 1)); t(() => fill([], 10, 0.5)); t(() => fill([1, 2], 4, 'z')); t(() => fill([0.5, 1.5, 2.5], 3, 4));
  t(() => swap([1, 2.5, 3], 0, 1)); t(() => swap(['a', 1], 0, 1)); t(() => swap([1, 2], 0, 5));
});
// Stores at the indices between the elements and the length.
row('refill', (t) => {
  for (const v of [7, 0.5, 'z']) for (const name of ['ints', 'doubles', 'strings', 'empty']) t(() => refill(MAKE[name](), 9, v));
});
// A long loop: the sampled records run inside the window after each poll only.
row('window', (t) => {
  const a = [1, 2, 3, 4], d = [0.5, 1.5, 2.5, 3.5]; let s = 0;
  for (let n = 0; n < 300; n++) { s = s + get(a, n & 3) + get(d, n & 3); set(a, n & 3, n & 7); set(d, n & 3, n / 2); }
  t(() => s); t(() => a); t(() => d);
});
print(out.trimEnd());
