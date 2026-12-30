// The interpreter uses no native stack for a statement that is done: a handler jumps to the next
// one. A handler that calls it instead leaves its frame there until the function returns. Then a
// loop ends in a false RangeError, and a deep recursion of plain JS functions, which has no check
// of the native stack, ends the process.
//
// room(): how many callbacks fit on the native stack from here (the best of 3). Each row runs a statement many times between two room() calls of the same frame.
// `flat` means that the second one is not smaller.
function room() {
  let best = 0;
  for (let k = 0; k < 3; k++) {
    let n = 0;
    const f = () => {
      n++;
      [0].forEach(f);
    };
    try {
      f();
    } catch {}
    if (n > best) best = n;
  }
  return best;
}
const ROUNDS = 2000;
const rows = {
  'array literals': 'a = []; a = [1, 2]; a = [1.5, 2]; a = [i, a.length]; a = ["x", , i];',
  'object literals': 'a = {}; a = { x: 1 }; a = { x: i, y: { z: i } }; a = { [i]: i, get g() { return 1; } };',
  'spread': 'a = [...[1, 2], i]; a = { ...{ x: 1 } }; a = f3(...[1, 2, 3]); a = Math.max(...[i, 2]);',
  'destructuring': 'const { x, ...r } = { x: 1, y: i }; const [p, ...q] = [1, 2, 3]; a = r.y + q.length + x + p;',
  'closures': 'a = () => i; a = function () { return a; }; a = async () => i; a = function* () {}; a();',
  'block contexts': '{ let c = i; a = () => c; } { const d = i; a = () => d + 1; } a();',
  'function contexts': '(function (x) { let y = x; return () => x + y; })(i)();',
  'eval contexts': 'if (i < 600) { eval("var e = i; let h = e; a = () => h"); }',
  'constructors': 'a = new C(i); a = new D(i); a = new F(i); a = new Array(3); a = new Map(); a = Reflect.construct(F, [1]);',
  'constructors that throw': 'try { new G(i); } catch (e) { a = e; } try { new H(i); } catch (e) { a = e; } try { new a(); } catch {}',
  'classes': 'if (i < 600) { class K { #p = i; static s = 1; get g() { return this.#p; } static { this.t = 2; } } a = new K().g; }',
  'regexp literals': 'a = /a(b)?/g; a = /x/.test("x");',
  'templates': 'a = `${i}-${a}`.length; a = tag`x${i}y`;',
  'strings': 'a = "x" + i; a = a + a; a = a.charAt(1); a = typeof a; a = a.length;',
  'numbers': 'a = i * 1.5; a = a % 7; a = a ** 2; a = -a; a = ~i; a = i << 3; a = i / 3 | 0; a++; a = 5n + BigInt(i);',
  'comparisons': 'a = i < 5 || i === 7 && i != 9 ? 1 : 2; a = "a" < "b"; a = i in { 1: 1 }; a = a instanceof Object;',
  'calls': 'a = f0(); a = f1(i); a = f3(i, 1, 2); a = o.m(i); a = o.m?.(i); a = f1.call(null, i); a = f3.apply(null, [1, 2, 3]);',
  'host calls': 'a = Math.abs(i); a = "abc".indexOf("c"); a = [3, 1].sort(); a = [1].map((x) => x); a = JSON.stringify([i]);',
  'accessors': 'a = o.g; o.g = i; a = o["g"]; a = p.anything; p.x = i; a = "x" in p; delete p.x;',
  'keyed': 'v[i & 7] = i; a = v[i & 7]; v[i & 7]++; a = "abc"[i % 3]; o["k" + (i & 3)] = i; a = o["k1"]; delete o.k2;',
  'throw and catch': 'try { throw i; } catch (e) { a = () => e; } try { null.x; } catch { a = 1; } finally { a = 2; }',
  'throw through calls': 'try { thrower(i); } catch (e) { a = e; } try { [1].forEach(thrower); } catch (e) { a = e; }',
  'switch': 'switch (i & 3) { case 0: a = 1; break; case 1: { let s = i; a = () => s; } default: a = 3; }',
  'for of': 'for (const x of [1, 2]) { a = () => x; } for (const [k, w] of new Map([[1, 2]])) a = k + w;',
  'for in': 'for (const k in { x: 1, y: 2 }) a = k; for (let j = 0; j < 2; j++) a = () => j;',
  'generators': 'for (const x of gen()) a = x; a = [...gen()]; a = gen().return(5).value;',
  'async': 'if (i < 600) { later(i); (async () => { for await (const x of [1]) a = x; })(); }',
  'with': 'a = w(i);',
  'globals': 'g1 = i; a = g1; globalThis.g2 = i; a = typeof missing; a = g2;',
  'arguments': 'a = args(i, 2); a = rest(1, 2, i); a = deflt();',
  'function constructor': 'if (i < 600) a = new Function("x", "return x + " + i)(1);',
};
const head = `
  let a = 0, v = [0, 1, 2, 3, 4, 5, 6, 7];
  const f0 = () => 1, f1 = (x) => x, f3 = (x, y, z) => x + y + z;
  const o = { m(x) { return x; }, get g() { return 1; }, set g(x) {} };
  const p = new Proxy({}, { get: () => 1, has: () => true, set: () => true });
  class C { x = 1; constructor(y) { this.y = y; } }
  class D extends C { z = 2; }
  class G extends C { constructor(x) { return x; } }
  class H extends C { constructor() {} }
  function F(x) { this.x = x; }
  const tag = (s, x) => s.length + x;
  function thrower(x) { throw x; }
  function* gen() { yield 1; yield* [2, 3]; }
  async function later(x) { await x; return x; }
  const w = new Function('x', 'with ({ q: x }) { return q; }');
  function args() { arguments[0] = 5; return arguments.length + arguments[0]; }
  function rest(x, ...r) { return r.length; }
  function deflt(x = 1, { y = 2 } = {}) { return x + y; }
`;
let bad = 0;
room();
for (const name in rows) {
  const run = (0, eval)(`(function (room, rounds) { ${head}
    const before = room();
    for (let i = 0; i < rounds; i++) { ${rows[name]} }
    return [before, room()];
  })`);
  run(room, 20);
  const [before, after] = run(room, ROUNDS);
  // A frame of 100 bytes for each round takes 200 KB: 13% of the room of a stack of 2 MiB. On
  // x86-64 the count moves by up to 3% with no statement between two calls of room().
  const flat = after >= before * 0.95 - 1;
  if (!flat) bad++;
  print(name, flat ? 'flat' : `BAD: ${before} callbacks before, ${after} after`);
}
// A frame for each level of a plain recursion shows there too, or ends the process.
function deep(k) {
  const x = [k];
  let r = 0;
  {
    const y = { k };
    if (k > 0) r = deep(k - 1);
    x.push(() => y);
  }
  return r + x.length - 1;
}
let levels;
try {
  levels = deep(10000);
} catch (e) {
  levels = e.name; // code of the baseline tier recurses on the native stack
}
print('a deep recursion', levels);
print(bad === 0 ? 'all flat' : bad + ' BAD');
