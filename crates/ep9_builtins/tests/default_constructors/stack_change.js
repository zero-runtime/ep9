// The chain changes while a constructor runs: the stack text is that of the construct, and nothing reads the chain.
const lines = (s) => s.split('\n').slice(1).map((l) => l.trim().replace('at ', '')).join(' | ');
let change = () => {}; const seen = [];
class A { constructor() { change(); this.s = new Error('e').stack; } } class Z { constructor() { this.s = new Error('z').stack; } }
class B extends A {} class C extends B {} class D extends C {} class E extends D { constructor() { super(); } } class F extends D { f = 1; }
class V extends A { constructor() { change(); return 1; } } class V2 extends V {} class V3 extends V2 {} class V4 extends V3 { constructor() { super(); } }
class M extends Map {} class M2 extends M {} class M3 extends M2 { constructor(x) { super(x); } }
const own = [[B, A], [C, B], [D, C], [V2, V], [V3, V2], [M, Map], [M2, M]];
const back = () => { for (const [k, p] of own) Object.setPrototypeOf(k, p); };
const ways = [() => { Object.setPrototypeOf(C, null); Object.setPrototypeOf(V3, Function.prototype); }, () => { class Q extends Z {} for (const k of [B, D, V2, M2]) Object.setPrototypeOf(k, Q); }, () => { for (const [k] of own) Object.setPrototypeOf(k, new Proxy(Z, {})); }];
for (let i = 0; i < 2; i++) for (const w of ways) {
  const run = (f) => { back(); change = () => { change = () => {}; w(); }; let s; try { s = f().s; } catch (e) { s = e.stack; } seen.push(lines(s)); };
  for (const k of [D, E, F, V3, V4]) run(() => new k());
  run(() => Reflect.construct(D, [], A)); run(() => new (D.bind(null))()); run(() => new D(...[1, 2]));
  const it = { get [Symbol.iterator]() { change(); return () => { throw new Error('it'); }; } }; run(() => new M2(it)); run(() => new M3(it));
}
back(); change = () => {}; for (let i = 0; i < 60; i += 10) print(i, seen.slice(i, i + 10).join() === seen.slice(0, 10).join()); print(seen.slice(0, 10).join('\n'));
