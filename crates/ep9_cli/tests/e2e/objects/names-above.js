// stress-every: 7
// Loads that no inline cache answers: a receiver in dictionary mode, a megamorphic site, a name that is a
// value, `a[Symbol.iterator]`. What the prototypes have changes between the loads, in each way there is.
const out = [];
const show = (name, v) => out.push(name + " " + (typeof v === "function" ? "function" : String(v)));

// Objects in dictionary mode: more deletes than the fast mode takes.
function slow(o) {
  for (let i = 0; i < 40; i++) o["t" + i] = i;
  for (let i = 0; i < 40; i++) delete o["t" + i];
  return o;
}
function table(proto, n) {
  const o = Object.create(proto);
  for (let i = 0; i < n; i++) o["own" + i] = i;
  delete o.own0;
  return slow(o);
}
const named = (o) => o.gone;
const keyed = (o, k) => o[k];
function both(what, o) {
  for (let i = 0; i < 3; i++) {
    const a = named(o), b = keyed(o, "gone");
    if (a !== b) show("DIFFERENT " + what, [a, b]);
    if (i === 2) show(what, a);
  }
}

const top = { t: 1 }, middle = Object.create(top);
middle.m = 1;
for (const n of [3, 40]) {
  const o = table(middle, n), other = table(middle, n);
  both("nobody has it", o);
  top.gone = "top"; both("the top gets it", o); both("and the other object", other);
  top.gone = "new value"; both("a new value", o);
  middle.gone = "middle"; both("the middle hides it", o);
  delete middle.gone; both("the middle loses it", o);
  o.gone = "own"; both("its own", o); both("not of the other", other);
  delete o.gone; both("its own is gone", o);
  Object.defineProperty(top, "gone", { get() { return "getter of " + (this === o ? "o" : "other"); }, configurable: true });
  both("a getter", o); both("a getter", other);
  Object.defineProperty(top, "gone", { set() {}, get: undefined, configurable: true }); both("a setter only", o);
  Object.defineProperty(top, "gone", { value: undefined, writable: false, configurable: true }); both("undefined", o);
  Object.defineProperty(top, "gone", { value: 5, writable: false, configurable: true }); both("read-only", o);
  delete top.gone; both("nobody again", o);
  // Another prototype, of the object and of the middle.
  const far = { gone: "far" };
  Object.setPrototypeOf(middle, far); both("another top", o);
  Object.setPrototypeOf(middle, null); both("no top", o);
  Object.setPrototypeOf(middle, top); both("the first top", o);
  Object.setPrototypeOf(o, far); both("another prototype", o); both("not for the other", other);
  // A holder in dictionary mode.
  const holder = { a: 1, b: 2, gone: "in a table" }; delete holder.a; slow(holder);
  Object.setPrototypeOf(o, holder); both("a table holds it", o);
  holder.gone = "changed"; both("a table changes it", o);
  delete holder.gone; both("a table loses it", o);
  // Nobody has it now, and the walk went through the table: the table gets it, by a store and by a getter.
  holder.gone = "again"; both("a table gets it", o);
  Object.defineProperty(holder, "gone", { get() { return "getter of a table, " + (this === o); }, configurable: true }); both("a table has a getter", o);
  delete holder.gone; both("a table loses the getter", o);
  // A proxy on the chain: its trap runs for each load.
  let traps = 0;
  Object.setPrototypeOf(o, new Proxy({}, { get(t, k, r) { return r === o ? k + ++traps : "wrong receiver"; } }));
  show("a proxy", [named(o), named(o), keyed(o, "gone"), keyed(o, "gone")]);
}

// An index is a name too, and the elements of an object are not in its shape.
{
  const proto = {}, o = table(proto, 5), p = table(proto, 5);
  const five = (x) => keyed(x, String(4 + 1));
  show("no 5", [five(o), five(o)]);
  p[5] = "own element"; show("own 5", [five(p), five(o)]);
  proto[5] = "above"; show("5 above", [five(p), five(o)]);
  delete proto[5]; show("5 is gone", [five(p), five(o)]);
  const f = table(function () {}, 4), a = table([1, 2, 3], 4);
  for (let i = 0; i < 3; i++) show("exotic", [typeof f.prototype, f.length, a.length, keyed(a, "length"), keyed(a, "1")]);
}

// A megamorphic site: getters of prototypes, data, tables, missing names.
{
  class Base {
    get proxyOf() { return this; }
    get kind() { return "base " + this.id; }
    get size() { return this._size; }
    get fails() { throw new RangeError("from " + this.id); }
  }
  const all = [];
  for (let i = 0; i < 9; i++) {
    const C = [class extends Base {}, class extends Base { get kind() { return "sub " + super.kind; } }][i % 2];
    const o = new C(); o["k" + i] = i; o.id = i; o._size = i * 2;
    if (i % 4 === 3) { o.q = 1; delete o["k" + i]; }
    all.push(o);
  }
  all.push({ proxyOf: "data", kind: "data", size: -1 }, { __proto__: null }, [1, 2, 3], function f() {}, "text", 7);
  const read = (o) => { const p = o.proxyOf, k = o.kind; if (o.size > 4) return [p === o, k, o.size]; return [p === o, k, o.size, 0]; };
  const run = (what) => { let s = ""; for (let r = 0; r < 3; r++) s = all.map((o) => read(o).join("/")).join(" "); show(what, s); };
  run("getters");
  Object.defineProperty(Base.prototype, "kind", { get() { return "changed " + this.id; }, configurable: true }); run("another getter");
  Object.defineProperty(Base.prototype, "kind", { value: "a value", writable: true, configurable: true }); run("a value now");
  Object.defineProperty(Base.prototype, "size", { get: undefined, set() {}, configurable: true }); run("no getter");
  delete Base.prototype.proxyOf; run("gone");
  const fails = (o) => { try { return o.fails; } catch (e) { return e.name + " " + e.message; } };
  for (let r = 0; r < 2; r++) show("a getter that throws", all.map(fails));
  // The getter calls the site again.
  let depth = 0;
  Object.defineProperty(Base.prototype, "size", { get() { return depth++ < 3 ? "(" + read(this) + ")" : 0; }, configurable: true });
  show("the site inside its getter", read(all[2]));
}

// `a[Symbol.iterator]`, as code for ES5 reads it.
{
  const y = Symbol.iterator, it = (a) => a[y], values = Array.prototype[y];
  const a = [1, 2], b = [3];
  for (let i = 0; i < 3; i++) show("values", it(a) === values && it(b) === values);
  Array.prototype[y] = function () { return "mine"; }; show("replaced", [it(a)(), it(b)()]);
  b[y] = "own"; show("own", [it(a)(), it(b)]);
  Array.prototype[y] = values; show("back", [it(a) === values, it(b)]);
  Object.defineProperty(Array.prototype, y, { get() { return this.length; }, configurable: true }); show("a getter", [it(a), it(b), it([1, 2, 3])]);
  Object.defineProperty(Array.prototype, y, { value: values, writable: true, configurable: true }); show("a value", it(a) === values);
  class Sub extends Array {} const s = Sub.from([1]); show("a subclass", [it(s) === values, it(s) === values]);
  Sub.prototype[y] = 4; show("of the subclass", [it(s), it(a) === values]);
  show("others", [it({}), it(new Map()) === Map.prototype.entries, typeof it("s"), it(5)]);
}
print(out.join("\n"));
