// Each form of a function in a file: its text, name and length before the first call, then what it
// gives, and the same functions again.
const show = (...a) => print(a.map(String).join(" "));
const about = (f) => show(f.name, f.length, JSON.stringify(f.toString()));

function plain(a, b = 1, ...c) { return [a, b, c.length, arguments.length, typeof this].join(); }
const arrow = (a, b) => a + b;
const nested = function outer(a) { return function inner(b) { return (c) => a + b + c; }; };
async function later(a) { await null; return a; }
function* many(a) { yield a; yield* [a + 1, a + 2]; }
async function* stream(a) { yield a; yield a + 1; }
const o = {
  m(a) { return super.toString === Object.prototype.toString && a; },
  get g() { return this.x; }, set g(v) { this.x = v; },
  ["k" + 1](a) { return a; }, async *n() { yield 1; }, f: function () { return this === o; },
};
for (const f of [plain, arrow, nested, later, many, stream, o.m, o.k1, o.n, o.f]) about(f);
about(Object.getOwnPropertyDescriptor(o, "g").get);
about(Object.getOwnPropertyDescriptor(o, "g").set);
for (let i = 0; i < 2; i++) {
  show(plain.call(null, 1), plain.call(o, 1, 2, 3, 4), arrow(1, 2), nested(1)(2)(3));
  show([...many(5)], o.m(7), o.k1(8), o.f(), ((o.g = i), o.g));
}

class A {
  #p = 1; q = () => this.#p; static s = A.name; static #c = 0; "w x" = function () { return this; };
  static { this.t = () => A.#c++; }
  constructor(a) { this.a = a; this.late = () => new.target; }
  #m(a) { return this.#p + a; }
  get p() { return this.#p; } set p(v) { this.#p = v; }
  call(a) { return [1, 2].map((x) => this.#m(x) + a); }
  static has(x) { return #p in x; }
  plain() { return () => () => this.a; }
}
class B extends A {
  r = super.plain;
  constructor(...a) { const s = () => super(...a); s(); this.b = () => super.call(10); }
  plain() { return super.plain()()() * 2; }
}
class C extends B { }
for (const f of [A, B, C, A.prototype.call, A.has, B.prototype.plain]) about(f);
for (let i = 0; i < 2; i++) {
  const c = new C(3);
  c.p += 4;
  show(c.p, c.q(), c.call(1), c.b(), c.plain(), c.r()()(), c.late() === C, A.s, A.t(), A.has(c), A.has({}));
  show(c["w x"]() === c);
}

// A name before its declaration, from functions made before and after it.
const get = [() => x, function () { return [y]; }, () => { x = 2; }, () => typeof z, () => new D()];
const tried = (f) => { try { return f(); } catch (e) { return `${e.name}: ${e.message}`; } };
show(...get.map(tried));
let x = 1; const y = 2; let z; class D { toString() { return "D"; } }
get.push(() => { y = 3; }, () => x, () => D);
show(...get.slice(0, -1).map(tried));
{ let x = "in"; const f = () => x; { let x = "inner"; var g = function () { return () => x; }; } show(f(), g()()); }
const loop = [];
for (let i = 0; i < 3; i++) loop.push(() => i++);
show(loop.map((f) => f() + f()));

// Closures of one function share it; a function that throws at the first call.
const make = () => function shared(a) { if (a) throw new TypeError("t" + a); return shared; };
const [one, two] = [make(), make()];
show(tried(() => one(1)), one() === one, two() === two, one === two, tried(() => two(2)));
(async () => {
  const all = [];
  for await (const v of stream(1)) all.push(v);
  show(await later(4), all);
})();
