// stress-every: 200
// A site `a[k]` and a site `a[k] = v` with each type of typed array and with a string: each class of
// key, of length and of value, in the hit and in each way out of it.
const TYPES = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array,
  BigInt64Array, BigUint64Array, Float16Array, Float32Array, Float64Array];
const out = [];
const show = (v) => (typeof v === 'bigint' ? v + 'n' : typeof v === 'string' ? JSON.stringify(v)
  : Object.is(v, -0) ? '-0' : typeof v === 'object' && v !== null ? '{}' : String(v));
const attempt = (f, ...args) => {
  try { return show(f(...args)); } catch (e) { return e.constructor.name + ': ' + e.message; }
};
// A function of its own per type, so each site sees 1 type.
const loader = () => new Function('a', 'k', 'return a[k];');
const storer = () => new Function('a', 'k', 'v', 'a[k] = v; return a[k];');
const NUMBERS = [0, 1, -1, 5, 127, 128, 200, 255, 256, 300, -129, 32767, 32768, 40000, 65535, 65536, 70000,
  2147483647, -2147483648, 2147483648, 4294967295, 4294967296, 1e10, -1e10, 0.5, 1.5, 2.5, -0.5, 254.5,
  255.5, 1e300, -1e300, 9007199254740993, -0, NaN, Infinity, -Infinity, 1.1, 3.4028235677973366e38,
  1.401298464324817e-45, 5e-324, 65504, 65520];
const OTHERS = ['7', 'x', true, null, undefined, {valueOf() { return 9; }}, [3], Symbol.iterator, 12n];
const KEYS = [0, 1, 7, 8, 9, 100, -1, -0, 1.5, '3', '-0', 'length', 'x', 2147483647, 4294967295, NaN,
  Symbol.toStringTag, null, undefined, true];

for (const T of TYPES) {
  const big = T === BigInt64Array || T === BigUint64Array;
  const load = loader(), store = storer(), a = new T(8);
  // Warm sites: the paths in the text, not the first records.
  for (let i = 0; i < 700; i++) store(a, i & 7, big ? BigInt(i) : i);
  let sum = '';
  for (let i = 0; i < 700; i++) sum = show(load(a, i & 7)) + (i > 690 ? ',' + sum : '');
  out.push(T.name + ' ' + sum);
  out.push(' keys ' + KEYS.map((k) => attempt(load, a, k)).join(' '));
  const values = big ? [0n, -1n, 1n << 63n, (1n << 64n) - 1n, 1n << 64n, 5, '6', true, 1.5] : [...NUMBERS, ...OTHERS];
  out.push(' values ' + values.map((v) => attempt(store, a, 3, v)).join(' '));
  const one = big ? 1n : 1;
  out.push(' store keys ' + KEYS.map((k) => attempt(store, a, k, one)).join(' '));
  // The own copy of a value in each element, and nothing next to it.
  const b = new T(5);
  store(b, 2, big ? -1n : -1);
  out.push(' alone ' + Array.from(b, show).join(' '));
  // An offset into the buffer, an empty one, a longer one.
  const buffer = new ArrayBuffer(64);
  const c = new T(buffer, 16, 2);
  store(c, 0, big ? 3n : 3); store(c, 1, big ? 4n : 4); store(c, 2, big ? 5n : 5);
  out.push(' offset ' + Array.from(new T(buffer), show).join(' ') + ' | ' + attempt(load, c, 1) + ' ' + attempt(load, c, 2));
  out.push(' empty ' + attempt(load, new T(0), 0) + ' ' + attempt(store, new T(0), 0, one));
  // A detached buffer.
  const d = new T(4);
  store(d, 1, big ? 9n : 9);
  const before = attempt(load, d, 1);
  d.buffer.transfer();
  out.push(' detached ' + before + ' ' + attempt(load, d, 1) + ' ' + attempt(store, d, 1, one));
  // A length that the buffer decides, and a buffer that changes its length.
  const grow = new ArrayBuffer(16, {maxByteLength: 64});
  const tracks = new T(grow), fixed = new T(grow, 0, 1);
  store(tracks, 1, big ? 2n : 2); store(fixed, 0, one);
  const r = [attempt(load, tracks, 1), attempt(load, tracks, 2), attempt(load, fixed, 0), attempt(load, fixed, 1)];
  grow.resize(64);
  r.push(attempt(store, tracks, 63 / T.BYTES_PER_ELEMENT | 0, one), attempt(load, fixed, 0));
  grow.resize(0);
  r.push(attempt(load, tracks, 0), attempt(load, fixed, 0), attempt(store, tracks, 0, one), attempt(store, fixed, 0, one));
  grow.resize(32);
  r.push(attempt(load, tracks, 0), attempt(load, fixed, 0));
  out.push(' resized ' + r.join(' '));
  const shared = new T(new SharedArrayBuffer(32));
  store(shared, 1, big ? 6n : 6);
  out.push(' shared ' + attempt(load, shared, 1) + ' ' + attempt(load, shared, 40));
  // The site has seen its type; now other receivers.
  const others = [[10, 11, 12], 'xyz', {1: 'one'}, new Uint8Array([1, 2, 3]), new Float64Array([1.5, 2.5]), [1.5, , 2],
    Object.freeze([7, 8]), function f(p) {}, 5, new Proxy([4, 5], {}), new DataView(new ArrayBuffer(4)), null, undefined];
  out.push(' others ' + others.map((o) => attempt(load, o, 1)).join(' '));
  out.push(' other stores ' + others.map((o) => attempt(store, o, 1, 2)).join(' '));
}

