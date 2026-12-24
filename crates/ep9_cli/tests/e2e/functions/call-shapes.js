// stress-every: 8
// Calls through every call opcode, with a feedback vector (2,100 calls and more) and without: exact,
// missing and extra arguments, `this` of strict and sloppy functions, sites with many callees, and the
// callees that take the general path. No allocation in the hot loops.
const HOT = 2500;
const log = [];
const show = (name, v) => log.push(name + " " + String(v));

function s0() { return this === undefined ? 1 : typeof this; }
function s2(a, b) { return a === undefined ? "none" : b === undefined ? "one " + a : a + b; }
function s4(a, b, c, d) { return [a, b, c, d].map((x) => String(x)).join(); }
function strictThis() { "use strict"; return this; }
function sloppyThis() { return this; }
function strictType(a) { "use strict"; return typeof this + (a === undefined ? "" : a); }
function sloppyType(a) { return typeof this + (a === undefined ? "" : a); }
function count() { return arguments.length; }
function counted(a, b) { return arguments.length * 100 + (a | 0) * 10 + (b | 0); }

const o = { s0, s2, s4, strictThis, sloppyThis, strictType, sloppyType, count, counted };

// The callees get their vectors.
for (let i = 0; i < HOT; i++) {
  s0(); s2(1, 2); strictThis(); sloppyThis(); strictType(); sloppyType(); count(); counted();
}
for (let i = 0; i < 2200; i += 1100) s4(i);

show("s2", [s2(), s2(1), s2(1, 2), s2(1, 2, 3), o.s2(), o.s2(1), o.s2(1, 2), o.s2(1, 2, 3)]);
show("s4", [s4(), s4(1), s4(1, 2), s4(1, 2, 3), s4(1, 2, 3, 4), s4(1, 2, 3, 4, 5)].join("|"));
show("o.s4", [o.s4(), o.s4(1), o.s4(1, 2), o.s4(1, 2, 3), o.s4(1, 2, 3, 4), o.s4(1, 2, 3, 4, 5)].join("|"));
show("count", [count(), count(1), count(1, 2), count(1, 2, 3), o.count(), o.count(1), o.count(1, 2, 3)]);
show("counted", [counted(), counted(1), counted(1, 2), counted(1, 2, 3), o.counted(4), o.counted(4, 5)]);

// `this`: an object as it is; undefined and primitives by the mode of the callee.
show("strict", [strictThis() === undefined, o.strictThis() === o, strictThis.call(null) === null]);
show("sloppy", [sloppyThis() === globalThis, o.sloppyThis() === o, sloppyThis.call(null) === globalThis]);
Object.assign(Number.prototype, { strictType, sloppyType, strictThis, sloppyThis, counted });
Object.assign(String.prototype, { strictType, sloppyType, counted });
Object.assign(Boolean.prototype, { strictType, sloppyType });
Object.assign(Symbol.prototype, { strictType, sloppyType });
Object.assign(Function.prototype, { strictType, sloppyType });
const n = 5, s = "text", b = true, y = Symbol("y");
for (let round = 0; round < 3; round++) {
  show("number", [n.strictType(), n.sloppyType(), n.strictType(1), n.sloppyType(1, 2), n.strictThis()]);
  show("wrapper", [n.sloppyThis() == 5, n.sloppyThis() === 5, n.counted(1, 2)]);
  show("string", [s.strictType(), s.sloppyType(), s.counted(3)]);
  show("others", [b.strictType(), b.sloppyType(), y.strictType(), y.sloppyType(), s0.strictType(), s0.sloppyType()]);
}

// One site, many callees: other argument counts, other frame sizes, and those of the general path.
class K { constructor() { this.x = 1; } }
class Sub extends K {}
function big(a) { let r = a, p = r + 1, q = p + 1, t = q + 1, u = t + 1, v = u + 1, w = v + 1; return r + p + q + t + u + v + w; }
function deflt(a = 7, b = a + 1) { return a * 10 + b; }
function rest(a, ...r) { return a + ":" + r.length + ":" + r.join(""); }
function pattern({ x = 3 } = {}, [z = 4] = []) { return x + z; }
function* gen(a) { yield a; yield this === undefined; }
const arrow = (a, b) => (a | 0) + (b | 0);
const bound = counted.bind(null, 7);
const table = [s0, s2, big, deflt, rest, pattern, arrow, bound, Math.max, count, counted, Object, K, Sub, gen, new Proxy(arrow, {})];
const holder = { f: null };
for (let round = 0; round < 2; round++) {
  for (const f of table) {
    holder.f = f;
    const out = [];
    for (const call of [
      () => f(), () => f(undefined), () => f(undefined, [2]), () => f(undefined, [2], 3),
      () => holder.f(), () => holder.f(undefined), () => holder.f(undefined, [2]), () => holder.f(undefined, [2], 3),
    ]) {
      let v;
      try { v = call(); } catch (e) { v = e.name + ": " + e.message; }
      out.push(typeof v === "object" ? Object.prototype.toString.call(v) : String(v));
    }
    show(f.name || "proxy", out.join(" | "));
  }
}
show("gen", [...gen(1), ...o.count.call.call(gen, o, 2)]);

// Accessors, `apply`, `call`, and a callee that is no function.
let hits = 0;
const acc = { get g() { hits++; return counted; }, set g(v) { hits += v; }, get h() { return this === acc; } };
for (let i = 0; i < HOT; i++) acc.g = 1;
show("getter", [acc.g(1), acc.g(1, 2, 3), acc.h, hits]);
show("apply", [counted.apply(o, [1, 2, 3]), counted.call(o, 1), counted.call(), counted.apply(o), s4.apply(null, { length: 2, 0: "p" })]);
for (const v of [undefined, null, 1, "f", {}, []]) {
  for (const call of [() => v(), () => v(1, 2), () => holder.nothing(), () => { holder.f = v; holder.f(1); }]) {
    try { call(); show("no error", v); } catch (e) { show(e.name, e instanceof TypeError); }
  }
}

// A full stack in each form: the error can be caught, and the next calls work.
let depth = 0;
const deep = {
  p0() { depth++; return this.p0(); },
  p1(a) { depth++; return this.p1(a); },
  p2(a, b) { depth++; return this.p2(a, b); },
  p3(a, b, c) { depth++; return this.p3(a, b, c); },
  more(a, b, c, d) { depth++; return this.more(a); },
};
function u0() { depth++; return u0(); }
function u1(a) { depth++; return u1(a); }
function u2(a, b) { depth++; return u2(a, b); }
function u3(a, b, c) { depth++; return u3(a, b, c); }
function fewer(a, b, c) { depth++; return fewer(a); }
for (const f of [() => deep.p0(), () => deep.p1(1), () => deep.p2(1, 2), () => deep.p3(1, 2, 3), () => deep.more(1),
  () => u0(), () => u1(1), () => u2(1, 2), () => u3(1, 2, 3), () => fewer(1)]) {
  depth = 0;
  try { f(); show("no error", f); } catch (e) { show(e.name, e.message + " " + (depth > 500) + " " + s2(1, 2)); }
}
print(log.join("\n"));
