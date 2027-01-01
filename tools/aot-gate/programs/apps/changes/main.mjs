// What an optimizer takes for fixed, and then it changes: each case is hot first, with one kind of value, one
// class, one callee or one built-in, and then gets another one in the middle of the work. Each line must be the
// line of node.
const N = 6000;
const show = (name, ...v) => console.log(name + ':', ...v.map((x) => (Object.is(x, -0) ? '-0' : x)));
class P { constructor(x, y) { this.x = x; this.y = y; } len() { return this.x * this.x + this.y * this.y; } }
class Q { constructor(x, y) { this.y = y; this.x = x; this.z = 1; } len() { return -1; } }

{ // whole numbers that grow out of 32 bits, -0 and NaN
  const add = (a, b) => a + b, mul = (a, b) => a * b, dec = (a) => a - 1, neg = (a) => -a, mod = (a, b) => a % b, div = (a, b) => a / b, shl = (a, b) => a << b, ushr = (a, b) => a >>> b;
  let s = 0; for (let i = 0; i < N; i++) s = add(s, mul(i, 2)) + dec(i) + neg(i) + mod(i, 7) + div(i, 1) + shl(i, 1) + ushr(i, 1);
  show('int', s, add(2147483647, 1), add(-2147483648, -1), mul(65536, 65536), mul(-1, 0), dec(-2147483648), neg(0), neg(-2147483648), mod(-7, 7), mod(5, 0), mod(-2147483648, -1), div(1, 3), div(1, 0), div(-2147483648, -1), shl(1, 31), shl(1, 33), ushr(-1, 0), ushr(-1, 32));
  show('int to text', add('a', 1), add(1, 'b'), add(null, 1), add(undefined, 1), add(true, true), add(1.5, 2), mul('3', '4'), dec('x'), neg('5'), add({}, 1), add([1], [2]));
  try { add(1n, 1); } catch (e) { show('bigint', e.name, add(1n, 2n), neg(3n), mul(2n, 2n ** 70n)); }
  let big = 2147483000; for (let i = 0; i < 2000; i++) big++; let low = -2147483000; for (let i = 0; i < 2000; i++) low -= 1; show('counters', big, low);
}
{ // compare
  const lt = (a, b) => a < b, eq = (a, b) => a === b, le = (a, b) => a == b; let n = 0; for (let i = 0; i < N; i++) n += lt(i, 3000) + eq(i, 5) + le(i, 6);
  show('compare', n, lt('10', '9'), lt(NaN, 1), lt(null, 1), lt(undefined, 1), eq(0, -0), eq(NaN, NaN), eq('a', 'a'), le('1', 1), le(null, undefined), le([], ''), lt(1n, 2));
}
{ // shapes of objects
  const read = (o) => o.x + o.y, len = (o) => o.len(); let s = 0; for (let i = 0; i < N; i++) { const p = new P(i, 1); s += read(p) + len(p) % 5; }
  const more = [new Q(1, 2), { y: 1, x: 2, len: () => 'own' }, Object.assign(new P(1, 2), { len() { return 'field'; } }), Object.create(new P(4, 5)), new P('a', 'b')];
  show('shapes', s, more.map(read).join(), more.map(len).join());
  const gone = new P(1, 2); delete gone.x; show('deleted', read(gone)); const acc = new P(1, 2); Object.defineProperty(acc, 'x', { get() { return 40; } }); show('accessor', read(acc));
  for (let i = 0; i < 100; i++) s += read(new P(i, i)); show('after', s); try { read(null); } catch (e) { show('null', e.name); }
}
{ // a method and a prototype that change under hot code
  class A { f() { return 1; } } class B extends A {} const run = (o) => { let s = 0; for (let i = 0; i < N; i++) { if (i === N - 10) A.prototype.f = () => 100; s += o.f(); } return s; };
  show('method', run(new B()), run(new B())); B.prototype.f = () => 7; show('closer', run(new B())); Object.setPrototypeOf(B.prototype, { g: 1 }); delete B.prototype.f; try { run(new B()); } catch (e) { show('gone', e.name); }
  function kind(o) { return o.tag; } let t = 0; const o = Object.create({ tag: 1 }); for (let i = 0; i < N; i++) t += kind(o); Object.getPrototypeOf(o).tag = 'new'; show('proto field', t, kind(o)); o.tag = 2; show('own field', kind(o));
}
{ // a field that has one kind of value until it has another one, written far from the reader
  const list = []; for (let i = 0; i < 50; i++) list.push(new P(i, 1)); const sum = () => { let s = 0; for (const p of list) s += p.x; return s; }; let t = 0; for (let i = 0; i < 200; i++) t += sum();
  list[25].x = 0.5; const a = sum(); list[26].x = '!'; const b = sum(); list[26].x = undefined; const c = sum(); list[26].x = 1; show('field kind', t, a, b, c, sum()); list[3].x = { valueOf() { list.length = 10; return 1000; } }; show('valueOf', sum(), list.length);
}
{ // arrays: kinds, holes, bounds, length, a store behind the end
  const sum = (a) => { let s = 0; for (let i = 0; i < a.length; i++) s += a[i]; return s; }; const ints = Array.from({ length: 100 }, (_, i) => i); let t = 0; for (let i = 0; i < 100; i++) t += sum(ints);
  const holes = [1, , 3]; show('arrays', t, sum([0.5, 1]), sum(holes), sum(['a', 'b']), sum([1, 2, 'x', 3]), sum(new Float64Array([1, 2.5])), sum('123'), sum({ length: 2, 0: 5, 1: 6 }), sum([]));
  Array.prototype[1] = 50; show('hole in the prototype', sum(holes)); delete Array.prototype[1]; ints[5] = 1.25; show('double', sum(ints)); ints.length = 3; show('short', sum(ints)); ints[6] = 1; show('far store', sum(ints), ints.length);
  const at = (a, i) => a[i]; let n = 0; for (let i = 0; i < N; i++) n += at([1, 2, 3], i % 3); show('index', n, at([1], 1), at([1], -1), at([1, 2], '1'), at([1, 2], 0.5), at([1, 2], 'length'), at('abc', 1), at(new Uint8Array([9]), 0), at(new Uint8Array([9]), 5));
  const put = (a, i, v) => { a[i] = v; return a; }; for (let i = 0; i < N; i++) put(ints, i % 3, i); const u8 = put(new Uint8Array(2), 0, 300); const cl = put(new Uint8ClampedArray(2), 1, 300.5); show('stores', u8[0], cl[1], put(new Float32Array(1), 0, 0.1)[0], put(u8, 7, 1).length, Object.keys(put([], 'k', 1)).join(), put(Object.freeze([1].slice()).slice(), 0, 'v')[0]);
  const fz = Object.freeze([1, 2]); try { put(fz, 0, 5); } catch (e) { show('frozen', e.name, fz[0]); } const buf = new ArrayBuffer(8, { maxByteLength: 16 }); const ta = new Int32Array(buf); ta[0] = 5; show('resized', at(ta, 0), (buf.resize(0), at(ta, 0)), ta.length);
}
{ // built-ins that the program replaces while hot code calls them
  const { max, floor } = Math; const f = (i) => Math.max(i, 5) + Math.floor(i / 2) + Math.abs(-i) + Math.sqrt(i * i); let s = 0; for (let i = 0; i < N; i++) { if (i === N - 5) Math.max = () => 1e6; if (i === N - 3) Math.floor = (x) => -x; s += f(i); } Math.max = max; Math.floor = floor; show('Math', s, f(3), Math.max(), Math.max(-0, 0), Math.floor(-0), Math.floor('7.5'), Math.max(1, NaN));
  const g = (a) => { a.push(1); return a.length + a.indexOf(1) + a.map((x) => x + 1)[0]; }; let t = 0; for (let i = 0; i < N; i++) t += g([]); const { push, map } = Array.prototype; Array.prototype.push = function () { this[0] = 1; this[1] = 1; return 2; }; const r1 = g([]); Array.prototype.push = push; Array.prototype.map = () => ['fake']; const r2 = g([]); Array.prototype.map = map; show('Array', t, r1, r2, g([]));
  const h = (s2, i) => s2.charCodeAt(i) + s2.length; let c = 0; for (let i = 0; i < N; i++) c += h('hello', i % 5); const old = String.prototype.charCodeAt; String.prototype.charCodeAt = () => 1; const r3 = h('hello', 0); String.prototype.charCodeAt = old; show('String', c, r3, h('hello', 0), h('hello', 9), h('\u{1F600}', 0));
  const it = Array.prototype[Symbol.iterator]; const spread = (a) => [...a].length + Math.max(...a); let q = 0; for (let i = 0; i < 2000; i++) q += spread([1, 2, 3]); Array.prototype[Symbol.iterator] = function* () { yield 9; }; const r4 = spread([1, 2, 3]); Array.prototype[Symbol.iterator] = it; show('iterator', q, r4, spread([4]));
}
{ // callees: another closure of the same function, another function, a bound one, a class, not callable
  const call = (f, x) => f(x); const make = (k) => (x) => x + k; const inc = make(1); let s = 0; for (let i = 0; i < N; i++) s += call(inc, i); show('callees', s, call(make(5), 1), call((x) => x * 2, 4), call(String, 7), call(Math.sqrt, 9), call(inc.bind(null, 2), 9), call(new Proxy(inc, {}), 1)); for (const bad of [undefined, 1, {}, P]) { try { call(bad, 1); } catch (e) { show('not callable', e.name); } }
  function args(a, b = a + 1, ...rest) { return a + b + rest.length + arguments.length; } let u = 0; for (let i = 0; i < N; i++) u += args(i, 2); show('arguments', u, args(1), args(1, undefined), args(1, 2, 3, 4), args.length); let boxed = 0; for (let i = 0; i < N; i++) boxed += new P(i, 0).len() % 3; const made = Reflect.construct(P, [1, 2], Q); show('new', boxed, made instanceof Q, made.len());
}
{ // loops that change their own bounds, a closure over the loop variable, a throw out of the middle, labels
  const a = [1, 2, 3]; let n = 0; for (let i = 0; i < a.length && n < 5000; i++) { n++; if (a.length < 4000) a.push(i); } show('growing', n, a.length); const fs = []; for (let i = 0; i < 3; i++) { fs.push(() => i); i += 0; } show('closures', fs.map((f) => f()).join()); let k = 0; outer: for (let i = 0; i < 200; i++) for (let j = 0; j < 200; j++) { if (j > i) continue outer; if (i * j > 9000) break outer; k += j ^ i; } show('labels', k);
  const risky = (i) => { if (i === 4999) throw new Error('at ' + i); return i & 3; }; let m = 0; try { for (let i = 0; i < N; i++) m += risky(i); } catch (e) { show('thrown', m, e.message); } let sw = 0; for (let i = 0; i < N; i++) switch (i % 6) { case 0: sw += 1; case 1: sw += 2; break; case 5: sw -= 1; break; default: sw += i % 2; } show('switch', sw); let str = ''; for (let i = 0; i < 1000; i++) str += i % 10; show('text', str.length, str.slice(-5)); var und = 0; for (var i = 0; i < N; i++) und += typeof later === 'undefined' ? 1 : 0; var later = 1; show('var', und, i);
}