// 1 site for all of them, and a prototype with a key that is past the length: no element of a view.
{
  const load = loader(), store = storer(), r = [];
  Object.prototype[9] = 'proto';
  for (let i = 0; i < 600; i++) {
    const T = TYPES[i % 12], a = new T(4), big = i % 12 === 7 || i % 12 === 8;
    r.push(show(store(a, i & 3, big ? 65n : 65)) + show(load(a, 9)));
  }
  delete Object.prototype[9];
  out.push('all ' + [...new Set(r)].join(' '));
}

// The order of steps: the value is converted before the length is read.
{
  const store = storer(), a = new Int32Array(new ArrayBuffer(16, {maxByteLength: 16})), log = [];
  const f = new Int32Array(4);
  for (let i = 0; i < 600; i++) store(f, 1, i);
  out.push(attempt(store, f, 1, {valueOf() { log.push('v'); f.buffer.transfer(); return 5; }}));
  out.push(attempt(store, a, 1, {valueOf() { log.push('w'); a.buffer.resize(0); return 5; }}), log.join(''));
}

// A clamped store of numbers with a fraction, and an int32 of each size.
{
  const store = storer(), a = new Uint8ClampedArray(4), r = [];
  for (let i = -300; i < 600; i += 7) r.push(store(a, 0, i));
  for (let i = -2; i < 3; i += 0.25) r.push(store(a, 1, i));
  out.push('clamped ' + r.join(' '));
}

// The characters of a string.
{
  const load = loader(), r = [];
  const flat = 'abcdefghij', wide = 'aé\u0100\u2028\ud83d\ude00z\xff';
  let rope = 'start of a rope '; rope += flat; rope += wide;
  const cut = (flat + wide + flat).slice(3, 25);
  for (let i = 0; i < 600; i++) load(flat, i % 10);
  for (const s of [flat, wide, rope, cut, '', 'x', '\0\x7f\x80']) {
    r.push(KEYS.map((k) => attempt(load, s, k)).join(' '));
    let all = '';
    for (let i = 0; i <= s.length; i++) all += show(load(s, i));
    r.push(all);
  }
  // A character that no string had before, 2 times.
  r.push([0, 1, 2, 3].map((i) => load('\x01\x02\xf0\xf1', i) === load('\x01\x02\xf0\xf1', i)).join());
  // A rope at its first read, then flat.
  let late = 'q'; for (let i = 0; i < 40; i++) late += String.fromCharCode(97 + i % 26);
  r.push(load(late, 5) + load(late, 6) + load(late, 40) + load(late, 41));
  Object.defineProperty(String.prototype, 12, {get() { 'use strict'; return typeof this + this.length; }, configurable: true});
  r.push(load(flat, 12), load(wide, 12));
  delete String.prototype[12];
  out.push('strings', ...r);
}

// Names and symbols at a site that has seen a typed array.
{
  const load = loader(), store = storer(), s = Symbol('s'), a = new Uint8Array(4), o = {x: 1, [s]: 2};
  a.x = 'own'; a[s] = 'symbol';
  for (let i = 0; i < 800; i++) { load(a, i & 3); load(o, 'x'); load(o, s); store(o, 'x', i); store(o, s, i); store(a, i & 3, i); }
  out.push([load(a, 'x'), load(a, s), load(o, 'x'), load(o, s), load(a, 3), load(o, 3), store(a, s, 4), store(a, 2, 257), store(o, 3, 'n')].map(show).join(' '));
}
print(out.join('\n'));
